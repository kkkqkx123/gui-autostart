//! Windowless CLI demonstrating `autostart-host-gpui`.
//!
//! ```sh
//! cargo run -p autostart_demo -- status
//! cargo run -p autostart_demo -- enable
//! cargo run -p autostart_demo -- disable
//! cargo run -p autostart_demo -- verify   # enable → assert → disable, exit 0/1
//! cargo run -p autostart_demo -- verify --mechanism all   # every mechanism for this platform
//! cargo run -p autostart_demo -- hosts    # core/cpui/egui/gpui parity, read-only
//! cargo run -p autostart_demo -- probe    # core-only, no event loop
//! ```
//!
//! `verify` performs the full round trip with *independent* platform
//! assertions (not just the library's own `status()`): the Windows `Run`
//! value is read back through the raw registry API, on Linux the exact
//! `.desktop` file for the registration id is checked, and on macOS the
//! `SMAppService` state plus the fallback `LaunchAgent` plist are reported.
//! `verify --mechanism all` repeats the round trip for every mechanism the
//! current platform supports, so one invocation covers native plus the
//! opt-in systemd unit / scheduled task paths. On Linux a present entry
//! that the desktop would still skip (`OnlyShowIn`, `NotShowIn`,
//! `NoDisplay`, `DBusActivatable`) is reported as a warning because
//! `status()` intentionally tracks only the entry's own disable keys.
//! `hosts` builds the same registration through `core` and each host adapter
//! and compares their identifiers and read-only statuses, proving the hosts
//! add only the thread check. `probe` bypasses the GPUI host entirely and
//! uses `autostart-core` directly, so it runs headless and isolates platform
//! failures from host bridging.
#![allow(missing_docs)]

use anyhow::{Result, bail};
use gpui_kit::App;
use gpui_kit::platform as gpui_platform;

use autostart_host_gpui::{Autostart, AutostartStatus, RegistrationMechanism};

const APP_NAME: &str = "GPUI Autostart Example";

fn main() {
    let mut args = std::env::args().skip(1);
    let mut command = "status".to_owned();
    let mut mechanism = "native".to_owned();
    while let Some(arg) = args.next() {
        if arg == "--mechanism" {
            mechanism = args.next().unwrap_or_else(|| "native".into());
        } else {
            command = arg;
        }
    }
    if command == "probe" {
        if let Err(error) = probe_core() {
            eprintln!("autostart probe failed: {error:#}");
            std::process::exit(1);
        }
        return;
    }
    let mut exit_code = 0;
    gpui_platform::application().run(move |cx: &mut App| {
        if let Err(error) = run(&command, &mechanism, cx) {
            eprintln!("autostart example failed: {error:#}");
            exit_code = 1;
        }
        cx.quit();
        if exit_code != 0 {
            std::process::exit(exit_code);
        }
    });
}

/// Maps a `--mechanism` name to the registration mechanism. The Flatpak
/// portal name is only valid when the crate ships the feature.
fn parse_mechanism(name: &str) -> Result<RegistrationMechanism> {
    match name {
        "native" => Ok(RegistrationMechanism::Native),
        "systemd-user-unit" => Ok(RegistrationMechanism::SystemdUserUnit),
        "scheduled-task" => Ok(RegistrationMechanism::ScheduledTask),
        #[cfg(all(feature = "flatpak-portal", target_os = "linux"))]
        "flatpak-portal" => Ok(RegistrationMechanism::FlatpakPortal),
        other => {
            bail!("unknown mechanism `{other}`: expected native, systemd-user-unit, scheduled-task or flatpak-portal")
        }
    }
}

