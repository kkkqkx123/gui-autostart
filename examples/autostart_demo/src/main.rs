//! Windowless CLI demonstrating `autostart-host-gpui`.
//!
//! ```sh
//! cargo run -p autostart_demo -- status
//! cargo run -p autostart_demo -- enable
//! cargo run -p autostart_demo -- disable
//! cargo run -p autostart_demo -- verify   # enable → assert → disable, exit 0/1
//! cargo run -p autostart_demo -- probe    # core-only, no event loop
//! ```
//!
//! `verify` performs the full round trip with *independent* platform
//! assertions (not just the library's own `status()`): the Windows `Run`
//! value is read back through the raw registry API, on Linux the exact
//! `.desktop` file for the registration id is checked, and on macOS the
//! `SMAppService` state plus the fallback `LaunchAgent` plist are reported.
//! `probe` bypasses the GPUI host entirely and uses `autostart-core`
//! directly, so it runs headless and isolates platform failures from host
//! bridging.
#![allow(missing_docs)]

use anyhow::{Result, bail};
use gpui_kit::App;
use gpui_kit::platform as gpui_platform;

use autostart_host_gpui::{Autostart, AutostartStatus};

const APP_NAME: &str = "GPUI Autostart Example";

fn main() {
    let command = std::env::args().nth(1).unwrap_or_else(|| "status".into());
    if command == "probe" {
        if let Err(error) = probe_core() {
            eprintln!("autostart probe failed: {error:#}");
            std::process::exit(1);
        }
        return;
    }
    let mut exit_code = 0;
    gpui_platform::application().run(move |cx: &mut App| {
        if let Err(error) = run(&command, cx) {
            eprintln!("autostart example failed: {error:#}");
            exit_code = 1;
        }
        cx.quit();
        if exit_code != 0 {
            std::process::exit(exit_code);
        }
    });
}

fn run(command: &str, cx: &mut App) -> Result<()> {
    let autostart = Autostart::builder()
        .with_app_name(APP_NAME)
        .with_args(["--minimized"])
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
        "verify" => verify(&autostart, cx)?,
        other => eprintln!("unknown command `{other}`: expected status, enable, disable, verify or probe"),
    }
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
fn verify(autostart: &Autostart, cx: &mut App) -> Result<()> {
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
    assert_platform_footprint(&exe, autostart.registration_id(), &status, true)?;

    println!("[3/4] disable");
    autostart.disable(cx)?;

    println!("[4/4] assert disabled");
    let status = autostart.status(cx)?;
    if status.is_enabled() {
        bail!("status after disable is {status:?}, expected disabled");
    }
    assert_platform_footprint(&exe, autostart.registration_id(), &status, false)?;

    println!("verify: OK (enable → footprint → disable → clean)");
    Ok(())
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
    }

    #[cfg(target_os = "windows")]
    {
        let value = raw_run_value(APP_NAME);
        println!("probe Run value: {value:?}");
        println!("probe StartupApproved: {:?}", raw_startup_approved(APP_NAME));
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
