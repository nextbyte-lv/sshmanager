// Facts about the host that SFTP itself cannot answer — recursive directory sizes
// and the names behind numeric uids/gids — read with one-off commands over exec
// channels on the session's existing connection.
//
// Exec-level code that would sit in `ssh/` but for its use of `shell_quote` and
// `last_error_line`, which live in `commands::remote`.

use std::collections::{HashMap, HashSet};

use serde::Serialize;

use crate::commands::remote::{last_error_line, shell_quote};
use crate::commands::CommandResult;
use crate::ssh::client::SshHandle;
use crate::ssh::exec;

// The recursive size of one directory. SFTP itself has no such attribute — a
// directory's `size` in a listing is its own inode's size — so this is summed on
// the remote by `du` over an exec channel (see `dir_sizes`).
#[derive(Debug, Clone, Serialize)]
pub struct DirSize {
    pub path: String,
    pub bytes: u64,
    // True when part of the tree was unreadable, making `bytes` a lower bound.
    pub partial: bool,
}

// One user or group the host knows by name. SFTP v3 listings carry only the
// numeric uid/gid — the names live in the host's account database, read over an
// exec channel (see `owner_names`).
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

// Recursive sizes for `paths`, which must not be empty: with no operands at all
// `du` would silently size the working directory.
//
// GNU `du -b` counts apparent bytes, which is the same thing the panel shows for
// files. BSD, macOS and older busybox `du` reject `-b`, so those fall back to
// POSIX `-k` and its 1024-byte blocks. Emptiness of stdout picks the fallback, not
// the exit status: a run that merely hit an unreadable subdirectory also exits
// nonzero, yet still prints usable totals.
pub(super) async fn dir_sizes(ssh: &SshHandle, paths: &[String]) -> CommandResult<Vec<DirSize>> {
    let apparent = exec::run(ssh, &du_command(paths, true), None).await?;
    if !apparent.stdout.trim().is_empty() {
        return Ok(parse_du(&apparent.stdout, &apparent.stderr, 1, paths));
    }

    let blocks = exec::run(ssh, &du_command(paths, false), None).await?;
    if !blocks.stdout.trim().is_empty() {
        return Ok(parse_du(&blocks.stdout, &blocks.stderr, 1024, paths));
    }

    Err(last_error_line(&blocks.stderr)
        .or_else(|| last_error_line(&apparent.stderr))
        .unwrap_or("the server reported no folder sizes")
        .into())
}

// The host's users and groups. Never fails: names are a convenience over the ids
// the listing already has, so a host that won't say (no `getent`, an unreadable
// `/etc/passwd`) just yields empty lists.
pub(super) async fn owner_names(ssh: &SshHandle) -> OwnerNames {
    OwnerNames { users: account_db(ssh, "passwd").await, groups: account_db(ssh, "group").await }
}

// `getent` sees every account NSS does — LDAP and sssd users included — but
// macOS, BSD and minimal containers don't have it, and there the flat file is
// the whole story anyway.
async fn account_db(ssh: &SshHandle, db: &str) -> Vec<Account> {
    for command in [format!("getent {db}"), format!("cat /etc/{db}")] {
        if let Ok(output) = exec::run(ssh, &command, None).await {
            let accounts = parse_accounts(&output.stdout);
            if !accounts.is_empty() {
                return accounts;
            }
        }
    }
    Vec::new()
}

// One `name:x:id:...` line per account — the layout `getent` and the flat files
// share for both passwd and group. A uid can carry several names (`root` and
// `toor`); the first one wins, as it does for `getpwuid` and so for `ls -l`.
// Sorted by name, which is how the owner picker lists them.
fn parse_accounts(text: &str) -> Vec<Account> {
    let mut seen = HashSet::new();
    let mut accounts: Vec<Account> = text
        .lines()
        .filter(|line| !line.starts_with('#'))
        .filter_map(|line| {
            let mut fields = line.split(':');
            let name = fields.next()?.trim();
            let id = fields.nth(1)?.trim().parse::<u32>().ok()?;
            (!name.is_empty()).then(|| Account { id, name: name.to_string() })
        })
        .filter(|account| seen.insert(account.id))
        .collect();
    accounts.sort_by(|a, b| a.name.cmp(&b.name));
    accounts
}

// `du -s<unit> -- PATH...`: `-s` collapses each argument to a single total line,
// and the unit is `b` (apparent bytes, GNU) or `k` (1024-byte blocks, POSIX).
//
// Run through `env` so the C locale is forced without a `VAR=value cmd` prefix,
// which the account's *login* shell may not accept (csh and fish both reject it,
// the same trap the sudo path documents). The locale matters because GNU
// coreutils quotes paths in its diagnostics the way the locale asks it to —
// ‘/root’ in a UTF-8 locale, '/root' under C — and `names_path` reads those
// diagnostics to decide whether a total is complete.
fn du_command(paths: &[String], apparent: bool) -> String {
    let quoted: Vec<String> = paths.iter().map(|path| shell_quote(path)).collect();
    format!("env LC_ALL=C du -s{} -- {}", if apparent { 'b' } else { 'k' }, quoted.join(" "))
}

