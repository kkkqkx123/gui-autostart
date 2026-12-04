use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::{Error, Result, backend::{self, PlatformAutostart}};

/// The registration settings every platform backend receives.
#[derive(Clone, Debug)]
pub(crate) struct AutostartConfig {
    pub(crate) app_name: String,
    pub(crate) exe_path: PathBuf,
    pub(crate) args: Vec<String>,
    pub(crate) mechanism: RegistrationMechanism,
    #[cfg(target_os = "windows")]
    pub(crate) scheduled_task_options: ScheduledTaskOptions,
}

impl AutostartConfig {
    /// A `Native`-mechanism config for backend tests and helpers.
    #[cfg(test)]
    pub(crate) fn native(app_name: String, exe_path: PathBuf, args: Vec<String>) -> Self {
        Self {
            app_name,
            exe_path,
            args,
            mechanism: RegistrationMechanism::Native,
            #[cfg(target_os = "windows")]
            scheduled_task_options: ScheduledTaskOptions::default(),
        }
    }
}

/// Which registration mechanism a registration uses. The default is each
/// platform's existing primary path; the other mechanisms are opt-in and
/// available only on their target platform.
///
/// The platform mismatch is validated when [`AutostartBuilder::build`] runs,
/// not silently downgraded at registration time.
#[non_exhaustive]
#[derive(Clone, Debug, Eq, PartialEq, Default)]
pub enum RegistrationMechanism {
    /// Linux: XDG autostart desktop entry; Windows: `HKCU\...\Run`;
    /// macOS: `SMAppService`/fallback agent.
    #[default]
    Native,
    /// Linux only: a systemd user unit (`WantedBy=default.target`).
    SystemdUserUnit,
    /// Linux only: the Flatpak background portal
    /// (`org.freedesktop.portal.Background`).
    #[cfg(all(feature = "flatpak-portal", target_os = "linux"))]
    FlatpakPortal,
    /// Windows only: a scheduled task with a logon trigger, which can delay
    /// or elevate the launch.
    ScheduledTask,
}

impl RegistrationMechanism {
    /// The mechanism name used in error messages and reports.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Native => "native",
            Self::SystemdUserUnit => "systemd-user-unit",
            #[cfg(all(feature = "flatpak-portal", target_os = "linux"))]
            Self::FlatpakPortal => "flatpak-portal",
            Self::ScheduledTask => "scheduled-task",
        }
    }

    /// Whether the current target platform supports the mechanism. The
    /// Flatpak portal variant only exists when the `flatpak-portal` feature
    /// is enabled, so naming it already implies the feature is on.
    fn supported_on_current_platform(&self) -> bool {
        match self {
            Self::Native => true,
            Self::SystemdUserUnit => cfg!(target_os = "linux"),
            #[cfg(all(feature = "flatpak-portal", target_os = "linux"))]
            Self::FlatpakPortal => true,
            Self::ScheduledTask => cfg!(target_os = "windows"),
        }
    }
}

/// Windows `ScheduledTask` mechanism options: a logon delay and whether the
/// task asks to run elevated. Fields are private; build through the builder
/// and read through the accessor methods.
#[derive(Clone, Debug, Eq, PartialEq, Default)]
pub struct ScheduledTaskOptions {
    delay: Option<Duration>,
    elevated: bool,
}

impl ScheduledTaskOptions {
    /// Delays the launch by `delay` after the logon trigger fires. The delay
    /// is stored as an ISO 8601 duration on the task trigger.
    pub fn with_delay(mut self, delay: Duration) -> Self {
        self.delay = Some(delay);
        self
    }

    /// Sets whether the task requests the highest run level. Registering an
    /// elevated task from a non-admin process still succeeds; the launch then
    /// needs the user's approval at logon.
    pub fn with_elevated(mut self, elevated: bool) -> Self {
        self.elevated = elevated;
        self
    }

    /// The configured logon delay, if any.
    pub fn delay(&self) -> Option<Duration> {
        self.delay
    }

    /// Whether the task requests the highest run level.
    pub fn is_elevated(&self) -> bool {
        self.elevated
    }
}

