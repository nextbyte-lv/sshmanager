// The sudo fallbacks. SFTP has no notion of privilege escalation — the subsystem
// runs as the login user — so every operation the server refuses for lack of
// permission is re-issued here as a command line under sudo over an exec channel.

use std::future::Future;
use std::path::Path;

use uuid::Uuid;

use crate::commands::remote::{run_with_sudo, shell_quote};
use crate::commands::{CommandError, CommandResult};
use crate::ssh;
use crate::ssh::sftp::{self, UploadEvent};
use crate::ssh::SshError;
use crate::state::AppState;

use super::{get_sftp, refuse_fs_root};

// Settles an SFTP attempt, retrying it under sudo only when the server refused
// for lack of permission — never on a generic failure, which sudo would not get
// past either. Returns whether the retry was what succeeded.
pub(super) async fn sudo_if_denied<Fut>(attempt: Result<(), SshError>, retry: impl FnOnce() -> Fut) -> CommandResult<bool>
where
    Fut: Future<Output = Result<(), String>>,
{
    match attempt {
        Ok(()) => Ok(false),
        Err(e) if e.is_permission_denied() => Ok(retry().await.map(|()| true)?),
        Err(e) => Err(e.into()),
    }
}

// The message for an escalation that failed too: `what` is the operation as the
// plain attempt would have named it, `reason` what sudo said.
fn sudo_failed(what: &str, reason: String) -> String {
    format!("cannot {what}, and sudo could not either: {reason}")
}

// Runs one already-quoted command line under sudo, wording a refusal by `what`.
async fn sudo_or_fail(state: &AppState, session_id: &str, args: &str, what: &str) -> Result<(), String> {
    run_with_sudo(state, session_id, args).await.map_err(|reason| sudo_failed(what, reason))
}

// Why a staged privileged write failed, for each caller to word its own way.
enum StagedPut {
    // Nothing was staged: no session, or the local file could not be read.
    Setup(CommandError),
    // Writing the staging copy failed.
    Stage(SshError),
    // The `sudo cp` into place failed; holds sudo's reason.
    Copy(String),
}

// Writes `local_path` onto `remote_path` as root: stages the content somewhere the
// login user *can* write and copies it into place with sudo. `cp` onto an
// existing path keeps the target's inode, owner and mode, which is what editing
// in place should do (`mv` would replace the file with one owned by root and
// stamped 0600).
//
// Progress is re-labelled with the destination: the staging path is an
// implementation detail of the escalation, and the panel is showing the upload
// the user actually asked for.
async fn sudo_put_via_staging(
    state: &AppState,
    session_id: &str,
    local_path: &Path,
    remote_path: &str,
    on_event: &impl Fn(UploadEvent),
) -> Result<(), StagedPut> {
    let session = get_sftp(state, session_id).await.map_err(StagedPut::Setup)?;
    let staged = format!("/tmp/.sshmanager-{}", Uuid::new_v4());
    let total_bytes = tokio::fs::metadata(local_path).await.map_err(|e| StagedPut::Setup(e.into()))?.len();

    let staged_result = sftp::copy_to_remote(&session, local_path, &staged, total_bytes, &|event| {
        on_event(match event {
            UploadEvent::Progress { bytes_done, total_bytes, .. } => {
                UploadEvent::Progress { path: remote_path.to_string(), bytes_done, total_bytes }
            }
            other => other,
        })
    })
    .await;

    let outcome = match staged_result {
        Err(e) => Err(StagedPut::Stage(e)),
        Ok(()) => run_with_sudo(state, session_id, &cp_args(&staged, remote_path)).await.map_err(StagedPut::Copy),
    };

    // The staging file belongs to the login user, so clearing it needs no
    // privileges and must happen whether or not the copy went through.
    if let Ok((ssh, _)) = state.session_ssh(session_id) {
        let _ = ssh::exec::run(&ssh, &format!("rm -f -- {}", shell_quote(&staged)), None).await;
    }

    outcome
}

