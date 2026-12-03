mod keyring_store;

pub use keyring_store::{delete_secret, get_secret, has_secret, set_secret, SecretKind};

use crate::storage::{AuthType, ConnectionProfile};

/// Which stored secret a connection authenticates with: a password, or the key's passphrase.
impl From<AuthType> for SecretKind {
    fn from(auth_type: AuthType) -> Self {
        match auth_type {
            AuthType::Password => SecretKind::Password,
            AuthType::Key => SecretKind::Passphrase,
        }
    }
}

/// The secret saved for `profile`'s own id, username and auth type.
pub fn profile_secret(profile: &ConnectionProfile) -> Result<Option<String>, String> {
    get_secret(&profile.id.to_string(), &profile.username, profile.auth_type.into())
}

pub fn set_profile_secret(profile: &ConnectionProfile, secret: &str) -> Result<(), String> {
    set_secret(&profile.id.to_string(), &profile.username, profile.auth_type.into(), secret)
}
