use std::time::Duration;

use serde::Deserialize;
use tauri::State;

use crate::ssh::pty::{SessionCommand, SudoAutofill};
use crate::ssh::updates::{self, UpdateStatus};
use crate::state::AppState;

use super::remote::sudo_credentials;
use super::CommandResult;

// `apt list` reads every package list and can take several seconds on a slow VPS.
const STATUS_TIMEOUT: Duration = Duration::from_secs(30);

const SUDO_PROMPT_PREFIX: &str = "[sudo via SshManager] password for ";

// An enum, not a string from the frontend, so nothing free-form ever runs under the saved sudo password.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HostAction {
    Upgrade,
    Reboot,
}

impl HostAction {
    // The upgrade is one `sh -c` so a single sudo covers both steps.
    fn command(self) -> &'static str {
        match self {
            Self::Upgrade => "sh -c 'apt update && apt upgrade'",
            Self::Reboot => "reboot",
        }
    }
}

#[tauri::command]
pub async fn updates_status(state: State<'_, AppState>, session_id: String) -> CommandResult<UpdateStatus> {
    let (ssh, _) = state.session_ssh(&session_id)?;
    let status = tokio::time::timeout(STATUS_TIMEOUT, updates::collect(&ssh))
        .await
        .map_err(|_| "the host did not answer the update check in time")??;
    Ok(status)
}

// Typed into the pane's own terminal so apt's output and dpkg's prompts stay in front of the user.
// The saved password goes from Credential Manager straight into the SSH channel, never to the webview.
#[tauri::command]
pub fn updates_run(
    state: State<'_, AppState>,
    session_id: String,
    as_root: bool,
    action: HostAction,
) -> CommandResult<()> {
    let (_, connection_id) = state.session_ssh(&session_id)?;

    let command = if as_root {
        SessionCommand::Write(format!("{}\r", action.command()).into_bytes())
    } else {
        let line = format!("sudo -p '{SUDO_PROMPT_PREFIX}%u: ' {}\r", action.command()).into_bytes();
        match sudo_credentials(&state, &connection_id) {
            Some((username, password)) => SessionCommand::WriteWithSudo {
                line,
                autofill: SudoAutofill::new(format!("{SUDO_PROMPT_PREFIX}{username}: "), password),
            },
            None => SessionCommand::Write(line),
        }
    };

    Ok(state.send(&session_id, command)?)
}

#[cfg(test)]
mod tests {
    use super::HostAction;
    use crate::ssh::collector::assert_login_shell_safe;

    #[test]
    fn every_host_action_survives_fish_and_csh() {
        for action in [HostAction::Upgrade, HostAction::Reboot] {
            assert_login_shell_safe(action.command());
        }
    }
}
