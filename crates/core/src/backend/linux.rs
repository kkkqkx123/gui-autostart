use std::{
    fs, io,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

use crate::{
    Error, Result,
    autostart::{AutostartConfig, AutostartStatus},
};

/// Registers auto-start entries through the XDG autostart directory.
///
/// Status reflects the stored entry's own disable keys and its executable
/// target. Display conditions and desktop-specific switches outside the
/// entry are not tracked.
#[derive(Clone)]
pub(crate) struct LinuxAutostart;

impl LinuxAutostart {
    pub(crate) fn new() -> Self {
        Self
    }

    pub(crate) fn enable(&self, config: &AutostartConfig) -> Result<()> {
        write_entry(&autostart_dir()?, config)
    }

    pub(crate) fn disable(&self, config: &AutostartConfig) -> Result<()> {
        remove_entry(&autostart_dir()?, config)
    }

    pub(crate) fn status(&self, config: &AutostartConfig) -> Result<AutostartStatus> {
        entry_status(&autostart_dir()?, config)
    }
}

/// The XDG autostart directory, `$XDG_CONFIG_HOME/autostart`.
fn autostart_dir() -> Result<PathBuf> {
    dirs::config_dir()
        .map(|dir| dir.join("autostart"))
        .ok_or_else(|| Error::native_message("cannot resolve the user configuration directory"))
}

fn entry_path(dir: &Path, config: &AutostartConfig) -> PathBuf {
    dir.join(format!("{}.desktop", desktop_file_id(&config.app_name)))
}

fn write_entry(dir: &Path, config: &AutostartConfig) -> Result<()> {
    fs::create_dir_all(dir).map_err(Error::native)?;
    fs::write(entry_path(dir, config), desktop_entry(config)).map_err(Error::native)
}

fn remove_entry(dir: &Path, config: &AutostartConfig) -> Result<()> {
    match fs::remove_file(entry_path(dir, config)) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(Error::native(error)),
    }
}

fn entry_status(dir: &Path, config: &AutostartConfig) -> Result<AutostartStatus> {
    match fs::read_to_string(entry_path(dir, config)) {
        Ok(contents) => Ok(desktop_entry_status(&contents)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            Ok(AutostartStatus::Disabled)
        }
        Err(error) => Err(Error::native(error)),
    }
}

/// Reports whether a `.desktop` entry actually launches the application.
///
/// A present file is not enough: `Hidden=true` removes the entry,
/// `X-GNOME-Autostart-enabled=false` disables it, and a `TryExec` target
/// without an installed executable is skipped, so these keys are read from
/// the `[Desktop Entry]` group.
fn desktop_entry_status(contents: &str) -> AutostartStatus {
    let mut in_main_group = false;
    let mut hidden: Option<bool> = None;
    let mut autostart_enabled: Option<bool> = None;
    let mut try_exec: Option<String> = None;
    for line in contents.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_main_group = line == "[Desktop Entry]";
            continue;
        }
        if !in_main_group || line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        match key.trim() {
            "Hidden" => hidden = Some(value.trim() == "true"),
            "X-GNOME-Autostart-enabled" => {
                autostart_enabled = Some(value.trim() == "true")
            }
            "TryExec" => try_exec = Some(value.trim().to_owned()),
            _ => {}
        }
    }
    if hidden == Some(true) || autostart_enabled == Some(false) {
        return AutostartStatus::Disabled;
    }
    if let Some(target) = try_exec.as_deref().filter(|s| !s.is_empty())
        && !try_exec_usable(target)
    {
        return AutostartStatus::Disabled;
    }
    AutostartStatus::Enabled
}

/// Reports whether a `TryExec` target names an installed executable.
///
/// Absolute targets are checked directly; anything else is left to the
/// desktop, which owns lookup for foreign entries.
fn try_exec_usable(target: &str) -> bool {
    if !target.starts_with('/') {
        return true;
    }
    let Ok(metadata) = fs::metadata(target) else {
        return false;
    };
    metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
}

