use std::collections::HashMap;

use super::client::SshHandle;
use super::{exec, SshError};

pub async fn run_script(ssh: &SshHandle, script: &str) -> Result<String, SshError> {
    let script_with_lf_endings = script.replace("\r\n", "\n");
    // On stdin to a bare `sh`, never `sh -c '<script>'`: fish and csh reinterpret
    // characters inside single quotes. Exit status is ignored; `@@end` proves completeness.
    let output = exec::run(ssh, "sh", Some(&script_with_lf_endings)).await?;
    Ok(output.stdout)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Incomplete {
    Empty,
    Truncated,
}

pub struct Sections<'a>(HashMap<&'a str, &'a str>);

impl<'a> Sections<'a> {
    pub fn parse(stdout: &'a str) -> Self {
        Self(split_sections(stdout))
    }

    pub fn complete(&self) -> Result<(), Incomplete> {
        if self.0.contains_key("end") {
            Ok(())
        } else if self.0.is_empty() {
            Err(Incomplete::Empty)
        } else {
            Err(Incomplete::Truncated)
        }
    }

    pub fn get(&self, name: &str) -> &'a str {
        self.opt(name).unwrap_or("")
    }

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

#[cfg(test)]
const UNPROTECTED_BY_SINGLE_QUOTES_UNDER_FISH_AND_CSH: [char; 3] = ['\\', '!', '\n'];

#[cfg(test)]
pub(crate) fn assert_login_shell_safe(command: &str) {
    for forbidden in UNPROTECTED_BY_SINGLE_QUOTES_UNDER_FISH_AND_CSH {
        assert!(!command.contains(forbidden), "{forbidden:?} in {command:?}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_sections_and_refuses_output_cut_short_before_the_end_sentinel() {
        let complete = "@@uname\nLinux 6.1.0 x86_64\n@@loadavg\n0.5 0.4 0.3\n@@end\n";
        let sections = Sections::parse(complete);
        assert_eq!(sections.opt("uname"), Some("Linux 6.1.0 x86_64\n"));
        assert_eq!(sections.get("loadavg"), "0.5 0.4 0.3\n");
        assert_eq!(sections.opt("missing"), None);
        assert_eq!(sections.get("missing"), "");
        assert_eq!(sections.complete(), Ok(()));

        let cut = Sections::parse("@@uname\nLinux 6.1.0 x86_64\n@@stat\ncpu 1 0 0 1\n");
        assert_eq!(cut.complete(), Err(Incomplete::Truncated));
        assert_eq!(Sections::parse("").complete(), Err(Incomplete::Empty));
    }
}
