//! egui host adapter for the framework-free autostart core.
//!
//! [`Autostart`] registers and unregisters the current application with the
//! platform's native login-item mechanism through [`autostart_core::Autostart`];
//! this crate adds only the creating-thread check. The handle is intentionally
//! not `Send`, so the check is enforced at compile time on the thread that
//! builds it, which is the egui UI thread for interface applications.
//!
//! No egui type is needed: autostart performs no per-frame work and shows no
//! interface. Bare command-line tools without any interface use
//! `autostart-core` directly and arrange the main thread themselves.

mod host;

pub use autostart_core::{AutostartStatus, RegistrationMechanism, ScheduledTaskOptions};
pub use host::{Autostart, AutostartBuilder, Error, Result};