/// Builds the `.desktop` entry stored in the autostart directory.
fn desktop_entry(config: &AutostartConfig) -> String {
    let mut exec = quote_exec_arg(&config.exe_path.to_string_lossy());
    for arg in &config.args {
        exec.push(' ');
        exec.push_str(&quote_exec_arg(arg));
    }
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name={}\n\
         Exec={}\n\
         TryExec={}\n\
         X-GNOME-Autostart-enabled=true\n\
         Hidden=false\n",
        escape_value(&config.app_name),
        exec,
        config.exe_path.to_string_lossy(),
    )
}

/// The identifier this registration is stored under: the `.desktop` file name
/// without the extension.
pub(crate) fn registration_id(app_name: &str) -> String {
    desktop_file_id(app_name)
}

/// Sanitizes the application name into a Desktop Entry file identifier.
fn desktop_file_id(app_name: &str) -> String {
    let id: String = app_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '-'
            }
        })
        .collect();
    if id.is_empty() { "app".to_owned() } else { id }
}

/// Escapes a Desktop Entry string value.
fn escape_value(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '\\' => escaped.push_str("\\\\"),
            '\n' => escaped.push_str("\\n"),
            '\t' => escaped.push_str("\\t"),
            '\r' => escaped.push_str("\\r"),
            _ => escaped.push(c),
        }
    }
    escaped
}

