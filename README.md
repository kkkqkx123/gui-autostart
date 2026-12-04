[English](README.md) | 简体中文

# autostart

Native auto-start (launch at login) integration, split into a framework-free
core and thin host adapters.

- Registers the application with the platform's native login-item mechanism:
  `SMAppService` (with a `LaunchAgent` fallback) on macOS, the
  `HKCU\...\Run` registry key on Windows, and an XDG autostart `.desktop` file
  on Linux.
- `autostart-core`: no UI framework dependency. Any Rust program (a bare CLI,
  a background service, or an app built on any desktop framework) uses it
  directly; its handle is `Send + Sync`.
- `autostart-host-gpui`: the GPUI adapter. It adds the GPUI thread check and
  takes the selected GPUI flavor's `gpui::App` on every operation. The
  `Autostart` handle is not `Send`: create and use it on the GPUI thread,
  like every other handle into application state.

## Usage

Framework-free (any Rust program):

```toml
[dependencies]
autostart-core = "0.1"
```

```rust
use autostart_core::Autostart;

let autostart = Autostart::builder()
    .with_app_name("Mail")
    .with_args(["--minimized"])
    .build()?;

if !autostart.is_enabled()? {
    autostart.enable()?;
}
```

GPUI application:

```toml
[dependencies]
gpui-kit = "0.8"
autostart-host-gpui = { version = "0.1", default-features = false, features = ["gpui-kit"] }
```

```rust
use autostart_host_gpui::Autostart;

let autostart = Autostart::builder()
    .with_app_name("Mail")
    .with_args(["--minimized"])
    .build()?;

if !autostart.is_enabled(cx)? {
    autostart.enable(cx)?;
}
```

`app_name` names the registration (the registry value name, the `.desktop` file
name, the `LaunchAgent` label). Linux and macOS sanitize the name while
Windows keeps it verbatim, so the same name can map to different stored keys
per platform. The executable defaults to `std::env::current_exe()` and must
be absolute. `status` reports whether a registration exists, not whether the
stored executable and arguments still match the current configuration.
`enable` and `disable` are idempotent: `enable` refreshes the registration
with the current settings, and `disable` succeeds when nothing is registered.

## Framework integration

The core handle is `Send + Sync` and performs no callbacks, so it needs no
pump, waker, or repaint hook. Each host adapter forwards to the core and adds
only the creating-thread check (`Rc` plus thread identity, `WrongThread` on
misuse), which on every framework lands on its main or UI thread and also
satisfies the macOS login-item threading expectation. The GPUI host takes the
selected flavor's `gpui::App` on every call to pin usage to the GPUI thread;
the CPUI and egui hosts take no framework type. Core and hosts hold no shared
service, so mixing layers in one process stays consistent; the `hosts` probe
command builds the same registration through all four and asserts equal
identifiers and statuses without writing anything.

## Selecting a GPUI flavor (host crate only)

| feature | GPUI flavor |
| --- | --- |
| `gpui-kit` (default) | GPUI Kit (`gpui-pre`) |
| `gpui-fast` | GPUI Fast |

Disable default features and enable exactly one. The flavor must match the GPUI
the application itself builds against, because every operation takes that
flavor's `gpui::App`. `autostart-core` has no flavor: it depends on no UI
framework at all.

## Platform mechanisms

`RegistrationMechanism::Native` is each platform's primary path. The other
mechanisms are opt-in through `AutostartBuilder::with_mechanism` and are
rejected at `build()` on platforms that do not support them.

| Platform | Mechanism |
| --- | --- |
| macOS | `SMAppService` (macOS 13+); `~/Library/LaunchAgents/<label>.plist` otherwise (`Native` only) |
| Windows | `HKCU\SOFTWARE\Microsoft\Windows\CurrentVersion\Run` registry value (`Native`), or a Task Scheduler task with a logon trigger (`ScheduledTask`) |
| Linux | `$XDG_CONFIG_HOME/autostart/<id>.desktop` (`Native`), a systemd user unit (`SystemdUserUnit`), or the Flatpak background portal (`FlatpakPortal`, behind the `flatpak-portal` feature) |

`ScheduledTask` accepts `ScheduledTaskOptions` (through
`with_scheduled_task_options`): a logon delay and an elevated run level.
Registering an elevated task from a non-admin process still succeeds; the
launch then needs the user's approval at logon.

## Platform notes

- **macOS**: `AutostartStatus::RequiresApproval` means the registration exists
  but the user has not approved the login item yet; guide them to
  System Settings → General → Login Items. `SMAppService` requires a
  code-signed application, registers the main application bundle, and ignores
  a custom executable path or extra arguments; the `LaunchAgent` fallback stores
  them. Call on the main thread (the GPUI adapter already does). Both paths
  take effect at the next login. The `LaunchAgent` fallback (used when
  `SMAppService` is unavailable) writes the plist and lets the system load it
  at the next login; it does not run `launchctl`. An app that needs launch
  arguments under `SMAppService` wraps them in a small launcher script or
  binary and registers that — the library does not assemble launchers. Managed
  profiles (MDM) can block login items entirely while the registration still
  reports as present.
- **Windows**: the status reflects the `Run` registry value only. Startup
  approval states, group policies, and security software can prevent the
  launch without touching the `Run` key. Startup-folder shortcuts are not
  registered here; the `autostart_demo` probe reports them read-only and never
  parses the undocumented `StartupApproved` blob beyond its presence.
- **Linux**: the status reflects the `.desktop` file's own disable keys
  (`Hidden`, `X-GNOME-Autostart-enabled`) and its `TryExec` target: a
  missing or non-executable target reports disabled, entries without the
  field keep prior semantics. Display conditions and switches
  the desktop environment owns outside the entry are not tracked. A session
  without an autostart runner (tiling compositors, containers, headless
  servers) accepts the entry but never launches it.
- **systemd user unit (Linux)**: writes
  `~/.config/systemd/user/<id>.service` and enables it through
  `systemctl --user`. The unit name matches the `.desktop` file name, so the
  two mechanisms address the same identifier. Without a systemd user session
  (`systemctl` missing or no `XDG_RUNTIME_DIR`) the operation reports an
  error instead of silently succeeding. Status reads the unit file plus
  `systemctl --user is-enabled`.
- **Flatpak portal (Linux, `flatpak-portal` feature)**: requests the
  `org.freedesktop.portal.Background` autostart inside a Flatpak sandbox
  (`/.flatpak-info` required). Disable re-requests with `autostart=false`;
  the portal has no dedicated revoke. Status is not queryable through the
  portal and reports an error instead of a misleading state. Only the main
  command reaches the portal; sandbox visibility is the portal's decision.

## Example

A windowless CLI that enables, disables and reports the registration:

```sh
cargo run -p autostart_demo -- status
cargo run -p autostart_demo -- enable
cargo run -p autostart_demo -- disable
# Round trip: enable → assert the platform footprint → disable → assert clean
cargo run -p autostart_demo -- verify
# Every mechanism the current platform supports in one invocation
cargo run -p autostart_demo -- verify --mechanism all
# The same round trip through an opt-in mechanism
cargo run -p autostart_demo -- verify --mechanism systemd-user-unit   # Linux
cargo run -p autostart_demo -- verify --mechanism scheduled-task      # Windows
# Cross-host parity: same identifier and status through core/cpui/egui/gpui, read-only
cargo run -p autostart_demo -- hosts
# Read-only environment and footprint report; changes no registration
cargo run -p autostart_demo -- probe
```

## License

Apache-2.0
