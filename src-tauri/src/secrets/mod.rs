mod keyring_store;

pub use keyring_store::{delete_secret, get_secret, has_secret, set_secret, SecretKind};

use crate::storage::{AuthType, ConnectionProfile};

impl From<AuthType> for SecretKind {
    fn from(auth_type: AuthType) -> Self {
        match auth_type {
            AuthType::Password => SecretKind::Password,
            AuthType::Key => SecretKind::Passphrase,
        }
    }
}

pub fn profile_secret(profile: &ConnectionProfile) -> Result<Option<String>, String> {
    get_secret(&profile.id.to_string(), &profile.username, profile.auth_type.into())
}

pub fn set_profile_secret(profile: &ConnectionProfile, secret: &str) -> Result<(), String> {
    set_secret(&profile.id.to_string(), &profile.username, profile.auth_type.into(), secret)
}