fn run(command: &str, mechanism: &str, cx: &mut App) -> Result<()> {
    if command == "verify" && mechanism == "all" {
        return verify_all(cx);
    }
    let autostart = Autostart::builder()
        .with_app_name(APP_NAME)
        .with_args(["--minimized"])
        .with_mechanism(parse_mechanism(mechanism)?)
        .build()?;
    match command {
        "enable" => {
            autostart.enable(cx)?;
            println!("auto-start enabled");
        }
        "disable" => {
            autostart.disable(cx)?;
            println!("auto-start disabled");
        }
        "status" => {
            let status = autostart.status(cx)?;
            println!(
                "auto-start status: {status:?} (enabled: {})",
                status.is_enabled()
            );
            report_status_hint(&status);
        }
        "verify" => verify(&autostart, mechanism, cx)?,
        "hosts" => report_host_parity(cx)?,
        other => eprintln!("unknown command `{other}`: expected status, enable, disable, verify, hosts or probe"),
    }
    Ok(())
}

/// Every mechanism name `verify --mechanism all` should exercise on this
/// platform. The Flatpak portal only appears when the crate ships the
/// feature, because naming it otherwise would fail to build.
fn default_mechanisms() -> Vec<&'static str> {
    #[cfg(target_os = "linux")]
    {
        #[cfg(all(feature = "flatpak-portal", target_os = "linux"))]
        {
            return vec!["native", "systemd-user-unit", "flatpak-portal"];
        }
        #[cfg(not(all(feature = "flatpak-portal", target_os = "linux")))]
        {
            return vec!["native", "systemd-user-unit"];
        }
    }
    #[cfg(target_os = "windows")]
    {
        return vec!["native", "scheduled-task"];
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        return vec!["native"];
    }
}

/// Repeats the single-mechanism round trip for every supported mechanism so
/// one invocation covers the native path plus the opt-in unit / task paths.
/// A mechanism that reports `RequiresApproval` still counts as registered;
/// any other failure aborts the run with the mechanism name attached.
fn verify_all(cx: &mut App) -> Result<()> {
    for mechanism in default_mechanisms() {
        println!("verify mechanism: {mechanism}");
        let autostart = Autostart::builder()
            .with_app_name(APP_NAME)
            .with_args(["--minimized"])
            .with_mechanism(parse_mechanism(mechanism)?)
            .build()?;
        verify(&autostart, mechanism, cx)
            .map_err(|error| anyhow::anyhow!("mechanism {mechanism} failed: {error:#}"))?;
    }
    println!("verify all: OK");
    Ok(())
}

/// Builds the same registration through `core` and every host adapter and
/// compares the read-only view. The hosts own no platform logic, so their
/// identifiers and statuses must agree; any divergence is a host bridging
/// bug, not a platform difference. Never writes anything.
fn report_host_parity(cx: &mut App) -> Result<()> {
    let core = autostart_core::Autostart::builder()
        .with_app_name(APP_NAME)
        .with_args(["--minimized"])
        .build()?;
    let cpui = autostart_host_cpui::Autostart::builder()
        .with_app_name(APP_NAME)
        .with_args(["--minimized"])
        .build()?;
    let egui = autostart_host_egui::Autostart::builder()
        .with_app_name(APP_NAME)
        .with_args(["--minimized"])
        .build()?;
    let gpui = Autostart::builder()
        .with_app_name(APP_NAME)
        .with_args(["--minimized"])
        .build()?;
    let ids = [
        ("core", core.registration_id().to_owned()),
        ("cpui", cpui.registration_id().to_owned()),
        ("egui", egui.registration_id().to_owned()),
        ("gpui", gpui.registration_id().to_owned()),
    ];
    for (host, id) in &ids {
        println!("hosts {host} registration_id: {id}");
    }
    if !ids.iter().all(|(_, id)| id == &ids[0].1) {
        bail!("host registration identifiers diverge: {ids:?}");
    }
    let core_status = core.status()?;
    let cpui_status = cpui.status()?;
    let egui_status = egui.status()?;
    let gpui_status = gpui.status(cx)?;
    println!(
        "hosts status: core={core_status:?} cpui={cpui_status:?} egui={egui_status:?} gpui={gpui_status:?}"
    );
    if core_status != cpui_status || core_status != egui_status || core_status != gpui_status {
        bail!("host statuses diverge: core={core_status:?} cpui={cpui_status:?} egui={egui_status:?} gpui={gpui_status:?}");
    }
    println!("hosts: OK (identifiers and statuses agree, no registration changed)");
    Ok(())
}

