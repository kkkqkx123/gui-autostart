use windows::{
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, WIN32_ERROR},
        System::Registry::{
            HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE,
            REG_SAM_FLAGS, REG_SZ, RegCloseKey, RegCreateKeyExW,
            RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
        },
    },
    core::PCWSTR,
};

use crate::{
    Error, Result,
    autostart::{AutostartConfig, AutostartStatus, RegistrationMechanism},
};

/// The current user's `Run` key. Its values are command lines that Windows
/// launches at every login.
const RUN_SUBKEY: &str = "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Run";

/// Registers auto-start entries in the `HKCU\...\Run` registry key.
///
/// Status reflects that key only. Approval states, policies, and security
/// software outside the key can still prevent the actual launch.
#[derive(Clone)]
pub(crate) struct WindowsAutostart;

impl WindowsAutostart {
    pub(crate) fn new() -> Self {
        Self
    }

    pub(crate) fn enable(&self, config: &AutostartConfig) -> Result<()> {
        match config.mechanism {
            RegistrationMechanism::Native => {
                with_run_key_create(|key| set_value(key, &config.app_name, &command_line(config)))
            }
            RegistrationMechanism::ScheduledTask => scheduled_task::enable(config),
            RegistrationMechanism::SystemdUserUnit => Err(Error::InvalidConfig(
                "the systemd-user-unit mechanism is not supported on Windows".to_owned(),
            )),
        }
    }

    pub(crate) fn disable(&self, config: &AutostartConfig) -> Result<()> {
        match config.mechanism {
            RegistrationMechanism::Native => with_run_key(
                KEY_SET_VALUE | KEY_QUERY_VALUE,
                || Ok(()),
                |key| delete_value(key, &config.app_name),
            ),
            RegistrationMechanism::ScheduledTask => scheduled_task::disable(config),
            RegistrationMechanism::SystemdUserUnit => Err(Error::InvalidConfig(
                "the systemd-user-unit mechanism is not supported on Windows".to_owned(),
            )),
        }
    }

    pub(crate) fn status(&self, config: &AutostartConfig) -> Result<AutostartStatus> {
        match config.mechanism {
            RegistrationMechanism::Native => with_run_key(
                KEY_QUERY_VALUE,
                || Ok(AutostartStatus::Disabled),
                |key| value_status(key, &config.app_name),
            ),
            RegistrationMechanism::ScheduledTask => scheduled_task::status(config),
            RegistrationMechanism::SystemdUserUnit => Err(Error::InvalidConfig(
                "the systemd-user-unit mechanism is not supported on Windows".to_owned(),
            )),
        }
    }
}

/// Opens the `Run` key with `access`, hands it to `body`, and closes it again.
///
/// A missing key reports through `absent` so queries stay idempotent.
fn with_run_key<T>(
    access: REG_SAM_FLAGS,
    absent: impl FnOnce() -> Result<T>,
    body: impl FnOnce(HKEY) -> Result<T>,
) -> Result<T> {
    let subkey = wide(RUN_SUBKEY);
    let mut key = HKEY::default();
    // SAFETY: `subkey` is a NUL-terminated string and `key` receives the opened
    // handle, which is closed below.
    let opened = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            None,
            access,
            &mut key,
        )
    };
    if opened != ERROR_SUCCESS {
        if opened == ERROR_FILE_NOT_FOUND {
            return absent();
        }
        return Err(registry_error("RegOpenKeyExW", opened));
    }

    let result = body(key);
    // The return value is not actionable: closing a key that was opened
    // above cannot fail, and the handle is gone either way.
    let _ = unsafe { RegCloseKey(key) };
    result
}

/// Opens the `Run` key, creating it when absent, hands it to `body`, and closes
/// it again. Creation keeps `enable` idempotent on sandboxes without the key.
fn with_run_key_create(body: impl FnOnce(HKEY) -> Result<()>) -> Result<()> {
    let subkey = wide(RUN_SUBKEY);
    let mut key = HKEY::default();
    // SAFETY: `subkey` is a NUL-terminated string and `key` receives the opened
    // or created handle, which is closed below.
    let opened = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            None,
            KEY_SET_VALUE | KEY_QUERY_VALUE,
            &mut key,
        )
    };
    if opened == ERROR_FILE_NOT_FOUND {
        let created = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(subkey.as_ptr()),
                None,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE | KEY_QUERY_VALUE,
                None,
                &mut key,
                None,
            )
        };
        if created != ERROR_SUCCESS {
            return Err(registry_error("RegCreateKeyExW", created));
        }
    } else if opened != ERROR_SUCCESS {
        return Err(registry_error("RegOpenKeyExW", opened));
    }
    let result = body(key);
    // SAFETY: `key` was opened or created above and is not used afterwards.
    let _ = unsafe { RegCloseKey(key) };
    result
}

