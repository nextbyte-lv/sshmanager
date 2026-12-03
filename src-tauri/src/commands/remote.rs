use uuid::Uuid;

use crate::secrets::{self, SecretKind};
use crate::ssh;

pub(crate) use crate::ssh::exec::{last_error_line, shell_quote};
use crate::state::AppState;
use crate::storage::AuthType;

const READ_PASSWORD_LINE_FROM_STDIN_WITHOUT_PROMPT: &str = "-S -p ''";
const FAIL_INSTEAD_OF_PROMPTING: &str = "-n";

pub(crate) fn sudo_credentials(state: &AppState, connection_id: &str) -> Option<(String, String)> {
    let uuid = Uuid::parse_str(connection_id).ok()?;
    let profile = state.connections.lock().unwrap().get(&uuid)?;
    let saved_secret_is_login_password = matches!(profile.auth_type, AuthType::Password);
    if !saved_secret_is_login_password {
        return None;
    }
    let password = secrets::get_secret(connection_id, &profile.username, SecretKind::Password).ok().flatten()?;
    Some((profile.username, password))
}

pub(crate) fn sudo_password(state: &AppState, connection_id: &str) -> Option<String> {
    sudo_credentials(state, connection_id).map(|(_, password)| password)
}

// Every path interpolated into `args` must already be `shell_quote`d.
pub(crate) async fn run_with_sudo_output(
    state: &AppState,
    session_id: &str,
    args: &str,
) -> Result<ssh::exec::ExecOutput, String> {
    let (ssh, connection_id) = state.session_ssh(session_id)?;
    let password = sudo_password(state, &connection_id);

    let sudo_flags =
        if password.is_some() { READ_PASSWORD_LINE_FROM_STDIN_WITHOUT_PROMPT } else { FAIL_INSTEAD_OF_PROMPTING };
    // No shell operators: the login shell parses this, and `; rc=$?` is a syntax
    // error under fish and csh.
    let command = format!("sudo {} {}", sudo_flags, args);

    let password_line = password.map(|password| format!("{password}\n"));
    ssh::exec::run(&ssh, &command, password_line.as_deref()).await.map_err(|e| e.to_string())
}

pub(crate) async fn run_with_sudo(state: &AppState, session_id: &str, args: &str) -> Result<(), String> {
    let output = run_with_sudo_output(state, session_id, args).await?;
    if output.status != 0 {
        return Err(last_error_line(&output.stderr).unwrap_or("sudo refused the operation").to_string());
    }
    Ok(())
}