fn report_status_hint(status: &AutostartStatus) {
    if matches!(status, AutostartStatus::RequiresApproval) {
        println!(
            "hint: registered but awaiting user approval; guide to System Settings → General → Login Items"
        );
    }
}

/// Round trip: enable → assert enabled through the library *and* through the
/// platform footprint → disable → assert both are gone.
fn verify(autostart: &Autostart, mechanism: &str, cx: &mut App) -> Result<()> {
    let exe = std::env::current_exe().expect("current executable path");

    println!("[1/4] enable");
    autostart.enable(cx)?;

    println!("[2/4] assert enabled");
    let status = autostart.status(cx)?;
    match &status {
        s if s.is_enabled() => {}
        AutostartStatus::RequiresApproval => {
            println!(
                "  macOS awaiting approval: registered, user must approve in System Settings"
            );
        }
        other => {
            bail!("status after enable is {other:?}, expected enabled");
        }
    }
    assert_mechanism_footprint(mechanism, &exe, autostart.registration_id(), &status, true)?;

    println!("[3/4] disable");
    autostart.disable(cx)?;

    println!("[4/4] assert disabled");
    let status = autostart.status(cx)?;
    if status.is_enabled() {
        bail!("status after disable is {status:?}, expected disabled");
    }
    assert_mechanism_footprint(mechanism, &exe, autostart.registration_id(), &status, false)?;

    println!("verify: OK (enable → footprint → disable → clean)");
    Ok(())
}

/// Dispatches the independent footprint assertion to the selected mechanism.
/// The native checks look at the platform footprint directly; the systemd
/// and scheduled-task checks run their platform query read-only. The Flatpak
/// portal offers no query, so only the library round trip runs there.
fn assert_mechanism_footprint(
    mechanism: &str,
    exe: &std::path::Path,
    registration_id: &str,
    status: &AutostartStatus,
    present: bool,
) -> Result<()> {
    match mechanism {
        "native" => assert_platform_footprint(exe, registration_id, status, present),
        "systemd-user-unit" => {
            let unit = format!("{registration_id}.service");
            let unit_path = dirs::config_dir().map(|dir| dir.join("systemd/user").join(&unit));
            let Some(unit_path) = unit_path else {
                bail!("cannot resolve the user configuration directory");
            };
            let file_exists = unit_path.exists();
            report_footprint(
                "systemd user unit file",
                &unit_path.display().to_string(),
                file_exists,
                present,
            )?;
            let output = std::process::Command::new("systemctl")
                .args(["--user", "is-enabled", &unit])
                .output()?;
            let enabled = String::from_utf8_lossy(&output.stdout).trim() == "enabled";
            report_footprint("systemd user unit", &unit, enabled, present)
        }
        "scheduled-task" => {
            let output = std::process::Command::new("schtasks")
                .args(["/query", "/tn", APP_NAME])
                .output()?;
            report_footprint("scheduled task", APP_NAME, output.status.success(), present)
        }
        "flatpak-portal" => {
            println!("  flatpak portal: no queryable footprint; library round trip only");
            Ok(())
        }
        other => bail!("unknown mechanism `{other}`"),
    }
}

/// Fails unless the read-only platform query agrees with `present`.
fn report_footprint(what: &str, name: &str, found: bool, present: bool) -> Result<()> {
    if found == present {
        println!("  {what} `{name}`: {} as expected", if present { "present" } else { "absent" });
        Ok(())
    } else {
        bail!("{what} `{name}` is {} but expected {}", if found { "present" } else { "absent" }, if present { "present" } else { "absent" });
    }
}

