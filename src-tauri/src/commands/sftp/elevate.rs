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

fn sudo_failed(operation: &str, sudo_reason: String) -> String {
    format!("cannot {operation}, and sudo could not either: {sudo_reason}")
}

async fn sudo_or_fail(state: &AppState, session_id: &str, quoted_args: &str, operation: &str) -> Result<(), String> {
    run_with_sudo(state, session_id, quoted_args).await.map_err(|reason| sudo_failed(operation, reason))
}

enum StagedPutFailure {
    BeforeStaging(CommandError),
    Staging(SshError),
    SudoCopy(String),
}

async fn sudo_put_via_staging(
    state: &AppState,
    session_id: &str,
    local_path: &Path,
    remote_path: &str,
    on_event: &impl Fn(UploadEvent),
) -> Result<(), StagedPutFailure> {
    let session = get_sftp(state, session_id).await.map_err(StagedPutFailure::BeforeStaging)?;
    let staged = format!("/tmp/.sshmanager-{}", Uuid::new_v4());
    let total_bytes = tokio::fs::metadata(local_path).await.map_err(|e| StagedPutFailure::BeforeStaging(e.into()))?.len();

    let report_progress_as_destination = |event: UploadEvent| {
        on_event(match event {
            UploadEvent::Progress { bytes_done, total_bytes, .. } => {
                UploadEvent::Progress { path: remote_path.to_string(), bytes_done, total_bytes }
            }
            other => other,
        })
    };
    let staged_result =
        sftp::copy_to_remote(&session, local_path, &staged, total_bytes, &report_progress_as_destination).await;

    let outcome = match staged_result {
        Err(e) => Err(StagedPutFailure::Staging(e)),
        Ok(()) => run_with_sudo(state, session_id, &cp_args(&staged, remote_path)).await.map_err(StagedPutFailure::SudoCopy),
    };

    if let Ok((ssh, _)) = state.session_ssh(session_id) {
        let _ = ssh::exec::run(&ssh, &format!("rm -f -- {}", shell_quote(&staged)), None).await;
    }

    outcome
}

pub(super) async fn elevated_write(
    state: &AppState,
    session_id: &str,
    local_path: &Path,
    remote_path: &str,
) -> Result<(), String> {
    sudo_put_via_staging(state, session_id, local_path, remote_path, &|_| {}).await.map_err(|e| match e {
        StagedPutFailure::BeforeStaging(e) => e.to_string(),
        StagedPutFailure::Staging(e) => format!("could not stage the file for a privileged write: {e}"),
        StagedPutFailure::SudoCopy(reason) => sudo_failed(&format!("write {remote_path}"), reason),
    })
}

pub(super) async fn elevated_mkdir(state: &AppState, session_id: &str, remote: &str) -> Result<(), String> {
    sudo_or_fail(state, session_id, &mkdir_args(remote), &format!("create {remote} on the server")).await
}

// The copied file's mtime is now, so the next upload re-sends it; `cp -p` would fix that
// but hand ownership to the login user, and `--preserve=timestamps` is GNU-only.
pub(super) async fn elevated_put(
    state: &AppState,
    session_id: &str,
    local_path: &Path,
    remote_path: &str,
    on_event: &impl Fn(UploadEvent),
) -> Result<(), String> {
    sudo_put_via_staging(state, session_id, local_path, remote_path, on_event).await.map_err(|e| match e {
        StagedPutFailure::BeforeStaging(e) => e.to_string(),
        StagedPutFailure::Staging(e) => format!("could not stage {remote_path} for a privileged upload: {e}"),
        StagedPutFailure::SudoCopy(reason) => sudo_failed(&format!("write {remote_path} on the server"), reason),
    })
}

pub(super) async fn elevated_delete(state: &AppState, session_id: &str, path: &str, is_dir: bool) -> Result<(), String> {
    refuse_fs_root(path, "refusing to delete the filesystem root")?;

    let args = format!("rm {}-- {}", if is_dir { "-r " } else { "" }, shell_quote(path));
    sudo_or_fail(state, session_id, &args, &format!("delete {path}")).await
}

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

fn chmod_args(mode: u32, recursive: bool, path: &str) -> String {
    format!("chmod {}{:04o} -- {}", if recursive { "-R " } else { "" }, mode, shell_quote(path))
}

// By number, as the SFTP attempt used: a name could resolve differently under sudo's NSS view.
fn chown_args(uid: u32, gid: u32, recursive: bool, path: &str) -> String {
    format!("chown {}{uid}:{gid} -- {}", if recursive { "-R " } else { "" }, shell_quote(path))
}

fn mkdir_args(path: &str) -> String {
    format!("mkdir -p -- {}", shell_quote(path))
}

// `cp`, not `mv`: onto an existing target it keeps that file's inode, owner and mode.
fn cp_args(source: &str, dest: &str) -> String {
    format!("cp -- {} {}", shell_quote(source), shell_quote(dest))
}

#[cfg(test)]
mod tests {
    use super::{chmod_args, chown_args, cp_args, mkdir_args};

    #[test]
    fn renders_the_escalated_chmod_as_four_octal_digits_keeping_special_bits() {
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

    #[test]
    fn guards_dash_leading_paths_in_the_escalated_upload_commands_from_being_read_as_flags() {
        assert_eq!(mkdir_args("/opt/app/-p"), "mkdir -p -- '/opt/app/-p'");
        assert_eq!(
            cp_args("/tmp/.sshmanager-1", "/etc/app/-rf conf"),
            "cp -- '/tmp/.sshmanager-1' '/etc/app/-rf conf'"
        );
    }
}
