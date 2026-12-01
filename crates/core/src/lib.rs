//! Framework-free native auto-start (launch at login) integration.
//!
//! [`Autostart`] registers and unregisters the current application with the
//! platform's native login-item mechanism: `SMAppService` (with a
//! `LaunchAgent` fallback) on macOS, the `HKCU\...\Run` registry key on
//! Windows, and an XDG autostart `.desktop` file on Linux.
//!
//! This crate depends on no UI framework: any Rust program (a bare CLI, a
//! background service, or an application built on any desktop framework) uses
//! it directly. Framework adapters live in sibling crates (for example
//! `autostart-host-gpui`, which adds the GPUI thread check and takes the
//! framework's application handle); they forward to this crate and own no
//! platform logic themselves.
//!
//! Status reports whether a registration exists, not whether its stored
//! executable and arguments still match the current configuration. Calling
//! `enable` again refreshes the stored entry.
//!
//! The stored identifier follows each platform's own naming habit, so the
//! same application name maps to different keys on different systems. On
//! modern macOS the system registers the main application bundle itself and
//! does not consume a custom executable path or extra arguments; the fallback
//! agent file does. macOS callers arrange to run on the main thread; the GPUI
//! adapter already guarantees this for application code.

mod autostart;
mod backend;
mod error;

pub use autostart::{Autostart, AutostartBuilder, AutostartStatus, RegistrationMechanism, ScheduledTaskOptions};
pub use error::{Error, Result};