// `du -s` writes one `<size>\t<path>` line per argument, echoing the path exactly
// as it was given. Results are matched back by that echoed path rather than by
// line order, because an argument `du` cannot stat at all prints no line and would
// otherwise shift every result after it. Only requested paths are returned, so a
// surprising echo cannot invent an entry; a name containing a tab or a newline is
// the one case this can't recover, and that folder is simply left unsized.
fn parse_du(stdout: &str, stderr: &str, unit_bytes: u64, paths: &[String]) -> Vec<DirSize> {
    let sizes: HashMap<&str, u64> = stdout
        .lines()
        .filter_map(|line| {
            let (size, path) = line.split_once('\t')?;
            Some((path.trim_end_matches('\r'), size.trim().parse::<u64>().ok()?))
        })
        .collect();

    paths
        .iter()
        .filter_map(|path| {
            let units = sizes.get(path.as_str())?;
            Some(DirSize {
                path: path.clone(),
                bytes: units.saturating_mul(unit_bytes),
                partial: names_path(stderr, path),
            })
        })
        .collect()
}

// `du`'s exit status covers the whole run, so a batched call can't learn from it
// which of its arguments it failed to read. The diagnostics do name the path —
// `du: cannot read directory '/srv/log/private': Permission denied` — so a total
// counts as partial when some diagnostic names that argument or something beneath
// it. Matching `'<path>'` and `<path>/` rather than a bare substring keeps
// `/srv/a` from being blamed for a failure under `/srv/ab`.
fn names_path(stderr: &str, path: &str) -> bool {
    let exact = format!("'{path}'");
    let under = format!("{}/", path.trim_end_matches('/'));
    stderr.lines().any(|line| line.contains(&exact) || line.contains(&under))
}

#[cfg(test)]
mod tests {
    use super::{du_command, names_path, parse_accounts, parse_du};

    #[test]
    fn reads_passwd_and_group_lines() {
        let passwd = "# comment\nroot:x:0:0:root:/root:/bin/bash\ntoor:x:0:0::/root:/bin/sh\n\
                      www-data:x:33:33:www-data:/var/www:/usr/sbin/nologin\nbroken line\nbad:x:nan:0::/:\n";
        let ids = |text| parse_accounts(text).into_iter().map(|a| (a.id, a.name)).collect::<Vec<_>>();
        // `toor` shares uid 0 with the earlier `root` and loses, as with getpwuid.
        assert_eq!(ids(passwd), vec![(0, "root".to_string()), (33, "www-data".to_string())]);
        assert_eq!(ids("sudo:x:27:alice,bob\nadm:x:4:syslog\n"), vec![(4, "adm".to_string()), (27, "sudo".to_string())]);
    }

    // With no operands at all `du` would silently size the working directory, so the
    // command must never be built from an empty list (the caller returns early).
    #[test]
    fn builds_a_batched_du_per_unit() {
        let paths = vec!["/srv/site".to_string(), "/srv/my logs".to_string()];
        assert_eq!(du_command(&paths, true), "env LC_ALL=C du -sb -- '/srv/site' '/srv/my logs'");
        assert_eq!(du_command(&paths, false), "env LC_ALL=C du -sk -- '/srv/site' '/srv/my logs'");
    }

    // The whole point of keying on the echoed path: `/var/empty` prints nothing at
    // all, and a line-order mapping would hand its follower's size to it.
    #[test]
    fn matches_du_output_to_the_path_it_names() {
        let paths = vec!["/a".to_string(), "/var/empty".to_string(), "/b".to_string()];
        let stdout = "4096\t/a\n81920\t/b\n";
        let sizes = parse_du(stdout, "", 1, &paths);
        assert_eq!(sizes.len(), 2);
        assert_eq!((sizes[0].path.as_str(), sizes[0].bytes), ("/a", 4096));
        assert_eq!((sizes[1].path.as_str(), sizes[1].bytes), ("/b", 81920));
    }

    // `-k` reports 1024-byte blocks, so the fallback's numbers are only right after
    // scaling; unrequested and unparsable lines must not become entries.
    #[test]
    fn scales_block_counts_and_ignores_noise() {
        let paths = vec!["/srv".to_string()];
        let stdout = "12\t/srv\n99\t/not-requested\nrubbish\n";
        let sizes = parse_du(stdout, "", 1024, &paths);
        assert_eq!(sizes.len(), 1);
        assert_eq!(sizes[0].bytes, 12 * 1024);
    }

    // A total summed over a tree `du` could not fully read is a lower bound, and
    // has to say so rather than pass for the real size.
    #[test]
    fn flags_the_total_whose_tree_was_unreadable() {
        let stderr = "du: cannot read directory '/srv/ab/private': Permission denied\n";
        assert!(names_path(stderr, "/srv/ab"));
        // A prefix of another argument's path is not the same argument.
        assert!(!names_path(stderr, "/srv/a"));
        // The argument itself being unreadable is named without a trailing slash.
        assert!(names_path("du: cannot read directory '/root': Permission denied", "/root"));
        assert!(!names_path("", "/srv/ab"));
    }
}
