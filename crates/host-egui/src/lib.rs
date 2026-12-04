//! egui host adapter for the framework-free autostart core.
//!
//! [`Autostart`] registers and unregisters the current application with the
//! platform's native login-item mechanism through [`autostart_core::Autostart`];
//! this crate adds only the creating-thread check. The handle carries no extra
//! behavior: enabling refreshes the stored entry, disabling removes it, and
//! status reports only whether a registration exists. The stored identifier
//! follows each platform's naming habit, so the same application name can map
//! to different keys on different systems.
//!
//! The handle is intentionally not `Send`, so the check is enforced at compile
//! time on the thread that builds it, which is the egui UI thread for interface
//! applications. That thread is the main thread, which also satisfies the macOS
//! login-item threading expectation.
//!
//! No egui type is needed: autostart performs no per-frame work and shows no
//! interface, so there is nothing to bridge back into an update. There is
//! intentionally no pump or repaint hook here. Bare command-line tools without
//! any interface use `autostart-core` directly and arrange the main thread
//! themselves. Core and hosts hold no shared service, so mixing layers in one
//! process stays consistent; no exit release is needed, disable only when the
//! registration must go away.

mod host;

pub use autostart_core::{AutostartStatus, RegistrationMechanism, ScheduledTaskOptions};
pub use host::{Autostart, AutostartBuilder, Error, Result};
