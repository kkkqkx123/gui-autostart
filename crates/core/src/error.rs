/// The result type returned by autostart-core operations.
pub type Result<T> = std::result::Result<T, Error>;

/// An error produced while registering or querying an auto-start entry.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The current target does not have an auto-start backend.
    #[error("auto-start is unsupported on this platform")]
    UnsupportedPlatform,

    /// The builder settings cannot describe a valid registration.
    #[error("invalid auto-start configuration: {0}")]
    InvalidConfig(String),

    /// A native platform operation failed.
    #[error("native auto-start error: {0}")]
    Native(#[source] Box<dyn std::error::Error + Send + Sync>),

    /// A native platform operation failed without exposing a typed source.
    #[error("native auto-start error: {0}")]
    NativeMessage(String),
}

impl Error {
    pub(crate) fn native(error: impl std::error::Error + Send + Sync + 'static) -> Self {
        Self::Native(Box::new(error))
    }

    pub(crate) fn native_message(message: impl Into<String>) -> Self {
        Self::NativeMessage(message.into())
    }
}
