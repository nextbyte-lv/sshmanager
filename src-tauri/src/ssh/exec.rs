
use russh::ChannelMsg;

use super::{client::SshHandle, SshError};

// Quotes a value for POSIX sh: inside single quotes everything is literal, and an
// embedded quote is closed, escaped and reopened.
pub fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', r"'\''"))
}

// The last non-empty stderr line. Both a refusal from `sudo` and a shell's reason
// for never running a command at all (`du: not found`) end up there, and later
// lines are the specific ones — earlier output is usually context leading up to it.
pub fn last_error_line(stderr: &str) -> Option<&str> {
    stderr.lines().map(str::trim).rfind(|line| !line.is_empty())
}

pub struct ExecOutput {
    pub status: u32,
    pub stdout: String,
    pub stderr: String,
}

// Runs a single command on its own channel over an already-authenticated
// connection — the same `&self` channel-opening trick the SFTP browser uses, so
// no second TCP connection or auth round-trip. `stdin` is written and the write
// side closed before the exit status is collected; it is the only safe place to
// hand a password to a remote command, since anything on the command line is
// visible to every other user via `ps`.
pub async fn run(
    ssh: &SshHandle,
    command: &str,
    stdin: Option<&str>,
) -> Result<ExecOutput, SshError> {
    let mut channel = ssh.channel_open_session().await.map_err(SshError::Channel)?;
    channel.exec(true, command).await.map_err(SshError::Channel)?;

    if let Some(stdin) = stdin {
        channel.data(stdin.as_bytes()).await.map_err(SshError::Channel)?;
    }
    channel.eof().await.map_err(SshError::Channel)?;

    let mut stdout = String::new();
    let mut stderr = String::new();
    let mut status = None;
    while let Some(msg) = channel.wait().await {
        match msg {
            ChannelMsg::Data { ref data } => {
                stdout.push_str(&String::from_utf8_lossy(data));
            }
            ChannelMsg::ExtendedData { ref data, ext: 1 } => {
                stderr.push_str(&String::from_utf8_lossy(data));
            }
            ChannelMsg::ExitStatus { exit_status } => status = Some(exit_status),
            _ => {}
        }
    }

    // No exit status at all means the command never reported one (channel closed
    // early); treat that as a failure rather than a silent success.
    Ok(ExecOutput { status: status.unwrap_or(1), stdout, stderr })
}

#[cfg(test)]
mod tests {
    use super::shell_quote;

    // The remote path comes from the server's own directory listing, so it can hold
    // anything a filename may hold — it must never be able to end the quoted string
    // and start a new command.
    #[test]
    fn quotes_paths_hostile_to_a_shell() {
        assert_eq!(shell_quote("/usr/local/bin/x.sh"), "'/usr/local/bin/x.sh'");
        assert_eq!(shell_quote("/srv/my scripts/x.sh"), "'/srv/my scripts/x.sh'");
        assert_eq!(shell_quote("/tmp/$(id).sh"), "'/tmp/$(id).sh'");
        assert_eq!(shell_quote("/tmp/a'; rm -rf /; '.sh"), r"'/tmp/a'\''; rm -rf /; '\''.sh'");
    }
}
