// The SFTP browser's commands. The plain operations live here; `edit` handles
// files opened in a local application, `elevate` the sudo fallbacks for what the
// server refuses. The exec-based host queries (folder sizes, account names) are
// in `ssh::hostinfo`.

pub mod edit;
mod elevate;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use russh_sftp::client::SftpSession;
use tauri::ipc::Channel;
use tauri::State;

use crate::commands::CommandResult;
use crate::ssh::sftp::{self, LocalScan, SftpEntry, UploadEvent};
use crate::state::AppState;

use elevate::{elevated_chmod, elevated_chown, elevated_delete, elevated_mkdir, elevated_put, sudo_if_denied};
use crate::ssh::hostinfo::{self, DirSize, OwnerNames};

pub use edit::handle_fs_events;

async fn get_sftp(state: &AppState, session_id: &str) -> CommandResult<Arc<SftpSession>> {
    if let Some(existing) = state.sftp.lock().unwrap().get(session_id) {
        return Ok(existing.clone());
    }

    let (ssh, _) = state.session_ssh(session_id)?;

    let opened = Arc::new(sftp::open_sftp(&ssh).await?);
    state.sftp.lock().unwrap().insert(session_id.to_string(), opened.clone());
    Ok(opened)
}

// The guard every recursive operation carries: one anchored at the filesystem
// root would reach the whole machine, and no panel action legitimately asks for
// that. `refusal` is the message to give instead.
fn refuse_fs_root(path: &str, refusal: &str) -> Result<(), String> {
    if path.trim_matches('/').is_empty() {
        return Err(refusal.to_string());
    }
    Ok(())
}

#[tauri::command]
pub async fn sftp_canonicalize(state: State<'_, AppState>, session_id: String, path: String) -> CommandResult<String> {
    let session = get_sftp(&state, &session_id).await?;
    Ok(sftp::canonicalize(&session, &path).await?)
}

#[tauri::command]
pub async fn sftp_list_dir(
    state: State<'_, AppState>,
    session_id: String,
    path: String,
) -> CommandResult<Vec<SftpEntry>> {
    let session = get_sftp(&state, &session_id).await?;
    Ok(sftp::list_dir(&session, &path).await?)
}

// Recursive sizes for the given directories. Deliberately a separate, explicit
// call rather than part of `sftp_list_dir`: SFTP has no directory-size attribute,
// so every one of these is a full walk of the tree, and doing that eagerly for a
// listing of `/` would stat the whole machine before the panel could paint.
//
// The walk runs on the remote as a single `du`, not as a recursive `read_dir` from
// here — one round trip and the server's own directory cache, instead of one
// request per directory across the wire.
#[tauri::command]
pub async fn sftp_dir_sizes(
    state: State<'_, AppState>,
    session_id: String,
    paths: Vec<String>,
) -> CommandResult<Vec<DirSize>> {
    if paths.is_empty() {
        return Ok(Vec::new());
    }
    let (ssh, _) = state.session_ssh(&session_id)?;
    Ok(hostinfo::dir_sizes(&ssh, &paths).await?)
}

#[tauri::command]
pub async fn sftp_download(
    state: State<'_, AppState>,
    session_id: String,
    remote_path: String,
    local_path: String,
) -> CommandResult<()> {
    let session = get_sftp(&state, &session_id).await?;
    Ok(sftp::download(&session, &remote_path, &local_path).await?)
}

// Sizes up an upload before it starts, so the panel has a denominator for the
// progress it is about to report. Takes the whole selection at once rather than
// one path per call: the frontend uploads each picked path with its own
// `sftp_upload`, and a total that arrived per path would grow while the transfer
// was already running.
//
// Touches no session and opens no channel — it reads the local disk only — but it
// lives here because the upload it measures does.
#[tauri::command]
pub async fn sftp_scan_local(local_paths: Vec<String>) -> CommandResult<LocalScan> {
    let roots: Vec<PathBuf> = local_paths.into_iter().map(PathBuf::from).collect();
    Ok(sftp::scan_local_paths(&roots).await)
}

