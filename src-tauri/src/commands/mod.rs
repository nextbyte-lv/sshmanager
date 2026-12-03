pub mod connections;
mod error;
pub mod monitor;
mod remote;
pub mod session;
pub mod sftp;
pub mod updates;

use uuid::Uuid;

use crate::secrets::SecretKind;
use crate::storage::AuthType;

pub(crate) fn secret_kind_for(auth_type: AuthType) -> SecretKind {
    match auth_type {
        AuthType::Password => SecretKind::Password,
        AuthType::Key => SecretKind::Passphrase,
    }
}

pub(crate) use error::{CommandError, CommandResult};

pub(crate) fn parse_id(id: &str) -> Result<Uuid, String> {
    Uuid::parse_str(id).map_err(|_| "invalid connection id".to_string())
}
