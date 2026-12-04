//! GPUI host adapter for the framework-free autostart core.
//!
//! [`Autostart`] registers and unregisters the current application with the
//! platform's native login-item mechanism through
//! [`autostart_core::Autostart`]; this crate adds only the GPUI thread check
//! and takes the selected GPUI flavor's `gpui::App` on every operation, like
//! every other handle into application state. The handle carries no extra
//! behavior: enabling refreshes the stored entry, disabling removes it, and
//! status reports only whether a registration exists. The stored identifier
//! follows each platform's naming habit, so the same application name can map
//! to different keys on different systems.
//!
//! There is intentionally no per-frame work to pump and nothing to wake up:
//! autostart performs no callbacks and shows no interface. Do not add a pump,
//! waker, or repaint hook here.
//!
//! Select exactly one GPUI flavor: `gpui-kit` (GPUI Kit's `gpui-pre` types,
//! the default) or `gpui-fast` (GPUI Fast). Disable default features when
//! selecting the alternative. The selected flavor must be the same GPUI the
//! application itself builds against.
//!
//! `Autostart` is not `Send`: create it and call it on the GPUI thread. The
//! GPUI thread is the main thread, which also satisfies the macOS login-item
//! threading expectation. Bare command-line tools without GPUI use
//! `autostart-core` directly and arrange the main thread themselves. Core and
//! hosts hold no shared service, so mixing layers in one process stays
//! consistent; no pump and no exit release are needed, disable only when the
//! registration must go away.

#[cfg(all(feature = "gpui-kit", feature = "gpui-fast"))]
compile_error!(
    "features `gpui-kit` and `gpui-fast` are mutually exclusive; use default-features = false and select exactly one backend"
);

#[cfg(not(any(feature = "gpui-kit", feature = "gpui-fast")))]
compile_error!("enable exactly one of the `gpui-kit` or `gpui-fast` features");

#[cfg(all(feature = "gpui-kit", not(feature = "gpui-fast")))]
extern crate gpui_kit_backend as gpui;
#[cfg(all(feature = "gpui-fast", not(feature = "gpui-kit")))]
extern crate gpui_fast_backend as gpui;

mod host;

pub use autostart_core::{AutostartStatus, RegistrationMechanism, ScheduledTaskOptions};
pub use host::{Autostart, AutostartBuilder, Error, Result};
