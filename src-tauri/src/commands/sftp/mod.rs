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

// Kept out of `sftp_list_dir`: SFTP has no directory size, so each one is a full tree walk.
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
    let has_bits_outside_permissions = mode & !sftp::MODE_BITS != 0;
    if has_bits_outside_permissions {
        return Err(format!("{mode:o} is not a valid file mode").into());
    }
    if recursive {
        refuse_fs_root(&path, "refusing to change permissions of the whole filesystem")?;
    }

    let session = get_sftp(&state, &session_id).await?;
    let attempt = if recursive {
        sftp::set_mode_recursive(&session, &path, mode).await
    } else {
        sftp::set_mode(&session, &path, mode).await
    };

    // A recursive run refused halfway is safe to redo whole under sudo: re-applying a mode is idempotent.
    sudo_if_denied(attempt, || elevated_chmod(&state, &session_id, &path, mode, recursive)).await?;
    Ok(())
}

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
    if recursive {
        refuse_fs_root(&path, "refusing to change the owner of the whole filesystem")?;
    }

    let session = get_sftp(&state, &session_id).await?;
    let attempt = if recursive {
        sftp::set_owner_recursive(&session, &path, uid, gid).await
    } else {
        sftp::set_owner(&session, &path, uid, gid).await
    };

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
