use std::{
    path::{Path, PathBuf},
    rc::Rc,
    thread::{self, ThreadId},
};

use autostart_core::{Autostart as CoreAutostart, AutostartStatus};

/// The result type returned by host operations.
pub type Result<T> = std::result::Result<T, Error>;

/// An error produced while registering or querying an auto-start entry.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// An operation was attempted from a thread other than the creating thread.
    #[error("auto-start operation must run on the GPUI thread")]
    WrongThread,

    /// The wrapped core operation failed.
    #[error(transparent)]
    Core(#[from] autostart_core::Error),
}

/// A cloneable handle to the platform's auto-start registration.
///
/// `Autostart` is intentionally not `Send`: the registration and the GPUI
/// application state it is used from are bound to the thread on which the
/// handle was built. All platform work forwards to
/// [`autostart_core::Autostart`]. Using the GPUI thread also keeps macOS
/// login-item calls on the main thread.
#[derive(Clone)]
pub struct Autostart {
    inner: Rc<AutostartInner>,
}

struct AutostartInner {
    core: CoreAutostart,
    thread_id: ThreadId,
}

/// Configures and creates an [`Autostart`].
#[must_use]
#[derive(Default)]
pub struct AutostartBuilder {
    inner: autostart_core::AutostartBuilder,
}

impl AutostartBuilder {
    /// Sets the name the platform shows for the registration, such as the
    /// registry value name on Windows, the `.desktop` file name on Linux, or
    /// the `LaunchAgent` label on macOS. Each platform keeps its own naming
    /// habit, so the stored identifier can differ across systems.
    /// Required before [`Self::build`]
    pub fn with_app_name(mut self, app_name: impl Into<String>) -> Self {
        self.inner = self.inner.with_app_name(app_name);
        self
    }

    /// Sets the executable the platform launches at login. Must be absolute.
    /// Defaults to `std::env::current_exe()`. Modern macOS registers the main
    /// application bundle and does not consume a custom path.
    pub fn with_exe_path(mut self, exe_path: impl Into<PathBuf>) -> Self {
        self.inner = self.inner.with_exe_path(exe_path);
        self
    }

    /// Replaces the arguments the platform passes to the executable at login.
    /// Linux, Windows, and the macOS fallback agent store them; modern macOS
    /// login items do not consume extra arguments.
    pub fn with_args(mut self, args: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.inner = self.inner.with_args(args);
        self
    }

    /// The configured application name.
    pub fn app_name(&self) -> Option<&str> {
        self.inner.app_name()
    }

    /// The configured executable path.
    pub fn exe_path(&self) -> Option<&Path> {
        self.inner.exe_path()
    }

    /// The configured launch arguments.
    pub fn args(&self) -> &[String] {
        self.inner.args()
    }

    /// Validates the settings and creates the [`Autostart`] handle.
    pub fn build(self) -> Result<Autostart> {
        Ok(Autostart {
            inner: Rc::new(AutostartInner {
                core: self.inner.build()?,
                thread_id: thread::current().id(),
            }),
        })
    }
}

impl Autostart {
    /// Starts building an auto-start registration.
    pub fn builder() -> AutostartBuilder {
        AutostartBuilder::default()
    }

    /// Registers the application to launch at login. Idempotent: calling this
    /// again refreshes the registration with the current settings.
    pub fn enable(&self, _cx: &mut gpui::App) -> Result<()> {
        self.check_thread()?;
        self.inner.core.enable()?;
        Ok(())
    }

    /// Removes the registration so the application no longer launches at
    /// login. Idempotent: removing an absent registration succeeds.
    pub fn disable(&self, _cx: &mut gpui::App) -> Result<()> {
        self.check_thread()?;
        self.inner.core.disable()?;
        Ok(())
    }

    /// Returns whether a registration exists.
    ///
    /// The result does not compare the stored executable and arguments
    /// against the current configuration, and it does not track switches the
    /// desktop or the system owns outside this registration.
    pub fn status(&self, _cx: &mut gpui::App) -> Result<AutostartStatus> {
        self.check_thread()?;
        Ok(self.inner.core.status()?)
    }

    /// Whether the application currently launches at login.
    ///
    /// See [`AutostartStatus::is_enabled`] for how the platform states map.
    pub fn is_enabled(&self, cx: &mut gpui::App) -> Result<bool> {
        Ok(self.status(cx)?.is_enabled())
    }

    /// The identifier the platform stores this registration under: the
    /// `.desktop` file name (without extension) on Linux, the `LaunchAgent`
    /// label on macOS (`SMAppService` registers the main app bundle and does
    /// not use it), and the `Run` registry value name on Windows. Linux and
    /// macOS sanitize the name while Windows keeps it verbatim, so the same
    /// application name can yield different identifiers per platform.
    pub fn registration_id(&self) -> &str {
        self.inner.core.registration_id()
    }

    fn check_thread(&self) -> Result<()> {
        if thread::current().id() == self.inner.thread_id {
            Ok(())
        } else {
            Err(Error::WrongThread)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static_assertions::assert_not_impl_any!(Autostart: Send, Sync);

    #[test]
    fn test_autostart_builder() {
        let builder = Autostart::builder();
        assert!(builder.app_name().is_none());
        assert!(builder.exe_path().is_none());
        assert!(builder.args().is_empty());

        let builder = Autostart::builder()
            .with_app_name("Mail")
            .with_exe_path("/opt/mail/mail")
            .with_args(["--minimized", "--hidden"]);
        assert_eq!(builder.app_name(), Some("Mail"));
        assert_eq!(builder.exe_path(), Some(Path::new("/opt/mail/mail")));
        assert_eq!(builder.args(), ["--minimized", "--hidden"]);

        let autostart = builder.build().unwrap();
        assert_eq!(autostart.registration_id(), "Mail");
    }

    #[test]
    fn test_autostart_builder_validation() {
        let missing_name = Autostart::builder()
            .with_exe_path("/opt/mail/mail")
            .build();
        assert!(matches!(
            missing_name,
            Err(Error::Core(autostart_core::Error::InvalidConfig(_)))
        ));

        let blank_name = Autostart::builder().with_app_name("   ").build();
        assert!(matches!(
            blank_name,
            Err(Error::Core(autostart_core::Error::InvalidConfig(_)))
        ));

        let relative_exe = Autostart::builder()
            .with_app_name("Mail")
            .with_exe_path("mail")
            .build();
        assert!(matches!(
            relative_exe,
            Err(Error::Core(autostart_core::Error::InvalidConfig(_)))
        ));
    }

    #[test]
    fn test_autostart_registration_id() {
        // The identifier is sanitized per platform: separators become `-`.
        let autostart = Autostart::builder().with_app_name("Mail Client").build().unwrap();
        assert_eq!(autostart.registration_id(), "Mail-Client");

        // Names that need no sanitizing pass through unchanged.
        let autostart = Autostart::builder()
            .with_app_name("com.example.Mail")
            .build()
            .unwrap();
        assert_eq!(autostart.registration_id(), "com.example.Mail");
    }
}
