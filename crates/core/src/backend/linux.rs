use std::{
    fs, io,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
};

use crate::{
    Error, Result,
    autostart::{AutostartConfig, AutostartStatus, RegistrationMechanism},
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
        match config.mechanism {
            RegistrationMechanism::Native => write_entry(&autostart_dir()?, config),
            RegistrationMechanism::SystemdUserUnit => systemd_enable(config),
            #[cfg(all(feature = "flatpak-portal", target_os = "linux"))]
            RegistrationMechanism::FlatpakPortal => flatpak_portal::enable(config),
            RegistrationMechanism::ScheduledTask => Err(Error::InvalidConfig(
                "the scheduled-task mechanism is not supported on Linux".to_owned(),
            )),
        }
    }

    pub(crate) fn disable(&self, config: &AutostartConfig) -> Result<()> {
        match config.mechanism {
            RegistrationMechanism::Native => remove_entry(&autostart_dir()?, config),
            RegistrationMechanism::SystemdUserUnit => systemd_disable(config),
            #[cfg(all(feature = "flatpak-portal", target_os = "linux"))]
            RegistrationMechanism::FlatpakPortal => flatpak_portal::disable(config),
            RegistrationMechanism::ScheduledTask => Err(Error::InvalidConfig(
                "the scheduled-task mechanism is not supported on Linux".to_owned(),
            )),
        }
    }

    pub(crate) fn status(&self, config: &AutostartConfig) -> Result<AutostartStatus> {
        match config.mechanism {
            RegistrationMechanism::Native => entry_status(&autostart_dir()?, config),
            RegistrationMechanism::SystemdUserUnit => systemd_status(config),
            #[cfg(all(feature = "flatpak-portal", target_os = "linux"))]
            RegistrationMechanism::FlatpakPortal => flatpak_portal::status(config),
            RegistrationMechanism::ScheduledTask => Err(Error::InvalidConfig(
                "the scheduled-task mechanism is not supported on Linux".to_owned(),
            )),
        }
    }
}

/// The Flatpak background portal registration, available only inside a
/// Flatpak sandbox and behind the `flatpak-portal` feature. The portal owns
/// the stored registration; this crate only requests or refreshes it, so
/// `exe_path` and `args` reach the portal as the main command only.
#[cfg(all(feature = "flatpak-portal", target_os = "linux"))]
mod flatpak_portal {
    use std::collections::HashMap;

    use zbus::zvariant::Value;

    use super::*;

    const PORTAL_DESTINATION: &str = "org.freedesktop.portal.Desktop";
    const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
    const PORTAL_INTERFACE: &str = "org.freedesktop.portal.Background";

    pub(super) fn enable(config: &AutostartConfig) -> Result<()> {
        if !Path::new("/.flatpak-info").exists() {
            return Err(Error::InvalidConfig(
                "the flatpak-portal mechanism requires a Flatpak sandbox".to_owned(),
            ));
        }
        request_background(config, true)
    }

    /// The portal has no dedicated revoke call: disabling re-requests the
    /// background registration with `autostart=false`, which overwrites the
    /// previous request.
    pub(super) fn disable(config: &AutostartConfig) -> Result<()> {
        request_background(config, false)
    }

    /// Portal existence semantics do not hold: the portal owns the stored
    /// registration and offers no query, so an explicit error beats a
    /// misleading report.
    pub(super) fn status(_config: &AutostartConfig) -> Result<AutostartStatus> {
        Err(Error::native_message(
            "flatpak-portal: status is not queryable through the portal",
        ))
    }

    /// Calls `RequestBackground` with the registration options. The call
    /// runs synchronously on the calling thread through the zbus blocking
    /// API; no async runtime or resident listener is spawned.
    fn request_background(config: &AutostartConfig, autostart: bool) -> Result<()> {
        let app_id = std::env::var("FLATPAK_ID").map_err(|_| {
            Error::native_message("flatpak-portal: FLATPAK_ID is not set in the sandbox")
        })?;
        let command = config
            .exe_path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .ok_or_else(|| {
                Error::InvalidConfig(format!(
                    "exe_path has no file name: {}",
                    config.exe_path.display()
                ))
            })?;

        // The portal expects the options as an `a{sv}` dictionary.
        let mut options: HashMap<&str, Value> = HashMap::new();
        options.insert("reason", Value::new(config.app_name.clone()));
        options.insert("autostart", Value::new(autostart));
        options.insert("dbus-activatable", Value::new(false));
        options.insert("command", Value::new(command));

        let connection = zbus::blocking::Connection::session().map_err(Error::native)?;
        connection
            .call_method(
                Some(PORTAL_DESTINATION),
                PORTAL_PATH,
                Some(PORTAL_INTERFACE),
                "RequestBackground",
                &(app_id, options),
            )
            .map_err(Error::native)?;
        Ok(())
    }
}