/// Independent of the library's `status()`: look at the actual platform
/// footprint. `present` selects the expected direction of the assertion.
fn assert_platform_footprint(
    exe: &std::path::Path,
    registration_id: &str,
    status: &AutostartStatus,
    present: bool,
) -> Result<()> {
    #[cfg(target_os = "windows")]
    {
        let _ = status;
        let value = raw_run_value(registration_id);
        let contains_exe = value
            .as_deref()
            .map(|v| v.contains(exe.to_string_lossy().as_ref()))
            .unwrap_or(false);
        let approval = raw_startup_approved(registration_id);
        if approval.is_some() {
            println!("  windows StartupApproved present: launch blocked despite Run value");
        }
        match (present, contains_exe) {
            (true, false) => {
                bail!(
                    "expected a `Run` value named {APP_NAME:?} pointing at {exe:?}, found {value:?}"
                );
            }
            (false, true) => {
                bail!(
                    "expected no `Run` value named {APP_NAME:?} after disable, found {value:?}"
                );
            }
            _ => println!("  windows footprint ok: {value:?}"),
        }
    }

    #[cfg(target_os = "linux")]
    {
        let _ = status;
        let Some(dir) = dirs::config_dir().map(|d| d.join("autostart")) else {
            bail!("cannot resolve the XDG config directory");
        };
        let exact = dir.join(format!("{registration_id}.desktop"));
        let exact_contents = std::fs::read_to_string(&exact).ok();
        let exact_hits = exact_contents
            .as_deref()
            .map(|c| c.contains(exe.to_string_lossy().as_ref()))
            .unwrap_or(false);
        if present && !exact_hits {
            bail!(
                "expected {} launching {exe:?}, found {}",
                exact.display(),
                exact_contents.unwrap_or_else(|| "none".into()),
            );
        }
        if !present && exact_contents.is_some() {
            bail!("expected no {} after disable", exact.display());
        }
        println!("  linux footprint ok: {}", exact.display());
        if present {
            if let Some(contents) = exact_contents.as_deref() {
                report_display_conditions(contents);
            }
        }
    }

    #[cfg(target_os = "macos")]
    {
        let _ = exe;
        if matches!(status, AutostartStatus::RequiresApproval) {
            println!("  macos footprint: SMAppService RequiresApproval (awaiting user)");
        } else {
            println!("  macos footprint: SMAppService status {status:?}");
        }
        if let Some(home) = dirs::home_dir() {
            let plist = home.join(format!(
                "Library/LaunchAgents/{registration_id}.plist"
            ));
            if plist.exists() {
                println!("  macos LaunchAgent plist present: {}", plist.display());
            } else if !present {
                println!("  macos LaunchAgent plist absent (expected for SM path)");
            }
        }
    }

    #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
    {
        let _ = (exe, registration_id, status, present);
        println!("unsupported platform for footprint check");
    }

    Ok(())
}

/// Warns about entry keys the desktop owns outside the library status.
/// `status()` tracks only the entry's own disable keys and its `TryExec`
/// target; these display conditions can still keep a present entry from
/// launching, so the verify step reports them without failing.
#[cfg(target_os = "linux")]
fn report_display_conditions(contents: &str) {
    for key in [
        "OnlyShowIn=",
        "NotShowIn=",
        "NoDisplay=true",
        "DBusActivatable=true",
    ] {
        let hit = contents
            .lines()
            .any(|line| line.trim_start().starts_with(key));
        if hit {
            println!(
                "  linux note: entry sets {key} the desktop may skip launch despite enabled status"
            );
        }
    }
}

