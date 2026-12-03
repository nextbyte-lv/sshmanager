use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use russh_sftp::client::fs::Metadata;
use russh_sftp::client::SftpSession;
use serde::Serialize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::{client::SshHandle, SshError};

const UPLOAD_CHUNK_SIZE: usize = 256 * 1024;

// The bits above these hold the file type, which a setstat must never send.
pub const MODE_BITS: u32 = 0o7777;

#[derive(Debug, Clone, Serialize)]
pub struct SftpEntry {
    pub name: String,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub size: Option<u64>,
    pub modified: Option<i64>,
    pub mode: Option<u32>,
    pub uid: Option<u32>,
    pub gid: Option<u32>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum UploadEvent {
    Started { path: String, total_bytes: u64 },
    Progress { path: String, bytes_done: u64, total_bytes: u64 },
    Skipped { path: String, total_bytes: u64 },
    FileDone { path: String },
    FileError { path: String, message: String },
    Done { uploaded: u32, skipped: u32, failed: u32 },
}

// Owned rather than borrowed so the future the caller's closure returns is one concrete type.
#[derive(Debug, Clone)]
pub enum Elevate {
    MakeDir { remote: String },
    PutFile { local: PathBuf, remote: String },
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FileSyncEvent {
    Uploading,
    Uploaded { elevated: bool },
    Error { message: String },
}

pub async fn open_sftp(ssh: &SshHandle) -> Result<SftpSession, SshError> {
    let channel = ssh.channel_open_session().await.map_err(SshError::Channel)?;
    channel.request_subsystem(true, "sftp").await.map_err(SshError::Channel)?;
    SftpSession::new(channel.into_stream()).await.map_err(SshError::Sftp)
}

pub async fn canonicalize(sftp: &SftpSession, path: &str) -> Result<String, SshError> {
    sftp.canonicalize(path).await.map_err(SshError::Sftp)
}

pub async fn list_dir(sftp: &SftpSession, path: &str) -> Result<Vec<SftpEntry>, SshError> {
    let entries = sftp.read_dir(path).await.map_err(SshError::Sftp)?;
    let mut result: Vec<SftpEntry> = entries
        .map(|entry| {
            let metadata = entry.metadata();
            let file_type = metadata.file_type();
            SftpEntry {
                name: entry.file_name(),
                is_dir: file_type.is_dir(),
                // Listing attributes are lstat's: the link's own type and mode, never its target's.
                is_symlink: file_type.is_symlink(),
                size: metadata.size,
                modified: metadata.mtime.map(|m| m as i64),
                mode: metadata.permissions.map(|bits| bits & MODE_BITS),
                uid: metadata.uid,
                gid: metadata.gid,
            }
        })
        .collect();
    result.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    Ok(result)
}

pub async fn download(sftp: &SftpSession, remote_path: &str, local_path: &str) -> Result<(), SshError> {
    let data = sftp
        .read(remote_path)
        .await
        .map_err(|source| SshError::RemoteRead { path: remote_path.to_string(), source })?;
    tokio::fs::write(local_path, data).await?;
    Ok(())
}

fn is_self_or_parent_entry(name: &str) -> bool {
    name == "." || name == ".."
}

fn join_remote(dir: &str, name: &str) -> String {
    format!("{}/{}", dir.trim_end_matches('/'), name)
}

fn local_mtime_secs(meta: &std::fs::Metadata) -> Option<u32> {
    meta.modified().ok()?.duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs() as u32)
}

pub(crate) async fn copy_to_remote(
    sftp: &SftpSession,
    local_path: &Path,
    remote_path: &str,
    total_bytes: u64,
    on_event: &impl Fn(UploadEvent),
) -> Result<(), SshError> {
    let mut local_file = tokio::fs::File::open(local_path).await?;
    let mut remote_file = sftp
        .create(remote_path)
        .await
        .map_err(|source| SshError::RemoteWrite { path: remote_path.to_string(), source })?;

    let mut buf = vec![0u8; UPLOAD_CHUNK_SIZE];
    let mut done = 0u64;
    loop {
        let n = local_file.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        remote_file.write_all(&buf[..n]).await.map_err(SshError::Transfer)?;
        done += n as u64;
        on_event(UploadEvent::Progress { path: remote_path.to_string(), bytes_done: done, total_bytes });
    }
    remote_file.shutdown().await.map_err(SshError::Transfer)?;
    Ok(())
}

pub(crate) async fn upload_file(
    sftp: &SftpSession,
    local_path: &Path,
    remote_path: &str,
    local_meta: &std::fs::Metadata,
    on_event: &impl Fn(UploadEvent),
) -> Result<bool, SshError> {
    let local_size = local_meta.len();
    let local_mtime = local_mtime_secs(local_meta);

    if let Some(local_mtime) = local_mtime {
        if remote_has_same_size_and_mtime(sftp, remote_path, local_size, local_mtime).await {
            on_event(UploadEvent::Skipped { path: remote_path.to_string(), total_bytes: local_size });
            return Ok(false);
        }
    }

    on_event(UploadEvent::Started { path: remote_path.to_string(), total_bytes: local_size });
    copy_to_remote(sftp, local_path, remote_path, local_size, on_event).await?;

    if let Some(local_mtime) = local_mtime {
        let mut attrs = Metadata::empty();
        attrs.mtime = Some(local_mtime);
        attrs.atime = Some(local_mtime);
        let _ = sftp.set_metadata(remote_path, attrs).await;
    }

    on_event(UploadEvent::FileDone { path: remote_path.to_string() });
    Ok(true)
}

async fn remote_has_same_size_and_mtime(sftp: &SftpSession, remote_path: &str, size: u64, mtime: u32) -> bool {
    match sftp.metadata(remote_path).await {
        Ok(remote_meta) => remote_meta.size == Some(size) && remote_meta.mtime == Some(mtime),
        Err(_) => false,
    }
}

pub async fn upload_path<F, Fut>(
    sftp: &SftpSession,
    local_root: &Path,
    remote_root: &str,
    on_event: &impl Fn(UploadEvent),
    elevate: &F,
) -> Result<(), SshError>
where
    F: Fn(Elevate) -> Fut,
    Fut: std::future::Future<Output = Result<(), String>>,
{
    let mut stack: Vec<(PathBuf, String)> = vec![(local_root.to_path_buf(), remote_root.to_string())];
    let mut tally = Tally::default();

    while let Some((local, remote)) = stack.pop() {
        let meta = match tokio::fs::metadata(&local).await {
            Ok(meta) => meta,
            Err(e) => {
                tally.fail(on_event, remote, e.to_string());
                continue;
            }
        };

        if meta.is_dir() {
            if let Err(message) = ensure_remote_dir(sftp, &remote, elevate).await {
                tally.fail(on_event, remote, message);
                continue;
            }

            let mut entries = match tokio::fs::read_dir(&local).await {
                Ok(entries) => entries,
                Err(e) => {
                    tally.fail(on_event, remote, e.to_string());
                    continue;
                }
            };
            while let Ok(Some(entry)) = entries.next_entry().await {
                let name = entry.file_name().to_string_lossy().into_owned();
                stack.push((entry.path(), join_remote(&remote, &name)));
            }
        } else {
            match upload_file(sftp, &local, &remote, &meta, on_event).await {
                Ok(true) => tally.uploaded += 1,
                Ok(false) => tally.skipped += 1,
                Err(e) if e.is_permission_denied() => {
                    match elevate(Elevate::PutFile { local, remote: remote.clone() }).await {
                        // `Started` went out before the refusal and the retry reports its own progress.
                        Ok(()) => {
                            tally.uploaded += 1;
                            on_event(UploadEvent::FileDone { path: remote });
                        }
                        Err(message) => tally.fail(on_event, remote, message),
                    }
                }
                Err(e) => tally.fail(on_event, remote, e.to_string()),
            }
        }
    }

    on_event(tally.done());
    Ok(())
}

#[derive(Default)]
struct Tally {
    uploaded: u32,
    skipped: u32,
    failed: u32,
}

impl Tally {
    fn fail(&mut self, on_event: &impl Fn(UploadEvent), path: String, message: String) {
        self.failed += 1;
        on_event(UploadEvent::FileError { path, message });
    }

