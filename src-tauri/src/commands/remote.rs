// Helpers shared by every command that runs something on the host under sudo with
// the connection's saved password. Quoting and reading a refusal out of stderr live
// in `ssh::exec` and are re-exported here for the command layer.

use uuid::Uuid;

use crate::secrets::{self, SecretKind};
use crate::ssh;

pub(crate) use crate::ssh::exec::{last_error_line, shell_quote};
use crate::state::AppState;
use crate::storage::AuthType;

// The connection's login name and saved SSH password, to be reused for sudo.
// Key-based connections only have a key passphrase stored, which is not a login
// password and must never be handed to sudo — those get password-less sudo or nothing.
pub(crate) fn sudo_credentials(state: &AppState, connection_id: &str) -> Option<(String, String)> {
    let uuid = Uuid::parse_str(connection_id).ok()?;
    let profile = state.connections.lock().unwrap().get(&uuid)?;
    if !matches!(profile.auth_type, AuthType::Password) {
        return None;
    }
    let password = secrets::get_secret(connection_id, &profile.username, SecretKind::Password).ok().flatten()?;
    Some((profile.username, password))
}

pub(crate) fn sudo_password(state: &AppState, connection_id: &str) -> Option<String> {
    sudo_credentials(state, connection_id).map(|(_, password)| password)
}

// Runs one already-quoted command line under sudo and hands back what it printed,
// leaving the caller to judge the exit status — some commands (`ss` on a host where
// it cannot name every process) exit nonzero and still produce the output wanted.
// `args` must have every interpolated path passed through `shell_quote`.
pub(crate) async fn run_with_sudo_output(
    state: &AppState,
    session_id: &str,
    args: &str,
) -> Result<ssh::exec::ExecOutput, String> {
    let (ssh, connection_id) = state.session_ssh(session_id)?;
    let password = sudo_password(state, &connection_id);

    // `-S` takes the password from stdin, `-p ''` drops the prompt text; with no
    // password to offer, `-n` fails fast instead of hanging on a hidden prompt.
    //
    // Deliberately free of shell operators: `exec` runs this through the account's
    // *login* shell, and `; rc=$?; exit $rc` is a syntax error under fish or csh.
    // Quoted words alone behave identically everywhere.
    let command = format!("sudo {} {}", if password.is_some() { "-S -p ''" } else { "-n" }, args);

    // sudo -S reads a *line*: without the terminator it sits waiting and then
    // reports that no password was provided.
    let stdin = password.map(|password| format!("{password}\n"));
    ssh::exec::run(&ssh, &command, stdin.as_deref()).await.map_err(|e| e.to_string())
}

/// The same, for the callers that only care whether it worked.
pub(crate) async fn run_with_sudo(state: &AppState, session_id: &str, args: &str) -> Result<(), String> {
    let output = run_with_sudo_output(state, session_id, args).await?;
    if output.status != 0 {
        return Err(last_error_line(&output.stderr).unwrap_or("sudo refused the operation").to_string());
    }
    Ok(())
}