/// The state of the current platform's auto-start registration.
///
/// The state reports whether a registration exists, not whether the stored
/// executable and arguments still match the current configuration. A changed
/// configuration reports the previous state until `enable` refreshes it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AutostartStatus {
    /// No auto-start registration exists.
    Disabled,
    /// A registration exists. Desktop settings, approval states, or system
    /// policies outside this crate can still prevent the actual launch.
    Enabled,
    /// macOS: registered, but the user has not approved the login item in
    /// System Settings yet.
    RequiresApproval,
    /// The platform reported a state this crate cannot map. Carries a message
    /// explaining what the platform said.
    Error(String),
}

impl AutostartStatus {
    /// Whether the application currently launches at login.
    ///
    /// [`Self::RequiresApproval`] is not enabled: the system will not launch
    /// the application until the user approves the login item.
    pub fn is_enabled(&self) -> bool {
        matches!(self, Self::Enabled)
    }
}

/// A cloneable handle to the platform's auto-start registration.
///
/// The handle carries no thread affinity: every operation only touches the
/// platform registry or the filesystem, so it is `Send + Sync` and usable
/// from any thread. Framework adapters add their own thread check on top
/// when the host framework requires it. macOS expects login-item calls on
/// the main thread, so bare callers arrange that themselves.
#[derive(Clone)]
pub struct Autostart {
    config: AutostartConfig,
    /// The identifier the platform stores the registration under, computed
    /// once at build time from `config.app_name`.
    registration_id: String,
    backend: PlatformAutostart,
}

/// Configures and creates an [`Autostart`].
#[must_use]
#[derive(Default)]
pub struct AutostartBuilder {
    app_name: Option<String>,
    exe_path: Option<PathBuf>,
    args: Vec<String>,
    mechanism: RegistrationMechanism,
    scheduled_task_options: Option<ScheduledTaskOptions>,
}

impl AutostartBuilder {
    /// Sets the name the platform shows for the registration, such as the
    /// registry value name on Windows, the `.desktop` file name on Linux, or
    /// the `LaunchAgent` label on macOS. Each platform keeps its own naming
    /// habit, so the stored identifier can differ across systems.
    /// Required before [`Self::build`].
    pub fn with_app_name(mut self, app_name: impl Into<String>) -> Self {
        self.app_name = Some(app_name.into());
        self
    }

    /// Sets the executable the platform launches at login. Must be absolute.
    /// Defaults to `std::env::current_exe()`. Modern macOS registers the main
    /// application bundle and does not consume a custom path.
    pub fn with_exe_path(mut self, exe_path: impl Into<PathBuf>) -> Self {
        self.exe_path = Some(exe_path.into());
        self
    }

    /// Replaces the arguments the platform passes to the executable at login.
    /// Linux, Windows, and the macOS fallback agent store them; modern macOS
    /// login items do not consume extra arguments.
    pub fn with_args(mut self, args: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.args = args.into_iter().map(Into::into).collect();
        self
    }

    /// Selects the registration mechanism. Defaults to
    /// [`RegistrationMechanism::Native`], each platform's existing primary
    /// path. Mechanisms unavailable on the current platform are rejected by
    /// [`Self::build`].
    pub fn with_mechanism(mut self, mechanism: RegistrationMechanism) -> Self {
        self.mechanism = mechanism;
        self
    }

    /// Sets the Windows `ScheduledTask` mechanism options. They are consumed
    /// only when the mechanism is [`RegistrationMechanism::ScheduledTask`];
    /// carrying them under another mechanism is rejected by [`Self::build`].
    pub fn with_scheduled_task_options(mut self, options: ScheduledTaskOptions) -> Self {
        self.scheduled_task_options = Some(options);
        self
    }

    /// The configured registration mechanism.
    pub fn mechanism(&self) -> &RegistrationMechanism {
        &self.mechanism
    }

    /// The configured `ScheduledTask` mechanism options, if any.
    pub fn scheduled_task_options(&self) -> Option<&ScheduledTaskOptions> {
        self.scheduled_task_options.as_ref()
    }

    /// The configured application name.
    pub fn app_name(&self) -> Option<&str> {
        self.app_name.as_deref()
    }

