use std::fs;

use tauri::State;
use uuid::Uuid;

use crate::secrets::{self, SecretKind};
use crate::state::AppState;
use crate::storage::{ConnectionInput, ConnectionProfile, ConnectionsExportFile, ExportedConnection};

use super::{parse_id, CommandResult};

#[tauri::command]
pub fn list_connections(state: State<'_, AppState>) -> Vec<ConnectionProfile> {
    state.connections.lock().unwrap().list()
}

#[tauri::command]
pub fn save_connection(
    state: State<'_, AppState>,
    id: Option<String>,
    input: ConnectionInput,
) -> CommandResult<ConnectionProfile> {
    let uuid = id.map(|s| parse_id(&s)).transpose()?;
    let previous = uuid.and_then(|uuid| state.connections.lock().unwrap().get(&uuid));

    let saved = state.connections.lock().unwrap().save(uuid, input)?;

    // If the username or auth type changed, the old credential entry no longer
    // matches this profile and would otherwise be orphaned in Credential Manager.
    if let Some(previous) = previous {
        if previous.username != saved.username || previous.auth_type != saved.auth_type {
            let _ = secrets::delete_secret(&saved.id.to_string(), &previous.username, previous.auth_type.into());
        }
    }

    Ok(saved)
}

#[tauri::command]
pub fn delete_connection(state: State<'_, AppState>, id: String) -> CommandResult<()> {
    let uuid = parse_id(&id)?;
    let profile = state.connections.lock().unwrap().get(&uuid);
    if let Some(profile) = profile {
        let _ = secrets::delete_secret(&id, &profile.username, SecretKind::Password);
        let _ = secrets::delete_secret(&id, &profile.username, SecretKind::Passphrase);
    }
    Ok(state.connections.lock().unwrap().delete(&uuid)?)
}

#[tauri::command]
pub fn duplicate_connection(state: State<'_, AppState>, id: String) -> CommandResult<ConnectionProfile> {
    let uuid = parse_id(&id)?;
    let source = state.connections.lock().unwrap().get(&uuid).ok_or("connection not found")?;
    let clone = state.connections.lock().unwrap().duplicate(&uuid)?;

    // Read under the id as the frontend sent it; the clone has the same username and auth type.
    if let Ok(Some(secret)) = secrets::get_secret(&id, &source.username, source.auth_type.into()) {
        let _ = secrets::set_profile_secret(&clone, &secret);
    }

    Ok(clone)
}

#[tauri::command]
pub fn add_favorite_path(
    state: State<'_, AppState>,
    id: String,
    label: String,
    path: String,
) -> CommandResult<ConnectionProfile> {
    let uuid = parse_id(&id)?;
    Ok(state.connections.lock().unwrap().add_favorite_path(&uuid, label, path)?)
}

#[tauri::command]
pub fn remove_favorite_path(
    state: State<'_, AppState>,
    id: String,
    favorite_id: String,
) -> CommandResult<ConnectionProfile> {
    let uuid = parse_id(&id)?;
    let favorite_uuid = parse_id(&favorite_id)?;
    Ok(state.connections.lock().unwrap().remove_favorite_path(&uuid, &favorite_uuid)?)
}

#[tauri::command]
pub fn export_connections(
    state: State<'_, AppState>,
    path: String,
    ids: Option<Vec<String>>,
    include_secrets: bool,
) -> CommandResult<()> {
    let all = state.connections.lock().unwrap().list();
    let profiles: Vec<ConnectionProfile> = match ids {
        Some(ids) => {
            let wanted = ids.iter().map(|s| parse_id(s)).collect::<Result<Vec<_>, _>>()?;
            all.into_iter().filter(|p| wanted.contains(&p.id)).collect()
        }
        None => all,
    };

    let connections = profiles
        .into_iter()
        .map(|profile| {
            let secret = if include_secrets { secrets::profile_secret(&profile).ok().flatten() } else { None };
            ExportedConnection { profile, secret }
        })
        .collect();

    let file = ConnectionsExportFile { version: 1, connections };
    let json = serde_json::to_vec_pretty(&file).map_err(|e| e.to_string())?;
    fs::write(&path, json)?;
    Ok(())
}

#[tauri::command]
pub fn import_connections(state: State<'_, AppState>, path: String) -> CommandResult<Vec<ConnectionProfile>> {
    let raw = fs::read_to_string(&path)?;
    let file: ConnectionsExportFile = serde_json::from_str(&raw).map_err(|e| e.to_string())?;

    let mut imported = Vec::with_capacity(file.connections.len());
    for entry in file.connections {
        // A new connection carrying every exported field (favourite paths included), never used yet.
        let profile = ConnectionProfile { id: Uuid::new_v4(), last_used_at: None, ..entry.profile };
        let saved = state.connections.lock().unwrap().insert(profile)?;
        if let Some(secret) = entry.secret {
            let _ = secrets::set_profile_secret(&saved, &secret);
        }
        imported.push(saved);
    }
    Ok(imported)
}

#[tauri::command]
pub fn save_credential(id: String, username: String, kind: SecretKind, secret: String) -> CommandResult<()> {
    Ok(secrets::set_secret(&id, &username, kind, &secret)?)
}

#[tauri::command]
pub fn has_credential(id: String, username: String, kind: SecretKind) -> CommandResult<bool> {
    Ok(secrets::has_secret(&id, &username, kind))
}