/// Quotes one `Exec` argument per the Desktop Entry specification.
fn quote_exec_arg(arg: &str) -> String {
    const RESERVED: &[char] = &[
        '"', '\'', '\\', '$', '`', '>', '<', '~', '|', '&', ';', '*', '?', '(', ')', '#',
    ];
    if !arg.is_empty()
        && !arg
            .chars()
            .any(|c| c.is_whitespace() || RESERVED.contains(&c))
    {
        return arg.to_owned();
    }
    let mut quoted = String::with_capacity(arg.len() + 2);
    quoted.push('"');
    for c in arg.chars() {
        if matches!(c, '\\' | '`' | '"' | '$') {
            quoted.push('\\');
        }
        quoted.push(c);
    }
    quoted.push('"');
    quoted
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(app_name: &str, exe_path: &str, args: &[&str]) -> AutostartConfig {
        AutostartConfig {
            app_name: app_name.to_owned(),
            exe_path: exe_path.into(),
            args: args.iter().map(|arg| (*arg).to_owned()).collect(),
        }
    }

    #[test]
    fn test_desktop_entry_contents() {
        let entry = desktop_entry(&config(
            "Mail Client",
            "/opt/mail client/mail",
            &["--minimized", "a\"b", "$HOME"],
        ));
        assert_eq!(
            entry,
            "[Desktop Entry]\n\
             Type=Application\n\
             Name=Mail Client\n\
             Exec=\"/opt/mail client/mail\" --minimized \"a\\\"b\" \"\\$HOME\"\n\
             TryExec=/opt/mail client/mail\n\
             X-GNOME-Autostart-enabled=true\n\
             Hidden=false\n"
        );
    }

    #[test]
    fn test_desktop_entry_escapes_values() {
        let entry = desktop_entry(&config("Mail\\Client\n2", "/opt/mail/mail", &[]));
        assert!(entry.contains("Name=Mail\\\\Client\\n2\n"));
        assert!(entry.contains("Exec=/opt/mail/mail\n"));
    }

    #[test]
    fn test_desktop_entry_status() {
        // The entry this crate writes stays enabled while its target exists.
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("mail");
        fs::write(&exe, "#!/bin/sh\n").unwrap();
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o700)).unwrap();
        let exe_path = exe.to_str().unwrap().to_owned();
        let entry = config("Mail", &exe_path, &[]);
        assert_eq!(
            desktop_entry_status(&desktop_entry(&entry)),
            AutostartStatus::Enabled
        );

        // Users may disable autostart by flipping either key.
        let disabled = desktop_entry(&entry).replace(
            "X-GNOME-Autostart-enabled=true",
            "X-GNOME-Autostart-enabled=false",
        );
        assert_eq!(
            desktop_entry_status(&disabled),
            AutostartStatus::Disabled
        );

        let hidden = format!("{}\nHidden=true\n", "[Desktop Entry]\nType=Application\n");
        assert_eq!(desktop_entry_status(&hidden), AutostartStatus::Disabled);

        // Keys in other groups and comments do not count.
        let other_group = "[Desktop Entry]\nType=Application\n\
                           [Other]\nHidden=true\n#Hidden=true\n";
        assert_eq!(
            desktop_entry_status(other_group),
            AutostartStatus::Enabled
        );
    }

    #[test]
    fn test_desktop_entry_try_exec() {
        // A missing target disables the entry.
        let missing = "[Desktop Entry]\nType=Application\nTryExec=/no-such-autostart-exe-9d3f\n";
        assert_eq!(desktop_entry_status(missing), AutostartStatus::Disabled);

        // A present but non-executable target disables the entry.
        let dir = tempfile::tempdir().unwrap();
        let plain = dir.path().join("plain");
        fs::write(&plain, "x").unwrap();
        let without_exec = format!(
            "[Desktop Entry]\nType=Application\nTryExec={}\n",
            plain.display()
        );
        assert_eq!(desktop_entry_status(&without_exec), AutostartStatus::Disabled);

        // An executable target keeps the entry enabled.
        fs::set_permissions(&plain, fs::Permissions::from_mode(0o700)).unwrap();
        let with_exec = format!(
            "[Desktop Entry]\nType=Application\nTryExec={}\n",
            plain.display()
        );
        assert_eq!(desktop_entry_status(&with_exec), AutostartStatus::Enabled);

        // A relative target is left to the desktop.
        let relative = "[Desktop Entry]\nType=Application\nTryExec=mail\n";
        assert_eq!(desktop_entry_status(relative), AutostartStatus::Enabled);
    }

    #[test]
    fn test_desktop_file_id() {
        assert_eq!(desktop_file_id("Mail Client"), "Mail-Client");
        assert_eq!(desktop_file_id("com.example.Mail_2"), "com.example.Mail_2");
        assert_eq!(desktop_file_id(""), "app");
    }

    #[test]
    fn test_entry_lifecycle_is_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("mail");
        fs::write(&exe, "#!/bin/sh\n").unwrap();
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o700)).unwrap();
        let exe_path = exe.to_str().unwrap().to_owned();
        let entry = config("Mail", &exe_path, &["--minimized"]);
        assert_eq!(
            entry_status(dir.path(), &entry).unwrap(),
            AutostartStatus::Disabled
        );

        write_entry(dir.path(), &entry).unwrap();
        assert_eq!(
            entry_status(dir.path(), &entry).unwrap(),
            AutostartStatus::Enabled
        );

        // Enabling again refreshes the entry instead of duplicating it.
        let refreshed = config("Mail", &exe_path, &["--hidden"]);
        write_entry(dir.path(), &refreshed).unwrap();
        assert_eq!(
            entry_status(dir.path(), &refreshed).unwrap(),
            AutostartStatus::Enabled
        );
        assert!(
            fs::read_to_string(entry_path(dir.path(), &refreshed))
                .unwrap()
                .contains("--hidden")
        );

        remove_entry(dir.path(), &refreshed).unwrap();
        assert_eq!(
            entry_status(dir.path(), &refreshed).unwrap(),
            AutostartStatus::Disabled
        );
        // Disabling again is not an error.
        remove_entry(dir.path(), &refreshed).unwrap();
    }

    #[test]
    fn test_entry_status_missing_dir_is_disabled() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("no-such-dir");
        let entry = config("Mail", "/opt/mail/mail", &[]);
        assert_eq!(
            entry_status(&missing, &entry).unwrap(),
            AutostartStatus::Disabled
        );
    }
}
