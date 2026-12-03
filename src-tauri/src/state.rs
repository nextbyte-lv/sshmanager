use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime};

use notify::RecommendedWatcher;
use notify_debouncer_mini::Debouncer;
use russh_sftp::client::SftpSession;
use tauri::ipc::Channel;
use tokio::sync::mpsc::UnboundedSender;

use crate::ssh::client::SshHandle;
use crate::ssh::monitor::{RawSample, Snapshot};
use crate::ssh::pty::SessionCommand;
use crate::ssh::sftp::FileSyncEvent;
use crate::storage::ConnectionsStore;

pub struct SessionHandle {
    pub cmd_tx: UnboundedSender<SessionCommand>,
    pub ssh: SshHandle,
    pub connection_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileStamp {
    pub mtime: SystemTime,
    pub size: u64,
}

impl FileStamp {
    pub fn of(meta: &std::fs::Metadata) -> Option<Self> {
        Some(Self { mtime: meta.modified().ok()?, size: meta.len() })
    }
}

pub struct WatchedFile {
    pub session_id: String,
    pub remote_path: String,
    pub on_event: Channel<FileSyncEvent>,
    pub synced: Option<FileStamp>,
}

#[derive(Default)]
pub struct MonitorState {
    pub previous: Option<(Instant, RawSample)>,
    pub recent: Option<(Instant, Snapshot)>,
    pub recent_elevated: bool,
}

pub struct AppState {
    pub connections: Mutex<ConnectionsStore>,
    pub sessions: Mutex<HashMap<String, SessionHandle>>,
    pub sftp: Mutex<HashMap<String, Arc<SftpSession>>>,
    pub monitor: Mutex<HashMap<String, Arc<tokio::sync::Mutex<MonitorState>>>>,
    pub file_watcher: Mutex<Debouncer<RecommendedWatcher>>,
    pub watched_dirs: Mutex<HashSet<PathBuf>>,
    pub watched_files: Mutex<HashMap<PathBuf, WatchedFile>>,
}

impl AppState {
    pub fn new(connections: ConnectionsStore, file_watcher: Debouncer<RecommendedWatcher>) -> Self {
        Self {
            connections: Mutex::new(connections),
            sessions: Mutex::new(HashMap::new()),
            sftp: Mutex::new(HashMap::new()),
            monitor: Mutex::new(HashMap::new()),
            file_watcher: Mutex::new(file_watcher),
            watched_dirs: Mutex::new(HashSet::new()),
            watched_files: Mutex::new(HashMap::new()),
        }
    }

    pub fn session_ssh(&self, session_id: &str) -> Result<(SshHandle, String), String> {
        let sessions = self.sessions.lock().unwrap();
        let session = sessions.get(session_id).ok_or_else(|| "session not found".to_string())?;
        Ok((session.ssh.clone(), session.connection_id.clone()))
    }

    pub fn send(&self, session_id: &str, command: SessionCommand) -> Result<(), String> {
        let sessions = self.sessions.lock().unwrap();
        let session = sessions.get(session_id).ok_or_else(|| "session not found".to_string())?;
        session.cmd_tx.send(command).map_err(|_| "session already closed".to_string())
    }

    pub fn drop_session_caches(&self, session_id: &str) {
        self.sftp.lock().unwrap().remove(session_id);
        self.monitor.lock().unwrap().remove(session_id);
    }

    pub fn forget_session(&self, session_id: &str) -> Option<SessionHandle> {
        let session = self.sessions.lock().unwrap().remove(session_id);
        self.drop_session_caches(session_id);
        self.watched_files.lock().unwrap().retain(|_, watched| watched.session_id != session_id);
        session
    }
}
