//! The contract shared by every remote collector script (`monitor.sh`, `dimms.sh`,
//! `updates.sh`): how the script reaches the host, and how its output is read back.
//!
//! **Delivery.** The script goes on stdin to a bare `sh`, never as
//! `sh -c '<script>'`: the login shell may be fish or csh, both of which
//! reinterpret characters inside single quotes that the scripts' awk programs
//! depend on (see `tasks/lessons.md`). The login shell only ever sees the
//! two-character word `sh`.
//!
//! **Output.** Each script prints `@@name` section markers and a final `@@end`
//! sentinel. A section that fails costs that one section, not the whole read.
//! The exit status is deliberately ignored — `cat /proc/[0-9]*/stat` exits nonzero
//! whenever any process ended mid-read — so the sentinel is the only completeness
//! check: its absence means the channel died, or a ForceCommand/nologin shell ran
//! something else entirely.

use std::collections::HashMap;

use super::client::SshHandle;
use super::{exec, SshError};

/// Runs a collector script and hands back its stdout, whatever the exit status.
pub async fn run_script(ssh: &SshHandle, script: &str) -> Result<String, SshError> {
    // CRLF would arrive as a trailing \r on every line and break the remote shell.
    // `.gitattributes` pins the scripts to LF; this normalises anyway, because a
    // fresh clone on a machine with core.autocrlf=true is otherwise a silent,
    // baffling failure a long way from its cause.
    let script = script.replace("\r\n", "\n");
    let output = exec::run(ssh, "sh", Some(&script)).await?;
    Ok(output.stdout)
}

/// Why a collector's output cannot be trusted. Each caller words it for itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Incomplete {
    /// Not a single section marker came back.
    Empty,
    /// Some sections came back, but not the `@@end` sentinel.
    Truncated,
}

/// A collector's stdout, split on its `@@name` markers.
pub struct Sections<'a>(HashMap<&'a str, &'a str>);

impl<'a> Sections<'a> {
    pub fn parse(stdout: &'a str) -> Self {
        Self(split_sections(stdout))
    }

    /// Ok only when the `@@end` sentinel arrived.
    pub fn complete(&self) -> Result<(), Incomplete> {
        if self.0.contains_key("end") {
            Ok(())
        } else if self.0.is_empty() {
            Err(Incomplete::Empty)
        } else {
            Err(Incomplete::Truncated)
        }
    }

    /// A section's text, or empty when the script did not print it.
    pub fn get(&self, name: &str) -> &'a str {
        self.opt(name).unwrap_or("")
    }

    /// A section's text, or `None` when the script did not print it — for callers
    /// that must tell a missing section from an empty one.
    pub fn opt(&self, name: &str) -> Option<&'a str> {
        self.0.get(name).copied()
    }
}

fn split_sections(stdout: &str) -> HashMap<&str, &str> {
    let mut sections = HashMap::new();
    let mut name: Option<&str> = None;
    let mut start = 0usize;
    let mut cursor = 0usize;

    for line in stdout.split_inclusive('\n') {
        if let Some(header) = line.trim_end().strip_prefix("@@") {
            if let Some(previous) = name {
                sections.insert(previous, &stdout[start..cursor]);
            }
            name = Some(header);
            start = cursor + line.len();
        }
        cursor += line.len();
    }
    if let Some(previous) = name {
        sections.insert(previous, &stdout[start..cursor]);
    }
    sections
}

/// Test helper for any fragment that travels as a *command line* (under sudo,
/// whose stdin carries the password, or typed into a terminal): single quotes do
/// not protect backslashes, `!` or newlines under fish and csh.
#[cfg(test)]
pub(crate) fn assert_login_shell_safe(command: &str) {
    for forbidden in ['\\', '!', '\n'] {
        assert!(!command.contains(forbidden), "{forbidden:?} in {command:?}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_sections_and_requires_the_sentinel() {
        let complete = "@@uname\nLinux 6.1.0 x86_64\n@@loadavg\n0.5 0.4 0.3\n@@end\n";
        let sections = Sections::parse(complete);
        assert_eq!(sections.opt("uname"), Some("Linux 6.1.0 x86_64\n"));
        assert_eq!(sections.get("loadavg"), "0.5 0.4 0.3\n");
        assert_eq!(sections.opt("missing"), None);
        assert_eq!(sections.get("missing"), "");
        assert_eq!(sections.complete(), Ok(()));

        // A sample cut short mid-flight must be refused, not half-parsed: the exit
        // status cannot be trusted, so the sentinel is the only completeness proof.
        let cut = Sections::parse("@@uname\nLinux 6.1.0 x86_64\n@@stat\ncpu 1 0 0 1\n");
        assert_eq!(cut.complete(), Err(Incomplete::Truncated));
        assert_eq!(Sections::parse("").complete(), Err(Incomplete::Empty));
    }
}