/// Core-only probe without any event loop. Uses `autostart-core` directly so
/// headless sessions can distinguish environment failures from host bugs.
fn probe_core() -> Result<()> {
    let core = autostart_core::Autostart::builder()
        .with_app_name(APP_NAME)
        .with_args(["--minimized"])
        .build()?;
    let exe = std::env::current_exe().unwrap_or_else(|_| std::path::PathBuf::from("<unknown>"));
    println!("probe app_name: {APP_NAME:?}");
    println!("probe registration_id: {:?}", core.registration_id());
    println!("probe exe: {}", exe.display());

    #[cfg(target_os = "linux")]
    {
        match dirs::config_dir() {
            Some(dir) => {
                let path = dir.join(format!("autostart/{}.desktop", core.registration_id()));
                println!("probe config_dir: {}", dir.display());
                match std::fs::read_to_string(&path) {
                    Ok(contents) => println!(
                        "probe entry present: {} (hits exe: {})",
                        path.display(),
                        contents.contains(exe.to_string_lossy().as_ref()),
                    ),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        println!("probe entry absent: {}", path.display());
                    }
                    Err(e) => println!("probe entry unreadable: {e}"),
                }
                println!(
                    "probe session: XDG_SESSION_TYPE={:?} XDG_CURRENT_DESKTOP={:?}",
                    std::env::var("XDG_SESSION_TYPE").ok(),
                    std::env::var("XDG_CURRENT_DESKTOP").ok(),
                );
            }
            None => println!("probe config_dir: unresolvable"),
        }
        report_linux_shapes(core.registration_id());
    }

    #[cfg(target_os = "windows")]
    {
        let value = raw_run_value(APP_NAME);
        println!("probe Run value: {value:?}");
        println!("probe StartupApproved: {:?}", raw_startup_approved(APP_NAME));
        report_windows_shapes(APP_NAME);
    }

    #[cfg(target_os = "macos")]
    {
        match dirs::home_dir() {
            Some(home) => {
                let plist = home.join(format!(
                    "Library/LaunchAgents/{}.plist",
                    core.registration_id()
                ));
                println!(
                    "probe LaunchAgent plist: {} present={}",
                    plist.display(),
                    plist.exists(),
                );
            }
            None => println!("probe home: unresolvable"),
        }
        println!("probe note: SMAppService needs bundle + signature + main thread + approval");
    }

    match core.status() {
        Ok(status) => {
            println!("probe status: {status:?} (enabled: {})", status.is_enabled());
            report_status_hint(&status);
        }
        Err(error) => println!("probe status failed: {error:#}"),
    }
    println!("probe: done (no registration changed)");
    Ok(())
}

/// Read-only report of the launch shapes this crate does not register:
/// system-level autostart directories, user systemd units, and the sandbox
/// forms (Flatpak background portal, Snap). Never writes anything.
#[cfg(target_os = "linux")]
fn report_linux_shapes(registration_id: &str) {
    // System-level XDG autostart directories (`XDG_CONFIG_DIRS`, defaulting
    // to /etc/xdg): same-named entries launch for every session.
    let mut roots: Vec<std::path::PathBuf> = vec!["/etc/xdg/autostart".into()];
    if let Ok(dirs) = std::env::var("XDG_CONFIG_DIRS") {
        for dir in dirs.split(':').filter(|d| !d.is_empty()) {
            roots.push(std::path::PathBuf::from(dir).join("autostart"));
        }
    }
    for root in roots {
        let entry = root.join(format!("{registration_id}.desktop"));
        if entry.exists() {
            println!(
                "probe system entry: {} (read-only; this crate does not write it)",
                entry.display()
            );
        }
    }

    // User systemd unit shape: report presence of the unit directory and the
    // manager; enabling a unit is not part of this crate.
    if let Some(home) = dirs::home_dir() {
        let unit_dir = home.join(".config/systemd/user");
        println!(
            "probe systemd user unit: dir={} exists={} systemctl-in-path={}",
            unit_dir.display(),
            unit_dir.exists(),
            systemctl_in_path(),
        );
    }

    let flatpak = std::path::Path::new("/.flatpak-info").exists();
    let snap = std::env::var("SNAP").ok().map(|_| ()).is_some();
    println!(
        "probe sandbox: flatpak={flatpak} snap={snap} \
         (sandboxes need the background portal or a forwarded autostart path)"
    );
}

#[cfg(target_os = "linux")]
fn systemctl_in_path() -> bool {
    std::env::var("PATH")
        .map(|paths| {
            paths
                .split(':')
                .any(|p| std::path::Path::new(p).join("systemctl").exists())
        })
        .unwrap_or(false)
}

