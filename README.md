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

| Platform | Mechanism |
| --- | --- |
| macOS | `SMAppService` (macOS 13+); `~/Library/LaunchAgents/<label>.plist` otherwise |
| Windows | `HKCU\SOFTWARE\Microsoft\Windows\CurrentVersion\Run` registry value |
| Linux | `$XDG_CONFIG_HOME/autostart/<id>.desktop` |

## Platform notes

- **macOS**: `AutostartStatus::RequiresApproval` means the registration exists
  but the user has not approved the login item yet; guide them to
  System Settings → General → Login Items. `SMAppService` requires a
  code-signed application, registers the main application bundle, and ignores
a custom executable path or extra arguments; the `LaunchAgent` fallback stores
  them. Call on the main thread (the GPUI adapter already does). Both paths
  take effect at the next login. The `LaunchAgent` fallback (used when
  `SMAppService` is unavailable) writes the plist and lets the system load it
  at the next login; it does not run `launchctl`.
- **Windows**: the status reflects the `Run` registry value only. Startup
  approval states, group policies, and security software can prevent the
  launch without touching the `Run` key.
- **Linux**: the status reflects the `.desktop` file's own disable keys
  (`Hidden`, `X-GNOME-Autostart-enabled`) and its `TryExec` target: a
  missing or non-executable target reports disabled, entries without the
  field keep prior semantics. Display conditions and switches
  the desktop environment owns outside the entry are not tracked.

## Example

A windowless CLI that enables, disables and reports the registration:

```sh
cargo run -p autostart_demo -- status
cargo run -p autostart_demo -- enable
cargo run -p autostart_demo -- disable
```

## License

Apache-2.0
