//! The error type every `TermCore` call that can fail returns. It is a flat
//! UniFFI error (Kotlin sees `TermException.Storage(message)` and so on), the
//! same shape as `jait-ffi`'s `CoreError`. Add a variant per new failure kind.

#[derive(Debug, thiserror::Error, uniffi::Error)]
#[uniffi(flat_error)]
pub enum TermError {
    /// The data dir or its Host list could not be read or written.
    #[error("storage: {0}")]
    Storage(String),
    /// A thread or other runtime piece could not be started.
    #[error("setup: {0}")]
    Setup(String),
    /// The Kotlin secret store failed or threw.
    #[error("secret store: {0}")]
    SecretStore(String),
    /// Another pairing is still running; cancel it or wait.
    #[error("a pairing is already in progress")]
    PairingBusy,
    /// The scanned code is a "Sign in a phone" code, not a "Pair a phone" one.
    #[error("that is a sign-in code, not a Pair a phone code")]
    WrongKindSignInCode,
    /// The scanned text is not a JAIT code at all.
    #[error("not a JAIT code")]
    NotJaitCode,
    /// The Host has no live connection to this phone right now.
    #[error("not connected to that Host")]
    NotConnected,
    /// A Terminal name cannot be empty.
    #[error("a name cannot be empty")]
    EmptyName,
    /// The Host did not answer in time.
    #[error("the Host did not answer in time")]
    HostTimeout,
    /// The Host answered a call with an error, or refused it (its message).
    #[error("the Host refused: {0}")]
    HostRefused(String),
    /// The Host has no Tab with that id (or no Tab list at all).
    #[error("the Host has no such Tab")]
    NoSuchTab,
    /// The Host refused or failed to create the Terminal.
    #[error("could not create the Terminal: {0}")]
    CreateFailed(String),
    /// No new Tab: the desktop app isn't open, didn't answer, or couldn't
    /// open one. The message is fit to show as is.
    #[error("{0}")]
    OpenTabFailed(String),
    /// The key is not one the Host can type (empty character, F13 and up).
    #[error("that key cannot be sent")]
    InvalidKey,
}