    /// The configured executable path.
    pub fn exe_path(&self) -> Option<&Path> {
        self.exe_path.as_deref()
    }

    /// The configured launch arguments.
    pub fn args(&self) -> &[String] {
        &self.args
    }

    /// Validates the settings and creates the [`Autostart`] handle.
    pub fn build(self) -> Result<Autostart> {
        let Some(app_name) = self.app_name.filter(|name| !name.trim().is_empty()) else {
            return Err(Error::InvalidConfig(
                "app_name must not be empty".to_owned(),
            ));
        };
        let exe_path = match self.exe_path {
            Some(exe_path) => exe_path,
            None => std::env::current_exe().map_err(Error::native)?,
        };
        if !exe_path.is_absolute() {
            return Err(Error::InvalidConfig(format!(
                "exe_path must be absolute: {}",
                exe_path.display()
            )));
        }
        if !self.mechanism.supported_on_current_platform() {
            return Err(Error::InvalidConfig(format!(
                "registration mechanism {} is not supported on this platform",
                self.mechanism.as_str()
            )));
        }
        if self.mechanism != RegistrationMechanism::ScheduledTask
            && self.scheduled_task_options.is_some()
        {
            return Err(Error::InvalidConfig(
                "scheduled_task_options require the scheduled-task mechanism".to_owned(),
            ));
        }
        Ok(Autostart {
            registration_id: backend::registration_id(&app_name),
            config: AutostartConfig {
                app_name,
                exe_path,
                args: self.args,
                mechanism: self.mechanism,
                #[cfg(target_os = "windows")]
                scheduled_task_options: self
                    .scheduled_task_options
                    .unwrap_or_default(),
            },
            backend: PlatformAutostart::new()?,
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
    pub fn enable(&self) -> Result<()> {
        self.backend.enable(&self.config)
    }

    /// Removes the registration so the application no longer launches at
    /// login. Idempotent: removing an absent registration succeeds.
    pub fn disable(&self) -> Result<()> {
        self.backend.disable(&self.config)
    }

    /// Returns whether a registration exists.
    ///
    /// The result does not compare the stored executable and arguments
    /// against the current configuration, and it does not track switches the
    /// desktop or the system owns outside this registration.
    pub fn status(&self) -> Result<AutostartStatus> {
        self.backend.status(&self.config)
    }

    /// Whether the application currently launches at login.
    ///
    /// See [`AutostartStatus::is_enabled`] for how the platform states map.
    pub fn is_enabled(&self) -> Result<bool> {
        Ok(self.status()?.is_enabled())
    }

    /// The identifier the platform stores this registration under: the
    /// `.desktop` file name (without extension) on Linux, the `LaunchAgent`
    /// label on macOS (`SMAppService` registers the main app bundle and does
    /// not use it), and the `Run` registry value name on Windows. Linux and
    /// macOS sanitize the name while Windows keeps it verbatim, so the same
    /// application name can yield different identifiers per platform.
    pub fn registration_id(&self) -> &str {
        &self.registration_id
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static_assertions::assert_impl_all!(Autostart: Send, Sync);

    #[test]
    fn test_autostart_builder() {
        // Each platform needs its own absolute-path shape; a Unix path is
        // drive-relative on Windows and correctly rejected there.
        #[cfg(windows)]
        const ABS_EXE: &str = r"C:\opt\mail\mail";
        #[cfg(not(windows))]
        const ABS_EXE: &str = "/opt/mail/mail";

        let builder = Autostart::builder();
        assert!(builder.app_name().is_none());
        assert!(builder.exe_path().is_none());
        assert!(builder.args().is_empty());

        let builder = Autostart::builder()
            .with_app_name("Mail")
            .with_exe_path(ABS_EXE)
            .with_args(["--minimized", "--hidden"]);
        assert_eq!(builder.app_name(), Some("Mail"));
        assert_eq!(builder.exe_path(), Some(Path::new(ABS_EXE)));
        assert_eq!(builder.args(), ["--minimized", "--hidden"]);

        let autostart = builder.build().unwrap();
        assert_eq!(autostart.config.app_name, "Mail");
        assert_eq!(autostart.config.exe_path, Path::new(ABS_EXE));
        assert_eq!(autostart.config.args, ["--minimized", "--hidden"]);
    }

    #[test]
    fn test_autostart_builder_defaults_to_current_exe() {
        let autostart = Autostart::builder().with_app_name("Mail").build().unwrap();
        assert_eq!(
            autostart.config.exe_path,
            std::env::current_exe().unwrap()
        );
        assert!(autostart.config.args.is_empty());
    }

    #[test]
    fn test_autostart_registration_id() {
        // The identifier follows each platform's naming habit: separators
        // become `-` on Linux and macOS, while Windows keeps the value
        // name verbatim.
        let autostart = Autostart::builder().with_app_name("Mail Client").build().unwrap();
        #[cfg(windows)]
        assert_eq!(autostart.registration_id(), "Mail Client");
        #[cfg(not(windows))]
        assert_eq!(autostart.registration_id(), "Mail-Client");

        // Names that need no sanitizing pass through unchanged.
        let autostart = Autostart::builder()
            .with_app_name("com.example.Mail")
            .build()
            .unwrap();
        assert_eq!(autostart.registration_id(), "com.example.Mail");

        // An empty identifier falls back to a non-empty default instead of
        // producing an unusable registration name.
        let autostart = Autostart::builder().with_app_name("***").build().unwrap();
        assert!(!autostart.registration_id().is_empty());
    }

    #[test]
    fn test_autostart_builder_validation() {
        let missing_name = Autostart::builder().with_exe_path("/opt/mail/mail").build();
        assert!(matches!(missing_name, Err(Error::InvalidConfig(_))));

        let blank_name = Autostart::builder().with_app_name("   ").build();
        assert!(matches!(blank_name, Err(Error::InvalidConfig(_))));

        let relative_exe = Autostart::builder()
            .with_app_name("Mail")
            .with_exe_path("mail")
            .build();
        assert!(matches!(relative_exe, Err(Error::InvalidConfig(_))));
    }

    #[test]
    fn test_autostart_builder_mechanism() {
        let builder = Autostart::builder();
        assert_eq!(builder.mechanism(), &RegistrationMechanism::default());
        assert!(builder.scheduled_task_options().is_none());

        let builder = Autostart::builder()
            .with_mechanism(RegistrationMechanism::ScheduledTask)
            .with_scheduled_task_options(
                ScheduledTaskOptions::default().with_delay(Duration::from_secs(30)).with_elevated(true),
            );
        assert_eq!(builder.mechanism(), &RegistrationMechanism::ScheduledTask);
        let options = builder.scheduled_task_options().unwrap();
        assert_eq!(options.delay(), Some(Duration::from_secs(30)));
        assert!(options.is_elevated());
    }

    #[test]
    fn test_autostart_builder_mechanism_platform_mismatch() {
        let autostart = Autostart::builder()
            .with_app_name("Mail")
            .with_mechanism(RegistrationMechanism::SystemdUserUnit)
            .build();
        #[cfg(target_os = "linux")]
        assert!(autostart.is_ok());
        #[cfg(not(target_os = "linux"))]
        assert!(matches!(autostart, Err(Error::InvalidConfig(_))));
    }

    #[test]
    fn test_autostart_builder_options_require_mechanism() {
        let autostart = Autostart::builder()
            .with_app_name("Mail")
            .with_scheduled_task_options(ScheduledTaskOptions::default())
            .build();
        #[cfg(target_os = "windows")]
        assert!(matches!(autostart, Err(Error::InvalidConfig(_))));
        #[cfg(not(target_os = "windows"))]
        // On non-Windows the mechanism check rejects first; both are
        // InvalidConfig, so the assertion shape is identical.
        assert!(matches!(autostart, Err(Error::InvalidConfig(_))));
    }

    #[test]
    fn test_autostart_status_is_enabled() {
        assert!(AutostartStatus::Enabled.is_enabled());
        assert!(!AutostartStatus::Disabled.is_enabled());
        assert!(!AutostartStatus::RequiresApproval.is_enabled());
        assert!(!AutostartStatus::Error("unknown".into()).is_enabled());
    }
}
