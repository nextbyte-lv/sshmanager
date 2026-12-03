use std::collections::{HashMap, HashSet};

use serde::Serialize;

use super::client::SshHandle;
use super::exec::{self, last_error_line, shell_quote};
use super::SshError;

#[derive(Debug, Clone, Serialize)]
pub struct DirSize {
    pub path: String,
    pub bytes: u64,
    // Part of the tree was unreadable, so `bytes` is a lower bound.
    pub partial: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Account {
    pub id: u32,
    pub name: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct OwnerNames {
    pub users: Vec<Account>,
    pub groups: Vec<Account>,
}

const APPARENT_BYTE_UNIT: u64 = 1;
const POSIX_BLOCK_BYTES: u64 = 1024;

// `paths` must not be empty: with no operands `du` silently sizes the working directory.
pub async fn dir_sizes(ssh: &SshHandle, paths: &[String]) -> Result<Vec<DirSize>, SshError> {
    // Fall back on empty stdout, not exit status: hitting one unreadable
    // subdirectory exits nonzero yet still prints usable totals.
    let gnu_apparent = exec::run(ssh, &du_command(paths, true), None).await?;
    if !gnu_apparent.stdout.trim().is_empty() {
        return Ok(parse_du(&gnu_apparent.stdout, &gnu_apparent.stderr, APPARENT_BYTE_UNIT, paths));
    }

    let posix_blocks = exec::run(ssh, &du_command(paths, false), None).await?;
    if !posix_blocks.stdout.trim().is_empty() {
        return Ok(parse_du(&posix_blocks.stdout, &posix_blocks.stderr, POSIX_BLOCK_BYTES, paths));
    }

    Err(SshError::Collector(
        last_error_line(&posix_blocks.stderr)
            .or_else(|| last_error_line(&gnu_apparent.stderr))
            .unwrap_or("the server reported no folder sizes")
            .to_string(),
    ))
}

pub async fn owner_names(ssh: &SshHandle) -> OwnerNames {
    OwnerNames { users: read_accounts(ssh, "passwd").await, groups: read_accounts(ssh, "group").await }
}

async fn read_accounts(ssh: &SshHandle, db: &str) -> Vec<Account> {
    let nss_including_ldap = format!("getent {db}");
    let flat_file_where_getent_is_missing = format!("cat /etc/{db}");
    for command in [nss_including_ldap, flat_file_where_getent_is_missing] {
        if let Ok(output) = exec::run(ssh, &command, None).await {
            let accounts = parse_accounts(&output.stdout);
            if !accounts.is_empty() {
                return accounts;
            }
        }
    }
    Vec::new()
}

fn parse_accounts(text: &str) -> Vec<Account> {
    let mut seen_ids = HashSet::new();
    let mut accounts: Vec<Account> = text
        .lines()
        .filter(|line| !line.starts_with('#'))
        .filter_map(|line| {
            let mut fields = line.split(':');
            let name = fields.next()?.trim();
            let id = fields.nth(1)?.trim().parse::<u32>().ok()?;
            (!name.is_empty()).then(|| Account { id, name: name.to_string() })
        })
        .filter(|account| seen_ids.insert(account.id))
        .collect();
    accounts.sort_by(|a, b| a.name.cmp(&b.name));
    accounts
}

// `env` because csh and fish reject a `VAR=value cmd` prefix. The C locale makes GNU
// du quote paths as '/root' (not ‘/root’), the form `diagnostics_name_path_or_below` matches.
fn du_command(paths: &[String], apparent_bytes: bool) -> String {
    let quoted: Vec<String> = paths.iter().map(|path| shell_quote(path)).collect();
    format!("env LC_ALL=C du -s{} -- {}", if apparent_bytes { 'b' } else { 'k' }, quoted.join(" "))
}

fn parse_du(stdout: &str, stderr: &str, unit_bytes: u64, paths: &[String]) -> Vec<DirSize> {
    let units_by_echoed_path: HashMap<&str, u64> = stdout
        .lines()
        .filter_map(|line| {
            let (size, path) = line.split_once('\t')?;
            Some((path.trim_end_matches('\r'), size.trim().parse::<u64>().ok()?))
        })
        .collect();

    paths
        .iter()
        .filter_map(|path| {
            let units = units_by_echoed_path.get(path.as_str())?;
            Some(DirSize {
                path: path.clone(),
                bytes: units.saturating_mul(unit_bytes),
                partial: diagnostics_name_path_or_below(stderr, path),
            })
        })
        .collect()
}

fn diagnostics_name_path_or_below(stderr: &str, path: &str) -> bool {
    let quoted_path = format!("'{path}'");
    let descendant_prefix = format!("{}/", path.trim_end_matches('/'));
    stderr.lines().any(|line| line.contains(&quoted_path) || line.contains(&descendant_prefix))
}

#[cfg(test)]
mod tests {
    use super::{diagnostics_name_path_or_below, du_command, parse_accounts, parse_du};

    #[test]
    fn reads_passwd_and_group_lines_keeping_the_first_name_per_id_like_getpwuid() {
        let passwd = "# comment\nroot:x:0:0:root:/root:/bin/bash\ntoor:x:0:0::/root:/bin/sh\n\
                      www-data:x:33:33:www-data:/var/www:/usr/sbin/nologin\nbroken line\nbad:x:nan:0::/:\n";
        let ids = |text| parse_accounts(text).into_iter().map(|a| (a.id, a.name)).collect::<Vec<_>>();
        assert_eq!(ids(passwd), vec![(0, "root".to_string()), (33, "www-data".to_string())]);
        assert_eq!(ids("sudo:x:27:alice,bob\nadm:x:4:syslog\n"), vec![(4, "adm".to_string()), (27, "sudo".to_string())]);
    }

    #[test]
    fn builds_a_batched_du_per_unit() {
        let paths = vec!["/srv/site".to_string(), "/srv/my logs".to_string()];
        assert_eq!(du_command(&paths, true), "env LC_ALL=C du -sb -- '/srv/site' '/srv/my logs'");
        assert_eq!(du_command(&paths, false), "env LC_ALL=C du -sk -- '/srv/site' '/srv/my logs'");
    }

    #[test]
    fn an_unstatable_path_printing_no_line_does_not_shift_later_sizes() {
        let paths = vec!["/a".to_string(), "/var/empty".to_string(), "/b".to_string()];
        let stdout = "4096\t/a\n81920\t/b\n";
        let sizes = parse_du(stdout, "", 1, &paths);
        assert_eq!(sizes.len(), 2);
        assert_eq!((sizes[0].path.as_str(), sizes[0].bytes), ("/a", 4096));
        assert_eq!((sizes[1].path.as_str(), sizes[1].bytes), ("/b", 81920));
    }

    #[test]
    fn scales_block_counts_and_ignores_unrequested_or_unparsable_lines() {
        let paths = vec!["/srv".to_string()];
        let stdout = "12\t/srv\n99\t/not-requested\nrubbish\n";
        let sizes = parse_du(stdout, "", 1024, &paths);
        assert_eq!(sizes.len(), 1);
        assert_eq!(sizes[0].bytes, 12 * 1024);
    }

    #[test]
    fn flags_an_unreadable_tree_without_blaming_a_path_that_is_only_a_prefix() {
        let stderr = "du: cannot read directory '/srv/ab/private': Permission denied\n";
        assert!(diagnostics_name_path_or_below(stderr, "/srv/ab"));
        assert!(!diagnostics_name_path_or_below(stderr, "/srv/a"));
        let argument_itself_unreadable = "du: cannot read directory '/root': Permission denied";
        assert!(diagnostics_name_path_or_below(argument_itself_unreadable, "/root"));
        assert!(!diagnostics_name_path_or_below("", "/srv/ab"));
    }
}
