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
}

impl ConnectionsStore {
    pub fn load(path: PathBuf) -> Self {
        let profiles = match fs::read_to_string(&path) {
            Ok(raw) => serde_json::from_str(&raw).unwrap_or_else(|err| {
                eprintln!("connections.json is corrupt, starting with an empty list: {err}");
                Vec::new()
            }),
            Err(_) => Vec::new(),
        };
        Self { path, profiles }
    }

    fn persist(&self) -> Result<(), StorageError> {
        let json = serde_json::to_vec_pretty(&self.profiles)?;
        fs::write(&self.path, json)?;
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