/// Writes `value` under `name`, replacing the previous registration.
fn set_value(key: HKEY, name: &str, value: &str) -> Result<()> {
    let name = wide(name);
    let data = wide_bytes(value);
    // SAFETY: `name` is a NUL-terminated string and `data` holds the `REG_SZ`
    // payload for the duration of the call.
    let status = unsafe { RegSetValueExW(key, PCWSTR(name.as_ptr()), None, REG_SZ, Some(&data)) };
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(registry_error("RegSetValueExW", status))
    }
}

/// Removes the value named `name`. An absent value is not an error, so
/// `disable` stays idempotent.
fn delete_value(key: HKEY, name: &str) -> Result<()> {
    let name = wide(name);
    // SAFETY: `name` is a NUL-terminated string.
    let status = unsafe { RegDeleteValueW(key, PCWSTR(name.as_ptr())) };
    if status == ERROR_SUCCESS || status == ERROR_FILE_NOT_FOUND {
        Ok(())
    } else {
        Err(registry_error("RegDeleteValueW", status))
    }
}

/// Reports whether the value named `name` is registered.
fn value_status(key: HKEY, name: &str) -> Result<AutostartStatus> {
    let name = wide(name);
    let mut size = 0_u32;
    // SAFETY: `name` is a NUL-terminated string and `size` receives the size of
    // the registered value. A missing value is reported as ERROR_FILE_NOT_FOUND.
    let status = unsafe {
        RegQueryValueExW(
            key,
            PCWSTR(name.as_ptr()),
            None,
            None,
            None,
            Some(&mut size),
        )
    };
    if status == ERROR_SUCCESS {
        Ok(AutostartStatus::Enabled)
    } else if status == ERROR_FILE_NOT_FOUND {
        Ok(AutostartStatus::Disabled)
    } else {
        Err(registry_error("RegQueryValueExW", status))
    }
}

/// The identifier this registration is stored under: the `Run` value name,
/// which is the application name verbatim.
pub(crate) fn registration_id(app_name: &str) -> String {
    app_name.to_owned()
}

/// Builds the command line stored in the `Run` value.
fn command_line(config: &AutostartConfig) -> String {
    // The executable is always quoted: `Run` values are parsed with the
    // `CreateProcess` heuristics, which split unquoted paths at spaces.
    let mut command = quoted_arg(&config.exe_path.to_string_lossy());
    for arg in &config.args {
        command.push(' ');
        command.push_str(&quote_command_arg(arg));
    }
    command
}

/// Quotes one command-line argument so `CommandLineToArgvW` parses it back as
/// a single argument. Arguments the grammar already keeps together stay
/// unquoted.
fn quote_command_arg(arg: &str) -> String {
    if arg.is_empty() || arg.contains([' ', '\t', '"']) {
        quoted_arg(arg)
    } else {
        arg.to_owned()
    }
}

/// Quotes one command-line argument unconditionally.
fn quoted_arg(arg: &str) -> String {
    let mut quoted = String::with_capacity(arg.len() + 2);
    quoted.push('"');
    let mut backslashes = 0;
    for c in arg.chars() {
        match c {
            '\\' => backslashes += 1,
            // Backslashes before a quote are doubled and the quote is escaped,
            // so the parser reads them back literally.
            '"' => {
                quoted.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
                backslashes = 0;
                quoted.push('"');
            }
            _ => {
                quoted.extend(std::iter::repeat_n('\\', backslashes));
                backslashes = 0;
                quoted.push(c);
            }
        }
    }
    // Backslashes before the closing quote are doubled the same way.
    quoted.extend(std::iter::repeat_n('\\', backslashes * 2));
    quoted.push('"');
    quoted
}

