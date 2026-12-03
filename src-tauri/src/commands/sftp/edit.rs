use std::path::{Path, PathBuf};

use tauri::ipc::Channel;
use tauri::{AppHandle, Manager, State};

use crate::commands::CommandResult;
use crate::ssh::sftp::{self, FileSyncEvent};
use crate::state::{AppState, FileStamp, WatchedFile};

use super::elevate::{elevated_write, sudo_if_denied};
use super::get_sftp;

// Mirrors the remote path so the file keeps its extension for the OS's file association.
fn local_edit_path(app: &AppHandle, session_id: &str, remote_path: &str) -> CommandResult<PathBuf> {
    if remote_path.split('/').any(|segment| segment == "..") {
        return Err("invalid remote path".into());
    }
    let cache_dir = app.path().app_cache_dir().map_err(|e| e.to_string())?;
    let mut local_path = cache_dir.join("sftp-edit").join(session_id);
    for segment in remote_path.split('/').filter(|s| !s.is_empty()) {
        local_path.push(segment);
    }
    Ok(local_path)
}

#[tauri::command]
pub async fn sftp_open_file(
    app: AppHandle,
    state: State<'_, AppState>,
    session_id: String,
    remote_path: String,
    on_event: Channel<FileSyncEvent>,
) -> CommandResult<String> {
    let session = get_sftp(&state, &session_id).await?;
    let local_path = local_edit_path(&app, &session_id, &remote_path)?;
    if let Some(parent) = local_path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    sftp::download(&session, &remote_path, &local_path.to_string_lossy()).await?;

    let downloaded_stamp = tokio::fs::metadata(&local_path).await.ok().as_ref().and_then(FileStamp::of);

    state.watched_files.lock().unwrap().insert(
        local_path.clone(),
        WatchedFile {
            session_id: session_id.clone(),
            remote_path: remote_path.clone(),
            on_event,
            synced: downloaded_stamp,
        },
    );

    if let Some(parent) = local_path.parent() {
        let parent = parent.to_path_buf();
        let mut dirs = state.watched_dirs.lock().unwrap();
        // Inserted only after `watch()` succeeds, so a failed watch is retried on the next open.
        if !dirs.contains(&parent) {
            state
                .file_watcher
                .lock()
                .unwrap()
                .watcher()
                .watch(&parent, notify::RecursiveMode::NonRecursive)
                .map_err(|e| e.to_string())?;
            dirs.insert(parent);
        }
    }

    Ok(local_path.to_string_lossy().into_owned())
}

pub fn handle_fs_events(app: AppHandle, events: Vec<notify_debouncer_mini::DebouncedEvent>) {
    for event in events {
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            upload_watched_file(&app, &event.path).await;
        });
    }
}

async fn upload_watched_file(app: &AppHandle, path: &Path) {
    let state = app.state::<AppState>();
    let watched = {
        let files = state.watched_files.lock().unwrap();
        files
            .get(path)
            .map(|w| (w.session_id.clone(), w.remote_path.clone(), w.on_event.clone(), w.synced))
    };
    let Some((session_id, remote_path, on_event, synced)) = watched else {
        return;
    };

    let Ok(meta) = tokio::fs::metadata(path).await else {
        return;
    };
    let stamp = FileStamp::of(&meta);

    let unchanged_since_last_sync = stamp.is_some() && stamp == synced;
    if unchanged_since_last_sync {
        return;
    }

    let _ = on_event.send(FileSyncEvent::Uploading);

    match sync_watched_file(state.inner(), &session_id, path, &remote_path, &meta).await {
        Ok(elevated) => {
            if let Some(watched) = state.watched_files.lock().unwrap().get_mut(path) {
                watched.synced = stamp;
            }
            let _ = on_event.send(FileSyncEvent::Uploaded { elevated });
        }
        Err(e) => {
            let _ = on_event.send(FileSyncEvent::Error { message: e.to_string() });
        }
    }
}

async fn sync_watched_file(
    state: &AppState,
    session_id: &str,
    local_path: &Path,
    remote_path: &str,
    meta: &std::fs::Metadata,
) -> CommandResult<bool> {
    let session = get_sftp(state, session_id).await?;
    let attempt = sftp::upload_file(&session, local_path, remote_path, meta, &|_| {}).await.map(|_| ());
    sudo_if_denied(attempt, || elevated_write(state, session_id, local_path, remote_path)).await
}