    fn done(self) -> UploadEvent {
        UploadEvent::Done { uploaded: self.uploaded, skipped: self.skipped, failed: self.failed }
    }
}

async fn ensure_remote_dir<F, Fut>(sftp: &SftpSession, remote: &str, elevate: &F) -> Result<(), String>
where
    F: Fn(Elevate) -> Fut,
    Fut: std::future::Future<Output = Result<(), String>>,
{
    let Err(source) = sftp.create_dir(remote).await else {
        return Ok(());
    };
    let refused = SshError::RemoteWrite { path: remote.to_string(), source };
    match sftp.metadata(remote).await {
        Ok(remote_meta) if remote_meta.is_dir() => Ok(()),
        _ if refused.is_permission_denied() => elevate(Elevate::MakeDir { remote: remote.to_string() }).await,
        _ => Err(refused.to_string()),
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct LocalScan {
    pub files: u32,
    pub bytes: u64,
}

// Must walk exactly as `upload_path` does (symlink-following metadata, same skips),
// or the progress bar it feeds stops short of or runs past 100%.
pub async fn scan_local_paths(roots: &[PathBuf]) -> LocalScan {
    let mut stack: Vec<PathBuf> = roots.to_vec();
    let mut scan = LocalScan::default();

    while let Some(local) = stack.pop() {
        let Ok(meta) = tokio::fs::metadata(&local).await else { continue };

        if meta.is_dir() {
            let Ok(mut entries) = tokio::fs::read_dir(&local).await else { continue };
            while let Ok(Some(entry)) = entries.next_entry().await {
                stack.push(entry.path());
            }
        } else {
            scan.files += 1;
            scan.bytes += meta.len();
        }
    }

    scan
}

pub async fn make_dir(sftp: &SftpSession, path: &str) -> Result<(), SshError> {
    sftp.create_dir(path).await.map_err(SshError::Sftp)
}

pub async fn remove(sftp: &SftpSession, path: &str, is_dir: bool) -> Result<(), SshError> {
    if !is_dir {
        return remove_file(sftp, path).await;
    }
    remove_dir_all(sftp, path).await
}

async fn remove_file(sftp: &SftpSession, path: &str) -> Result<(), SshError> {
    sftp.remove_file(path)
        .await
        .map_err(|source| SshError::RemoteDelete { path: path.to_string(), source })
}

// SFTP's RMDIR removes only empty directories, hence files first, then directories in reverse discovery order.
async fn remove_dir_all(sftp: &SftpSession, root: &str) -> Result<(), SshError> {
    let mut dirs = vec![root.to_string()];
    let mut next = 0;

    while next < dirs.len() {
        let dir = dirs[next].clone();
        next += 1;

        for entry in list_dir(sftp, &dir).await? {
            if is_self_or_parent_entry(&entry.name) {
                continue;
            }
            let child = join_remote(&dir, &entry.name);
            if entry.is_dir {
                dirs.push(child);
            } else {
                remove_file(sftp, &child).await?;
            }
        }
    }

    for dir in dirs.into_iter().rev() {
        sftp.remove_dir(&dir).await.map_err(|source| SshError::RemoteDelete { path: dir, source })?;
    }
    Ok(())
}

pub async fn rename(sftp: &SftpSession, from: &str, to: &str) -> Result<(), SshError> {
    sftp.rename(from, to).await.map_err(SshError::Sftp)
}

pub async fn set_mode(sftp: &SftpSession, path: &str, mode: u32) -> Result<(), SshError> {
    let mut attrs = Metadata::empty();
    attrs.permissions = Some(mode & MODE_BITS);
    sftp.set_metadata(path, attrs)
        .await
        .map_err(|source| SshError::RemoteChmod { path: path.to_string(), source })
}

// SFTP v3 sets uid and gid as one attribute, so the caller passes the current value of the unchanged one.
pub async fn set_owner(sftp: &SftpSession, path: &str, uid: u32, gid: u32) -> Result<(), SshError> {
    let mut attrs = Metadata::empty();
    attrs.uid = Some(uid);
    attrs.gid = Some(gid);
    sftp.set_metadata(path, attrs)
        .await
        .map_err(|source| SshError::RemoteChown { path: path.to_string(), source })
}

// Walked in full before anything changes: a chmod dropping execute on a directory would
// lock the walk out of it. Symlinks are skipped because a setstat follows them.
async fn files_then_dirs_deepest_first(sftp: &SftpSession, root: &str) -> Result<Vec<String>, SshError> {
    let mut dirs = vec![root.to_string()];
    let mut files: Vec<String> = Vec::new();
    let mut next = 0;

    while next < dirs.len() {
        let dir = dirs[next].clone();
        next += 1;

        for entry in list_dir(sftp, &dir).await? {
            if is_self_or_parent_entry(&entry.name) || entry.is_symlink {
                continue;
            }
            let child = join_remote(&dir, &entry.name);
            if entry.is_dir {
                dirs.push(child);
            } else {
                files.push(child);
            }
        }
    }

    files.extend(dirs.into_iter().rev());
    Ok(files)
}

pub async fn set_mode_recursive(sftp: &SftpSession, root: &str, mode: u32) -> Result<(), SshError> {
    for path in files_then_dirs_deepest_first(sftp, root).await? {
        set_mode(sftp, &path, mode).await?;
    }
    Ok(())
}

pub async fn set_owner_recursive(sftp: &SftpSession, root: &str, uid: u32, gid: u32) -> Result<(), SshError> {
    for path in files_then_dirs_deepest_first(sftp, root).await? {
        set_owner(sftp, &path, uid, gid).await?;
    }
    Ok(())
}

#[cfg(test)]
mod scan_tests {
    use super::*;

    struct SelfDeletingTempTree(PathBuf);

    impl SelfDeletingTempTree {
        fn new() -> Self {
            let dir = std::env::temp_dir()
                .join(format!("sshmanager-scan-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&dir).unwrap();
            SelfDeletingTempTree(dir)
        }

        fn file(&self, rel: &str, bytes: usize) -> PathBuf {
            let path = self.0.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, vec![b'x'; bytes]).unwrap();
            path
        }
    }

    impl Drop for SelfDeletingTempTree {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[tokio::test]
    async fn counts_every_file_in_the_tree_and_no_directories() {
        let tree = SelfDeletingTempTree::new();
        tree.file("top.bin", 10);
        tree.file("sub/one.bin", 20);
        tree.file("sub/deeper/two.bin", 30);
        std::fs::create_dir_all(tree.0.join("sub/empty")).unwrap();

        let scan = scan_local_paths(std::slice::from_ref(&tree.0)).await;

        assert_eq!(scan.files, 3);
        assert_eq!(scan.bytes, 60);
    }

    #[tokio::test]
    async fn sums_across_every_selected_root() {
        let tree = SelfDeletingTempTree::new();
        let a = tree.file("a.bin", 5);
        let b = tree.file("dir/b.bin", 7);

        let scan = scan_local_paths(&[a, b.parent().unwrap().to_path_buf()]).await;

        assert_eq!(scan.files, 2);
        assert_eq!(scan.bytes, 12);
    }

    #[tokio::test]
    async fn an_empty_selection_is_zero_rather_than_a_panic() {
        assert_eq!(scan_local_paths(&[]).await.files, 0);
    }

    #[tokio::test]
    async fn an_unstattable_root_is_left_out_of_the_total_as_upload_path_fails_it() {
        let tree = SelfDeletingTempTree::new();
        tree.file("real.bin", 4);

        let scan =
            scan_local_paths(&[tree.0.join("real.bin"), tree.0.join("gone.bin")]).await;

        assert_eq!(scan.files, 1);
        assert_eq!(scan.bytes, 4);
    }
}