/// Encodes `value` as the NUL-terminated UTF-16 string the registry stores for
/// `REG_SZ` values.
fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Encodes `value` like [`wide`], as the little-endian bytes the registry API
/// expects as value data.
fn wide_bytes(value: &str) -> Vec<u8> {
    let mut bytes = Vec::new();
    for unit in wide(value) {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    bytes
}

/// Wraps a failed registry call with its code and the system's message.
fn registry_error(api: &str, status: WIN32_ERROR) -> Error {
    Error::native_message(format!(
        "{api} failed (0x{:08X}): {}",
        status.0,
        std::io::Error::from_raw_os_error(status.0 as i32)
    ))
}

/// The `ScheduledTask` registration mechanism, implemented through the Task
/// Scheduler COM API. The task runs under a logon trigger; a delay and an
/// elevated run level come from [`crate::ScheduledTaskOptions`]. Status and
/// removal reflect the task only, never the stored command line, so the
/// "no binary parsing" boundary of the native mechanism carries over.
mod scheduled_task {
    use windows::core::{BSTR, Interface};
    use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, RPC_E_CHANGED_MODE, S_FALSE, S_OK};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_MULTITHREADED,
    };
    use windows::Win32::System::TaskScheduler::{
        IExecAction, ILogonTrigger, ITaskDefinition, ITaskFolder, ITaskService,
        TaskScheduler, TASK_ACTION_EXEC, TASK_CREATE_OR_UPDATE, TASK_LOGON_INTERACTIVE_TOKEN,
        TASK_RUNLEVEL_HIGHEST, TASK_TRIGGER_LOGON,
    };
    use windows::Win32::System::Variant::VARIANT;

    use super::*;

    /// The Task Scheduler root folder, where the registration lives.
    const TASK_FOLDER: &str = "\\";

    /// Wraps a Task Scheduler failure with the mechanism name for attribution.
    fn task_error(error: impl std::error::Error + Send + Sync + 'static) -> Error {
        Error::native_message(format!("scheduled-task: {error}"))
    }

    pub(super) fn enable(config: &AutostartConfig) -> Result<()> {
        with_task_service(|service| {
            unsafe { register_task(service, config) }
        })
    }

    pub(super) fn disable(config: &AutostartConfig) -> Result<()> {
        with_task_service(|service| {
            let folder = unsafe { service.GetFolder(&BSTR::from(TASK_FOLDER)) }
                .map_err(task_error)?;
            let deleted = unsafe { folder.DeleteTask(&BSTR::from(task_name(config)), 0) };
            match deleted {
                Ok(()) => Ok(()),
                // An absent task is success, so `disable` stays idempotent.
                Err(error) if is_not_found(&error) => Ok(()),
                Err(error) => Err(task_error(error)),
            }
        })
    }

    pub(super) fn status(config: &AutostartConfig) -> Result<AutostartStatus> {
        with_task_service(|service| {
            let folder = unsafe { service.GetFolder(&BSTR::from(TASK_FOLDER)) }
                .map_err(task_error)?;
            let task = unsafe { folder.GetTask(&BSTR::from(task_name(config))) };
            match task {
                Ok(task) => {
                    if unsafe { task.Enabled() }.map_err(task_error)?.as_bool() {
                        Ok(AutostartStatus::Enabled)
                    } else {
                        Ok(AutostartStatus::Disabled)
                    }
                }
                Err(error) if is_not_found(&error) => Ok(AutostartStatus::Disabled),
                Err(error) => Err(task_error(error)),
            }
        })
    }

    /// The task name, kept verbatim like the `Run` value name.
    fn task_name(config: &AutostartConfig) -> String {
        config.app_name.clone()
    }

    /// Initializes COM, connects to the local Task Scheduler service, and
    /// hands it to `body`. COM is balanced on this thread; the service
    /// handle is released when `body` returns.
    fn with_task_service<T>(
        body: impl FnOnce(&ITaskService) -> Result<T>,
    ) -> Result<T> {
        // SAFETY: COM calls are thread-safe; the thread balances every
        // successful CoInitializeEx with exactly one CoUninitialize.
        unsafe {
            let initialized = CoInitializeEx(None, COINIT_MULTITHREADED);
            if initialized != S_OK && initialized != S_FALSE && initialized != RPC_E_CHANGED_MODE
            {
                return Err(Error::native_message(format!(
                    "scheduled-task: CoInitializeEx failed: 0x{:08X}",
                    initialized.0
                )));
            }
            let result = connect_task_service().and_then(|service| body(&service));
            if initialized != RPC_E_CHANGED_MODE {
                CoUninitialize();
            }
            result
        }
    }

    /// SAFETY: COM is initialized by the caller.
    unsafe fn connect_task_service() -> Result<ITaskService> {
        let service: ITaskService =
            // SAFETY: COM is initialized by the caller.
            unsafe { CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER) }
                .map_err(task_error)?;
        // The optional server/user/domain/password parameters are all
        // empty: the service connects to the local machine under the
        // current user token.
        // SAFETY: `service` is a valid in-proc COM object.
        unsafe {
            service
                .Connect(
                    &VARIANT::default(),
                    &VARIANT::default(),
                    &VARIANT::default(),
                    &VARIANT::default(),
                )
                .map_err(task_error)?;
        }
        Ok(service)
    }

    /// SAFETY: COM is initialized by the caller; `service` is connected.
    unsafe fn register_task(service: &ITaskService, config: &AutostartConfig) -> Result<()> {
        let definition: ITaskDefinition =
            // SAFETY: `service` is a connected COM object.
            unsafe { service.NewTask(0) }.map_err(task_error)?;

        // Logon trigger, optionally delayed with an ISO 8601 duration.
        let trigger: ILogonTrigger = unsafe {
            definition
                .Triggers()
                .map_err(task_error)?
                .Create(TASK_TRIGGER_LOGON)
        }
        .map_err(task_error)?
        .cast()
        .map_err(task_error)?;
        if let Some(delay) = config.scheduled_task_options.delay() {
            let duration = format!("PT{}S", delay.as_secs());
            unsafe { trigger.SetDelay(&BSTR::from(duration)) }.map_err(task_error)?;
        }

        if config.scheduled_task_options.is_elevated() {
            let principal = unsafe { definition.Principal() }.map_err(task_error)?;
            unsafe { principal.SetRunLevel(TASK_RUNLEVEL_HIGHEST) }.map_err(task_error)?;
        }

        // The executable path and arguments go into the exec action verbatim
        // after the same quoting the `Run` value uses.
        let action: IExecAction = unsafe {
            definition
                .Actions()
                .map_err(task_error)?
                .Create(TASK_ACTION_EXEC)
        }
        .map_err(task_error)?
        .cast()
        .map_err(task_error)?;
        unsafe { action.SetPath(&BSTR::from(config.exe_path.to_string_lossy().as_ref())) }
            .map_err(task_error)?;
        let arguments = config
            .args
            .iter()
            .map(|arg| quote_command_arg(arg))
            .collect::<Vec<_>>()
            .join(" ");
        unsafe { action.SetArguments(&BSTR::from(arguments)) }.map_err(task_error)?;

        let folder: ITaskFolder =
            unsafe { service.GetFolder(&BSTR::from(TASK_FOLDER)) }.map_err(task_error)?;
        unsafe {
            folder.RegisterTaskDefinition(
                &BSTR::from(task_name(config)),
                &definition,
                TASK_CREATE_OR_UPDATE.0,
                &VARIANT::default(),
                &VARIANT::default(),
                TASK_LOGON_INTERACTIVE_TOKEN,
                &VARIANT::default(),
            )
        }
        .map_err(task_error)?;
        Ok(())
    }

    /// Whether the Task Scheduler reported the task as absent.
    fn is_not_found(error: &windows::core::Error) -> bool {
        error.code() == windows::core::HRESULT(ERROR_FILE_NOT_FOUND.0 as i32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(app_name: &str, exe_path: &str, args: &[&str]) -> AutostartConfig {
        AutostartConfig::native(
            app_name.to_owned(),
            exe_path.into(),
            args.iter().map(|arg| (*arg).to_owned()).collect(),
        )
    }

    #[test]
    fn test_command_line_contents() {
        let command = command_line(&config(
            "Mail",
            r"C:\Program Files\Mail\mail.exe",
            &["--minimized", "user name", ""],
        ));
        assert_eq!(
            command,
            r#""C:\Program Files\Mail\mail.exe" --minimized "user name" """#
        );
    }

    #[test]
    fn test_quote_command_arg() {
        // Arguments the grammar keeps together are not quoted, and their
        // backslashes stay literal.
        assert_eq!(quote_command_arg("--minimized"), "--minimized");
        assert_eq!(quote_command_arg(r"C:\mail\mail.exe"), r"C:\mail\mail.exe");
        assert_eq!(quote_command_arg("a\\"), "a\\");

        // Whitespace, quotes and empty arguments are quoted.
        assert_eq!(quote_command_arg(""), "\"\"");
        assert_eq!(quote_command_arg("user name"), "\"user name\"");
        assert_eq!(quote_command_arg("a\"b"), "\"a\\\"b\"");

        // Backslashes only escape when they precede a quote: an embedded quote
        // doubles its backslash run and a trailing one doubles before the
        // closing quote, while backslashes before other characters stay
        // literal.
        assert_eq!(quote_command_arg("a\\\"b"), "\"a\\\\\\\"b\"");
        assert_eq!(quote_command_arg("a\\ b"), "\"a\\ b\"");
        assert_eq!(quote_command_arg("a b\\"), "\"a b\\\\\"");
        assert_eq!(quote_command_arg("\\\""), "\"\\\\\\\"\"");
    }

    #[test]
    fn test_wide_encoding() {
        assert_eq!(wide("a\u{e9}"), vec![b'a' as u16, 0xe9, 0]);
        assert_eq!(wide_bytes("ab"), vec![b'a', 0, b'b', 0, 0, 0]);
    }
}