// The edited-file sync's escalation: a root-owned file simply cannot be opened
// for writing over SFTP, so it goes through the staging copy above.
pub(super) async fn elevated_write(
    state: &AppState,
    session_id: &str,
    local_path: &Path,
    remote_path: &str,
) -> Result<(), String> {
    let session = get_sftp(state, session_id).await.map_err(|e| e.to_string())?;
    let staged = format!("/tmp/.sshmanager-{}", Uuid::new_v4());
    let total_bytes = tokio::fs::metadata(local_path).await.map_err(|e| e.to_string())?.len();
    sftp::copy_to_remote(&session, local_path, &staged, total_bytes, &|_| {})
        .await
        .map_err(|e| format!("could not stage the file for a privileged write: {e}"))?;

    let copied = run_with_sudo(state, session_id, &cp_args(&staged, remote_path)).await;

    // The staging file belongs to the login user, so clearing it needs no privileges
    // and must happen whether or not the copy went through.
    if let Ok((ssh, _)) = state.session_ssh(session_id) {
        let _ = ssh::exec::run(&ssh, &format!("rm -f -- {}", shell_quote(&staged)), None).await;
    }

    copied.map_err(|reason| sudo_failed(&format!("write {remote_path}"), reason))
}

// A directory the login user cannot create because it cannot write the parent —
// the usual reason a folder upload stops at its first entry. `-p` keeps it
// idempotent, matching the plain SFTP branch's "already a directory is fine" rule.
pub(super) async fn elevated_mkdir(state: &AppState, session_id: &str, remote: &str) -> Result<(), String> {
    sudo_or_fail(state, session_id, &mkdir_args(remote), &format!("create {remote} on the server")).await
}

// The upload's counterpart to `elevated_write`: the same staging trick, but it
// reports progress so the panel's bar keeps moving through a large privileged
// file, and it is reached for a file that does not exist yet as often as for one
// that does.
//
// Plain `cp` for the same reason as the write path — onto an existing target it
// keeps that file's inode, owner and mode, where `mv` would replace it with a
// root-owned 0600 file. The cost is the mtime, which ends up as *now* instead of
// the local file's: an escalated file is therefore re-sent on the next upload
// rather than skipped by the size+mtime check. Copying the timestamp needs either
// `cp -p` (which would also hand the target's ownership to the login user) or a
// GNU-only `--preserve=timestamps`, and neither is worth it to save one transfer.
pub(super) async fn elevated_put(
    state: &AppState,
    session_id: &str,
    local_path: &Path,
    remote_path: &str,
    on_event: &impl Fn(UploadEvent),
) -> Result<(), String> {
    sudo_put_via_staging(state, session_id, local_path, remote_path, on_event).await.map_err(|e| match e {
        StagedPut::Setup(e) => e.to_string(),
        StagedPut::Stage(e) => format!("could not stage {remote_path} for a privileged upload: {e}"),
        StagedPut::Copy(reason) => sudo_failed(&format!("write {remote_path} on the server"), reason),
    })
}

// Same reasoning as the privileged write: deleting an entry needs write permission
// on the *directory* holding it, which a root-owned path like /usr/local/bin does
// not give the login user, and no SFTP request can escalate.
pub(super) async fn elevated_delete(state: &AppState, session_id: &str, path: &str, is_dir: bool) -> Result<(), String> {
    // A `sudo rm -r` is worth one guard: an empty or root path here would take the
    // whole filesystem with it, and no legitimate panel action produces one.
    refuse_fs_root(path, "refusing to delete the filesystem root")?;

    let args = format!("rm {}-- {}", if is_dir { "-r " } else { "" }, shell_quote(path));
    sudo_or_fail(state, session_id, &args, &format!("delete {path}")).await
}