/// Read-only report of the Windows launch shapes this crate does not
/// register: Startup-folder shortcuts and same-named scheduled tasks
/// (delayed or elevated). Never writes anything and never parses the
/// undocumented `StartupApproved` blob beyond its presence.
#[cfg(target_os = "windows")]
fn report_windows_shapes(app_name: &str) {
    use std::os::windows::process::CommandExt;

    if let Some(appdata) = std::env::var_os("APPDATA") {
        let startup = std::path::PathBuf::from(appdata)
            .join(r"Microsoft\Windows\Start Menu\Programs\Startup");
        let names: Vec<String> = std::fs::read_dir(&startup)
            .map(|entries| {
                entries
                    .filter_map(|e| e.ok())
                    .filter(|e| {
                        e.path()
                            .file_stem()
                            .map(|s| s.to_string_lossy().starts_with(app_name))
                            .unwrap_or(false)
                    })
                    .map(|e| e.path().file_name().unwrap_or_default().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        if names.is_empty() {
            println!("probe startup folder: no {app_name:?} shortcut");
        } else {
            println!("probe startup folder: {names:?} (read-only)");
        }
    }

    let query = std::process::Command::new("schtasks")
        .args(["/query", "/tn", app_name])
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .output();
    match query {
        Ok(output) if output.status.success() => println!(
            "probe scheduled task: {app_name:?} exists (read-only; this crate registers the Run key)"
        ),
        _ => println!("probe scheduled task: {app_name:?} absent"),
    }
}

/// Read the raw `HKCU\...\Run` value named `name` through the registry API,
/// bypassing the library. `None` when the value does not exist.
#[cfg(target_os = "windows")]
fn raw_run_value(name: &str) -> Option<String> {
    raw_registry_string(
        "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Run",
        name,
    )
}

/// Read the raw `HKCU\...\StartupApproved\Run` blob presence for `name`.
/// `Some` means the shell tracks an approval record (possibly disabled).
#[cfg(target_os = "windows")]
fn raw_startup_approved(name: &str) -> Option<Vec<u8>> {
    raw_registry_bytes(
        "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run",
        name,
    )
}

#[cfg(target_os = "windows")]
fn raw_registry_string(subkey: &str, name: &str) -> Option<String> {
    use windows::Win32::Foundation::WIN32_ERROR;
    use windows::Win32::System::Registry::{
        HKEY_CURRENT_USER, RRF_RT_ANY, RegGetValueW,
    };
    use windows::core::PCWSTR;

    let subkey_w: Vec<u16> = subkey.encode_utf16().chain(std::iter::once(0)).collect();
    let name_w: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    let mut buffer = [0u16; 2048];
    let mut length = (buffer.len() * 2) as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey_w.as_ptr()),
            PCWSTR(name_w.as_ptr()),
            RRF_RT_ANY,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut length),
        )
    };
    if status != WIN32_ERROR(0) {
        return None;
    }
    let used = (length as usize / 2).min(buffer.len());
    let end = buffer[..used].iter().position(|&c| c == 0).unwrap_or(used);
    Some(String::from_utf16_lossy(&buffer[..end]))
}

#[cfg(target_os = "windows")]
fn raw_registry_bytes(subkey: &str, name: &str) -> Option<Vec<u8>> {
    use windows::Win32::Foundation::WIN32_ERROR;
    use windows::Win32::System::Registry::{
        HKEY_CURRENT_USER, RRF_RT_ANY, RegGetValueW,
    };
    use windows::core::PCWSTR;

    let subkey_w: Vec<u16> = subkey.encode_utf16().chain(std::iter::once(0)).collect();
    let name_w: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    let mut buffer = [0u8; 512];
    let mut length = buffer.len() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey_w.as_ptr()),
            PCWSTR(name_w.as_ptr()),
            RRF_RT_ANY,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut length),
        )
    };
    if status != WIN32_ERROR(0) {
        return None;
    }
    Some(buffer[..length as usize].to_vec())
}