#[tauri::command]
pub async fn sftp_upload(
    state: State<'_, AppState>,
    session_id: String,
    local_path: String,
    remote_path: String,
    on_event: Channel<UploadEvent>,
) -> CommandResult<()> {
    let session = get_sftp(&state, &session_id).await?;
    let emit = |event: UploadEvent| {
        let _ = on_event.send(event);
    };
    // Everything the walk cannot do as the login user comes back through here.
    // Captured by reference and by `move` so the closure hands the async block
    // nothing but copies of references — the alternative is a borrow puzzle for
    // no gain, since all three outlive the upload.
    let (state_ref, sid, emit_ref) = (state.inner(), session_id.as_str(), &emit);
    let elevate = move |what: sftp::Elevate| async move {
        match what {
            sftp::Elevate::MakeDir { remote } => elevated_mkdir(state_ref, sid, &remote).await,
            sftp::Elevate::PutFile { local, remote } => {
                elevated_put(state_ref, sid, &local, &remote, emit_ref).await
            }
        }
    };
    Ok(sftp::upload_path(&session, Path::new(&local_path), &remote_path, &emit, &elevate).await?)
}

#[tauri::command]
pub async fn sftp_mkdir(state: State<'_, AppState>, session_id: String, path: String) -> CommandResult<()> {
    let session = get_sftp(&state, &session_id).await?;
    Ok(sftp::make_dir(&session, &path).await?)
}

#[tauri::command]
pub async fn sftp_delete(
    state: State<'_, AppState>,
    session_id: String,
    path: String,
    is_dir: bool,
) -> CommandResult<()> {
    let session = get_sftp(&state, &session_id).await?;
    // Same escalation rule as the write path: retry under sudo only when the
    // server refused for lack of permission, never on a generic failure.
    let attempt = sftp::remove(&session, &path, is_dir).await;
    sudo_if_denied(attempt, || elevated_delete(&state, &session_id, &path, is_dir)).await?;
    Ok(())
}

#[tauri::command]
pub async fn sftp_set_mode(
    state: State<'_, AppState>,
    session_id: String,
    path: String,
    mode: u32,
    recursive: bool,
) -> CommandResult<()> {
    // The frontend builds the mode from a checkbox grid and an octal field, so it
    // can only ever be a real mode — but this is the boundary, and a value with
    // type bits in it would ask the server to chmod a file into another kind.
    if mode & !sftp::MODE_BITS != 0 {
        return Err(format!("{mode:o} is not a valid file mode").into());
    }
    // The same guard the recursive delete carries: a recursive chmod anchored at
    // the filesystem root would re-mode the whole machine.
    if recursive {
        refuse_fs_root(&path, "refusing to change permissions of the whole filesystem")?;
    }

    let session = get_sftp(&state, &session_id).await?;
    let attempt = if recursive {
        sftp::set_mode_recursive(&session, &path, mode).await
    } else {
        sftp::set_mode(&session, &path, mode).await
    };

    // Same escalation rule as the write and delete paths. A recursive run may have
    // re-moded part of the tree before being refused; re-applying the same mode to
    // all of it under sudo is idempotent.
    sudo_if_denied(attempt, || elevated_chmod(&state, &session_id, &path, mode, recursive)).await?;
    Ok(())
}

// The host's users and groups, so the panel can show `www-data` rather than `33`
// and offer names when changing an owner. Fetched once per session by the panel:
// the account database rarely changes, and a lookup per listing would be another
// exec channel on every click.
//
// Never fails past the session lookup: names are a convenience over the ids the
// listing already has, so a host that won't say just leaves the panel showing
// numbers.
#[tauri::command]
pub async fn sftp_owner_names(state: State<'_, AppState>, session_id: String) -> CommandResult<OwnerNames> {
    let (ssh, _) = state.session_ssh(&session_id)?;
    Ok(hostinfo::owner_names(&ssh).await)
}

#[tauri::command]
pub async fn sftp_set_owner(
    state: State<'_, AppState>,
    session_id: String,
    path: String,
    uid: u32,
    gid: u32,
    recursive: bool,
) -> CommandResult<()> {
    // The same guard the recursive chmod carries: handing the whole filesystem to
    // one user is never a panel action.
    if recursive {
        refuse_fs_root(&path, "refusing to change the owner of the whole filesystem")?;
    }

    let session = get_sftp(&state, &session_id).await?;
    let attempt = if recursive {
        sftp::set_owner_recursive(&session, &path, uid, gid).await
    } else {
        sftp::set_owner(&session, &path, uid, gid).await
    };

    // Giving a file away is root's business on every Unix, so for anything but a
    // group change within the login user's own groups the sudo retry is the path
    // that actually runs.
    sudo_if_denied(attempt, || elevated_chown(&state, &session_id, &path, uid, gid, recursive)).await?;
    Ok(())
}

#[tauri::command]
pub async fn sftp_rename(
    state: State<'_, AppState>,
    session_id: String,
    from: String,
    to: String,
) -> CommandResult<()> {
    let session = get_sftp(&state, &session_id).await?;
    Ok(sftp::rename(&session, &from, &to).await?)
}
