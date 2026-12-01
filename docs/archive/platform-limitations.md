# Autostart — Platform Limitations (Archive)

Date: 2026-12-01. Companion to the platform table in `README.md`.
This document records the limitations that are by design or imposed by the
platform, so applications and reviewers know what to expect before filing
an issue.

The core registers the current application with the native login-item
mechanism: an XDG autostart `.desktop` file on Linux, the `HKCU\...\Run`
registry value on Windows, and `SMAppService` with a `LaunchAgent` fallback
on macOS. `status` reports whether a registration exists, not whether the
stored arguments still match the current configuration; on Linux a
`TryExec` target without an installed executable reports disabled.
`enable` refreshes the stored entry. The stored identifier follows each
platform's own naming habit, so the same application name maps to different
stored keys per platform.

## 1. Linux has no login daemon; the desktop owns the launch

The backend writes `$XDG_CONFIG_HOME/autostart/<id>.desktop` and nothing
else. Consequences that cannot be engineered away inside this crate:

- The file is honored only when the session runs something that processes
  XDG autostart (GNOME, KDE, systemd user sessions with autostart support).
  Tiling compositors without an autostart runner, containers, and headless
  servers accept the file and never launch it.
- `Hidden=true` removes the entry and `X-GNOME-Autostart-enabled=false`
  disables it; both are read from the `[Desktop Entry]` group. Generated
  entries carry `TryExec` naming the installed executable, and a missing
  or non-executable target reports disabled; entries without the field
  keep prior semantics. Remaining display conditions outside the entry
  (`OnlyShowIn`, `NotShowIn`, `NoDisplay`, DBus activation) are
  not tracked, so `status` can still report enabled while the desktop
  skips it for those reasons.
- Rewriting the entry refreshes it unconditionally. A user disable done by
  flipping the in-file keys is overwritten by the next `enable`.
- Two different application names can sanitize to the same file identifier;
  keep names filename-safe (reverse-DNS) to avoid collisions.

## 2. Windows registry is one switch among several

The backend reads and writes the value named verbatim after the application
in `HKCU\SOFTWARE\Microsoft\Windows\CurrentVersion\Run`. Consequences:

- `status` reflects that value only. Task Manager startup approval
  (`StartupApproved\Run`), group policy, Defender Application Control, and
  security software can prevent the launch without touching the value, so
  enabled does not guarantee launch.
- Rewriting the value refreshes it; a Task Manager disable is not cleared
  by rewriting, so `enable` can succeed while the system still blocks the
  entry. The probe reports the approval state separately.
- The `Run` key itself is expected to exist. `status` treats a missing key
  as disabled and `disable` treats it as success; `enable` creates the key
  before writing.
- Command lines follow `CreateProcess` quoting. The executable is always
  quoted; the probe reads the raw value back independently of the library.

## 3. macOS login items belong to the app bundle

On macOS 13 and later the backend registers the main application bundle
through `SMAppService`; on older systems it writes
`~/Library/LaunchAgents/<label>.plist` with `RunAtLoad`. Consequences:

- The system path ignores a custom executable path and extra arguments; the
  fallback file stores them. Passing arguments only affects the fallback.
- Registration requires an application bundle, a code signature, the main
  thread, and user approval in System Settings. `RequiresApproval` means
  registered but not yet launching; guide the user instead of retrying.
- An unsigned `cargo run` binary without a bundle fails to register. That is
  an environment limitation, not a library bug; the probe reports bundle,
  signature, and service state separately.
- The fallback file takes effect at the next login without invoking the
  loader. Management profiles can block login items independently of either
  path.

## 4. What is intentionally not tracked

- Stored executable and argument equality: existence is the contract, and
  content comparison would introduce a second source of truth.
- Cross-platform identifier unification: each platform keeps its native
  naming so system tools interoperate.
- Desktop approval states, display conditions, loader invocation, and change
  notifications: observing them would require undocumented formats or a
  resident watcher for no launch-time benefit.

## Verification matrix (manual, real sessions)

| Environment | Expect |
| ----------- | ------ |
| Linux GNOME/KDE, XDG autostart supported | file written, parsed back enabled, launch at next login |
| Linux executable deleted or non-executable | `Disabled` via `TryExec`, desktop skips it |
| Linux headless / no config dir | `NativeMessage(cannot resolve …)` or disabled on missing dir, app runs |
| Windows normal user | value written, raw read matches, launch at next login |
| Windows Task Manager disabled | value present, probe reports approval-blocked, system does not launch |
| Windows Run key missing (sandbox) | `status` disabled, `disable` success, `enable` recreates the key |
| macOS bundled + signed, approved | `Enabled`, launch at next login |
| macOS awaiting approval | `RequiresApproval`, guide to Settings, not a failure |
| macOS unsigned bare binary | native error, probe reports bundle/signature cause |
| macOS pre-13 / no service class | plist written, `plutil` clean, effect at next login |

`cargo run -p autostart_demo -- probe` is the first diagnostic step for any
case above (core handle, no event loop). `verify` scripts the round trip
`enable → footprint → disable → clean` against the same stored keys the
library uses.