/// The systemd user directory under the user configuration directory.
fn systemd_unit_path(config: &AutostartConfig) -> Result<PathBuf> {
    dirs::config_dir()
        .map(|dir| {
            dir.join("systemd/user")
                .join(format!("{}.service", desktop_file_id(&config.app_name)))
        })
        .ok_or_else(|| Error::native_message("cannot resolve the user configuration directory"))
}

/// Builds the systemd user unit stored for the registration. The unit name
/// matches the `.desktop` file name, so both mechanisms stay consistent.
fn systemd_unit(config: &AutostartConfig) -> String {
    let mut exec = quote_exec_arg(&config.exe_path.to_string_lossy());
    for arg in &config.args {
        exec.push(' ');
        exec.push_str(&quote_exec_arg(arg));
    }
    format!(
        "[Unit]\n\
         Description={}\n\n\
         [Service]\n\
         Type=exec\n\
         ExecStart={}\n\n\
         [Install]\n\
         WantedBy=default.target\n",
        escape_value(&config.app_name),
        exec,
    )
}

/// Runs `systemctl --user <args…>` and returns its combined output.
fn systemctl(args: &[&str]) -> Result<std::process::Output> {
    Command::new("systemctl")
        .arg("--user")
        .args(args)
        .output()
        .map_err(|error| {
            Error::native_message(format!(
                "systemd-user-unit: the systemd user session is not available ({error})"
            ))
        })
}

/// Reports the mechanism-unavailable error for a failed `systemctl` call.
fn systemctl_error(args: &[&str], output: &std::process::Output) -> Error {
    Error::native_message(format!(
        "systemd-user-unit: systemctl --user {} failed: {}",
        args.join(" "),
        String::from_utf8_lossy(&output.stderr).trim()
    ))
}

/// Writes the unit file and enables it through `systemctl --user`.
fn systemd_enable(config: &AutostartConfig) -> Result<()> {
    let path = systemd_unit_path(config)?;
    fs::create_dir_all(path.parent().expect("unit path has a parent")).map_err(Error::native)?;
    fs::write(&path, systemd_unit(config)).map_err(Error::native)?;
    let unit = format!("{}.service", desktop_file_id(&config.app_name));
    let output = systemctl(&["daemon-reload"])?;
    if !output.status.success() {
        return Err(systemctl_error(&["daemon-reload"], &output));
    }
    let output = systemctl(&["enable", &unit])?;
    if !output.status.success() {
        return Err(systemctl_error(&["enable", &unit], &output));
    }
    Ok(())
}

/// Disables the unit through `systemctl --user` and removes the unit file.
/// An absent unit file is success, so `disable` stays idempotent.
fn systemd_disable(config: &AutostartConfig) -> Result<()> {
    let path = systemd_unit_path(config)?;
    if !path.exists() {
        return Ok(());
    }
    let unit = format!("{}.service", desktop_file_id(&config.app_name));
    let output = systemctl(&["disable", &unit])?;
    if !output.status.success() {
        return Err(systemctl_error(&["disable", &unit], &output));
    }
    fs::remove_file(&path).map_err(Error::native)
}

/// Reads the unit state: the unit file plus `is-enabled`. Only an
/// `enabled` report counts as enabled; other stored states count as
/// disabled. Transport failures still report an error.
fn systemd_status(config: &AutostartConfig) -> Result<AutostartStatus> {
    let path = systemd_unit_path(config)?;
    if !path.exists() {
        return Ok(AutostartStatus::Disabled);
    }
    let unit = format!("{}.service", desktop_file_id(&config.app_name));
    let output = systemctl(&["is-enabled", &unit])?;
    let state = String::from_utf8_lossy(&output.stdout);
    if state.trim() == "enabled" {
        return Ok(AutostartStatus::Enabled);
    }
    if !String::from_utf8_lossy(&output.stderr).trim().is_empty() {
        return Err(systemctl_error(&["is-enabled", &unit], &output));
    }
    Ok(AutostartStatus::Disabled)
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
        AutostartConfig::native(
            app_name.to_owned(),
            exe_path.into(),
            args.iter().map(|arg| (*arg).to_owned()).collect(),
        )
    }

    #[test]
    fn test_systemd_unit_contents() {
        let config = config("Mail Client", "/opt/mail/mail", &["--minimized"]);
        let unit = systemd_unit(&config);
        assert!(unit.contains("Description=Mail Client\n"));
        assert!(unit.contains("Type=exec\n"));
        assert!(unit.contains("ExecStart=/opt/mail/mail --minimized\n"));
        assert!(unit.contains("WantedBy=default.target\n"));

        // The unit name follows the desktop file id, so both mechanisms
        // address the same registration identifier.
        let path = systemd_unit_path(&config).unwrap();
        assert!(path
            .file_name()
            .is_some_and(|name| name.to_string_lossy() == "Mail-Client.service"));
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
