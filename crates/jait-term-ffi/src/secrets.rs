//! The secret-store callback: device secrets stay Keystore-encrypted on the
//! phone, so Kotlin owns the storage and Rust asks for them by Host id.

#[derive(Debug, thiserror::Error, uniffi::Error)]
#[uniffi(flat_error)]
pub enum SecretStoreError {
    /// The store could not read or write (a Keystore key that no longer opens).
    #[error("{0}")]
    Failed(String),
    /// Kotlin threw something the binding could not map.
    #[error("unexpected: {0}")]
    Unexpected(String),
}

impl From<uniffi::UnexpectedUniFFICallbackError> for SecretStoreError {
    fn from(e: uniffi::UnexpectedUniFFICallbackError) -> Self {
        SecretStoreError::Unexpected(e.reason)
    }
}

/// Implemented in Kotlin. `host_id` is the Host's id (a UUID string).
///
/// THREADING: called from whatever native thread the core is working on, never
/// the main thread; keep it quick and do not call back into the core.
#[uniffi::export(with_foreign)]
pub trait SecretStore: Send + Sync {
    /// The device secret stored for this Host, `None` if there is none.
    fn get(&self, host_id: String) -> Result<Option<Vec<u8>>, SecretStoreError>;
    fn put(&self, host_id: String, secret: Vec<u8>) -> Result<(), SecretStoreError>;
    /// Removing a secret that is not there is fine.
    fn delete(&self, host_id: String) -> Result<(), SecretStoreError>;
}