// And again for the mode: chmod(2) is refused for anyone who is not the file's
// owner (or root), so a file the login user can read and even edit through the
// sudo write path above still can't be re-moded over SFTP. The mode is re-issued
// as a plain `chmod` on an exec channel, printed as four octal digits so the
// special bits survive.
pub(super) async fn elevated_chmod(
    state: &AppState,
    session_id: &str,
    path: &str,
    mode: u32,
    recursive: bool,
) -> Result<(), String> {
    let what = format!("change permissions of {path}");
    sudo_or_fail(state, session_id, &chmod_args(mode, recursive, path), &what).await
}

// The owner's version of the same story. chown(2) to another user is root-only
// everywhere, so the SFTP attempt is mostly a formality and this is the real path.
pub(super) async fn elevated_chown(
    state: &AppState,
    session_id: &str,
    path: &str,
    uid: u32,
    gid: u32,
    recursive: bool,
) -> Result<(), String> {
    let what = format!("change the owner of {path}");
    sudo_or_fail(state, session_id, &chown_args(uid, gid, recursive, path), &what).await
}

// `chmod [-R] MODE -- PATH`: the mode is a positional argument, so `--` goes after
// it and only guards the path. Four octal digits keep the special bits, and a
// leading zero leaves no doubt the value is octal.
fn chmod_args(mode: u32, recursive: bool, path: &str) -> String {
    format!("chmod {}{:04o} -- {}", if recursive { "-R " } else { "" }, mode, shell_quote(path))
}

// `chown [-R] UID:GID -- PATH`, by number: the ids are what the listing and the
// SFTP attempt used, and a name could resolve differently under sudo's NSS view.
fn chown_args(uid: u32, gid: u32, recursive: bool, path: &str) -> String {
    format!("chown {}{uid}:{gid} -- {}", if recursive { "-R " } else { "" }, shell_quote(path))
}

// `mkdir -p -- PATH` and `cp -- SOURCE DEST`. The `--` is the point of both: a
// remote path is user data and one starting with `-` would otherwise be read as a
// flag. `-p` makes the mkdir idempotent, so a directory another entry of the same
// upload already created is not an error.
fn mkdir_args(path: &str) -> String {
    format!("mkdir -p -- {}", shell_quote(path))
}

fn cp_args(source: &str, dest: &str) -> String {
    format!("cp -- {} {}", shell_quote(source), shell_quote(dest))
}

#[cfg(test)]
mod tests {
    use super::{chmod_args, chown_args, cp_args, mkdir_args};

    // The mode reaches the shell as text, where `644` vs `0644` vs a dropped
    // special bit are three different outcomes on the file.
    #[test]
    fn renders_the_escalated_chmod_as_octal() {
        assert_eq!(chmod_args(0o644, false, "/etc/hosts"), "chmod 0644 -- '/etc/hosts'");
        assert_eq!(chmod_args(0o755, true, "/srv/site"), "chmod -R 0755 -- '/srv/site'");
        assert_eq!(chmod_args(0o1777, false, "/tmp"), "chmod 1777 -- '/tmp'");
        assert_eq!(chmod_args(0o4755, false, "/usr/bin/x"), "chmod 4755 -- '/usr/bin/x'");
        assert_eq!(chmod_args(0, false, "/tmp/locked"), "chmod 0000 -- '/tmp/locked'");
    }

    #[test]
    fn renders_the_escalated_chown_by_number() {
        assert_eq!(chown_args(33, 33, false, "/var/www/x"), "chown 33:33 -- '/var/www/x'");
        assert_eq!(chown_args(0, 1000, true, "/srv/-site"), "chown -R 0:1000 -- '/srv/-site'");
    }

    // Both escalated upload commands must keep `--` in front of the paths: a
    // remote entry named `-rf` is a legal filename and an illegal flag.
    #[test]
    fn guards_the_escalated_upload_paths_against_flags() {
        assert_eq!(mkdir_args("/opt/app/-p"), "mkdir -p -- '/opt/app/-p'");
        assert_eq!(
            cp_args("/tmp/.sshmanager-1", "/etc/app/-rf conf"),
            "cp -- '/tmp/.sshmanager-1' '/etc/app/-rf conf'"
        );
    }
}
