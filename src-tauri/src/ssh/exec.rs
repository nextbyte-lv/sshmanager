
use russh::ChannelMsg;

use super::{client::SshHandle, SshError};

pub fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', r"'\''"))
}

pub fn last_error_line(stderr: &str) -> Option<&str> {
    stderr.lines().map(str::trim).rfind(|line| !line.is_empty())
}

const FAILURE_STATUS_WHEN_NONE_REPORTED: u32 = 1;

pub struct ExecOutput {
    pub status: u32,
    pub stdout: String,
    pub stderr: String,
}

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

    Ok(ExecOutput { status: status.unwrap_or(FAILURE_STATUS_WHEN_NONE_REPORTED), stdout, stderr })
}

#[cfg(test)]
mod tests {
    use super::shell_quote;

    #[test]
    fn quoted_hostile_paths_cannot_end_the_quote_and_start_a_command() {
        assert_eq!(shell_quote("/usr/local/bin/x.sh"), "'/usr/local/bin/x.sh'");
        assert_eq!(shell_quote("/srv/my scripts/x.sh"), "'/srv/my scripts/x.sh'");
        assert_eq!(shell_quote("/tmp/$(id).sh"), "'/tmp/$(id).sh'");
        assert_eq!(shell_quote("/tmp/a'; rm -rf /; '.sh"), r"'/tmp/a'\''; rm -rf /; '\''.sh'");
    }
}
