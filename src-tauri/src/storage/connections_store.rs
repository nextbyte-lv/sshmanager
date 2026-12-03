use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    #[error("connection not found")]
    NotFound,
    #[error("failed to read connections file: {0}")]
    Io(#[from] std::io::Error),
    #[error("failed to parse connections file: {0}")]
    Json(#[from] serde_json::Error),
    #[error("connections file {0}")]
    SaveBlocked(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthType {
    Password,
    Key,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FavoritePath {
    pub id: Uuid,
    pub label: String,
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConnectionProfile {
    pub id: Uuid,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub auth_type: AuthType,
    #[serde(default)]
    pub key_path: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub last_used_at: Option<i64>,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub favorite_paths: Vec<FavoritePath>,
    /// The user owns this server and wants the app to offer to upgrade it.
    #[serde(default)]
    pub manage_updates: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportedConnection {
    #[serde(flatten)]
    pub profile: ConnectionProfile,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ConnectionsExportFile {
    pub version: u32,
    pub connections: Vec<ExportedConnection>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ConnectionInput {
    pub name: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub auth_type: AuthType,
    #[serde(default)]
    pub key_path: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub manage_updates: bool,
}

impl ConnectionProfile {
    /// A fresh profile from editor input: never used, no favourite paths.
    pub fn new(id: Uuid, input: ConnectionInput) -> Self {
        Self {
            id,
            name: input.name,
            host: input.host,
            port: input.port,
            username: input.username,
            auth_type: input.auth_type,
            key_path: input.key_path,
            tags: input.tags,
            last_used_at: None,
            color: input.color,
            favorite_paths: Vec::new(),
            manage_updates: input.manage_updates,
        }
    }

    /// Overwrites the editable fields; `id`, `last_used_at` and `favorite_paths` are kept.
    pub fn apply(&mut self, input: ConnectionInput) {
        self.name = input.name;
        self.host = input.host;
        self.port = input.port;
        self.username = input.username;
        self.auth_type = input.auth_type;
        self.key_path = input.key_path;
        self.tags = input.tags;
        self.color = input.color;
        self.manage_updates = input.manage_updates;
    }
}

pub struct ConnectionsStore {
    path: PathBuf,
    profiles: Vec<ConnectionProfile>,
    // Set when the file on disk could neither be loaded nor moved aside: saving
    // would destroy it, so every save fails with this reason instead.
    save_blocked: Option<String>,
}

impl ConnectionsStore {
    /// Loads the store. A missing file is an empty list. A file that exists but
    /// cannot be read or parsed is *moved aside* (`connections.json.corrupt-<unix
    /// secs>`) before starting empty, so the next save cannot overwrite the only
    /// copy of the user's connections. If even the move fails, saving is refused
    /// for the rest of the run rather than clobbering the file.
    pub fn load(path: PathBuf) -> Self {
        let unusable = match fs::read_to_string(&path) {
            Ok(raw) => match serde_json::from_str(&raw) {
                Ok(profiles) => return Self { path, profiles, save_blocked: None },
                Err(err) => format!("cannot be parsed: {err}"),
            },
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Self { path, profiles: Vec::new(), save_blocked: None };
            }
            Err(err) => format!("cannot be read: {err}"),
        };

        let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let mut backup = path.clone().into_os_string();
        backup.push(format!(".corrupt-{secs}"));
        let backup = PathBuf::from(backup);
        let save_blocked = match fs::rename(&path, &backup) {
            Ok(()) => {
                eprintln!("{} {unusable}; moved it to {} and started empty", path.display(), backup.display());
                None
            }
            Err(err) => {
                eprintln!("{} {unusable}, and moving it aside failed ({err}); saving is disabled", path.display());
                Some(format!("{unusable}; refusing to overwrite it"))
            }
        };
        Self { path, profiles: Vec::new(), save_blocked }
    }

    // Written to a sibling temp file and renamed over the original, so a crash or
    // a full disk mid-write leaves the previous file intact instead of a truncated one.
    fn persist(&self) -> Result<(), StorageError> {
        if let Some(reason) = &self.save_blocked {
            return Err(StorageError::SaveBlocked(reason.clone()));
        }
        let json = serde_json::to_vec_pretty(&self.profiles)?;
        let mut temp = self.path.clone().into_os_string();
        temp.push(".tmp");
        let temp = PathBuf::from(temp);
        fs::write(&temp, json)?;
        fs::rename(&temp, &self.path)?;
        Ok(())
    }

    pub fn list(&self) -> Vec<ConnectionProfile> {
        self.profiles.clone()
    }

    pub fn get(&self, id: &Uuid) -> Option<ConnectionProfile> {
        self.profiles.iter().find(|p| &p.id == id).cloned()
    }

    /// Finds the profile, applies `f`, persists, and returns the updated profile.
    pub fn update(
        &mut self,
        id: &Uuid,
        f: impl FnOnce(&mut ConnectionProfile),
    ) -> Result<ConnectionProfile, StorageError> {
        let profile = self.profiles.iter_mut().find(|p| &p.id == id).ok_or(StorageError::NotFound)?;
        f(profile);
        let updated = profile.clone();
        self.persist()?;
        Ok(updated)
    }

    /// Appends a fully built profile (its id must be new) and persists.
    pub fn insert(&mut self, profile: ConnectionProfile) -> Result<ConnectionProfile, StorageError> {
        self.profiles.push(profile.clone());
        self.persist()?;
        Ok(profile)
    }

    pub fn save(&mut self, id: Option<Uuid>, input: ConnectionInput) -> Result<ConnectionProfile, StorageError> {
        match id {
            Some(id) => self.update(&id, |existing| existing.apply(input)),
            None => self.insert(ConnectionProfile::new(Uuid::new_v4(), input)),
        }
    }

    pub fn delete(&mut self, id: &Uuid) -> Result<(), StorageError> {
        let len_before = self.profiles.len();
        self.profiles.retain(|p| &p.id != id);
        if self.profiles.len() == len_before {
            return Err(StorageError::NotFound);
        }
        self.persist()
    }

    pub fn duplicate(&mut self, id: &Uuid) -> Result<ConnectionProfile, StorageError> {
        let source = self.get(id).ok_or(StorageError::NotFound)?;
        let clone = ConnectionProfile {
            id: Uuid::new_v4(),
            name: format!("{} (copy)", source.name),
            last_used_at: None,
            ..source
        };
        self.insert(clone)
    }

    pub fn touch_last_used(&mut self, id: &Uuid) {
        if let Some(profile) = self.profiles.iter_mut().find(|p| &p.id == id) {
            let now_ms = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0);
            profile.last_used_at = Some(now_ms);
            let _ = self.persist();
        }
    }

    pub fn add_favorite_path(&mut self, id: &Uuid, label: String, path: String) -> Result<ConnectionProfile, StorageError> {
        self.update(id, |profile| profile.favorite_paths.push(FavoritePath { id: Uuid::new_v4(), label, path }))
    }

    pub fn remove_favorite_path(&mut self, id: &Uuid, favorite_id: &Uuid) -> Result<ConnectionProfile, StorageError> {
        self.update(id, |profile| profile.favorite_paths.retain(|f| &f.id != favorite_id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sshmanager-store-test-{}", Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn input(name: &str) -> ConnectionInput {
        serde_json::from_value(serde_json::json!({
            "name": name, "host": "h", "port": 22, "username": "u", "auth_type": "password"
        }))
        .unwrap()
    }

    // A corrupt file used to load as an empty list, and the next save overwrote it:
    // every saved connection silently gone.
    #[test]
    fn a_corrupt_file_is_moved_aside_not_overwritten() {
        let dir = scratch_dir();
        let path = dir.join("connections.json");
        fs::write(&path, "{ not json").unwrap();

        let mut store = ConnectionsStore::load(path.clone());
        assert!(store.list().is_empty());
        store.save(None, input("new")).unwrap();

        let backups: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|n| n.starts_with("connections.json.corrupt-"))
            .collect();
        assert_eq!(backups.len(), 1);
        assert_eq!(fs::read_to_string(dir.join(&backups[0])).unwrap(), "{ not json");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn saves_round_trip_and_leave_no_temp_file() {
        let dir = scratch_dir();
        let path = dir.join("connections.json");
        let mut store = ConnectionsStore::load(path.clone());
        let saved = store.save(None, input("a")).unwrap();

        let reloaded = ConnectionsStore::load(path);
        assert_eq!(reloaded.get(&saved.id).unwrap().name, "a");
        assert!(!dir.join("connections.json.tmp").exists());
        fs::remove_dir_all(&dir).unwrap();
    }
}
