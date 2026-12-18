//! Provider, credential and model commands. Keys go to `AppState::creds`, never SQLite,
//! and are never returned; `Provider::has_key` reports whether one is set.
//!
//! Each command delegates to a plain function over `&AppState` so it can be unit-tested
//! without a Tauri runtime. The DB mutex is held only for the repo call itself.

use super::conversation::lock_db;
use crate::auth::codex;
use crate::contract::{
    AppError, AppResult, AuthMode, Model, NewProvider, Provider, ProviderPatch, ProviderRecord,
    RemoteModel,
};
use crate::provider::{self, ProviderConfig};
use crate::repo;
use crate::AppState;
use tauri::State;

fn with_key(state: &AppState, rec: ProviderRecord) -> AppResult<Provider> {
    let has_key = match rec.auth_mode {
        AuthMode::ApiKey => state.creds.get(&rec.id)?.is_some(),
        AuthMode::CodexOAuth => {
            state.creds.get(&codex::codex_refresh_key(&rec.id))?.is_some()
                || state.creds.get(&codex::codex_access_key(&rec.id))?.is_some()
        }
    };
    Ok(rec.into_provider(has_key))
}

fn get_record(state: &AppState, id: &str) -> AppResult<ProviderRecord> {
    repo::provider::get(&*lock_db(state)?, id)
}

#[tauri::command]
pub fn provider_list(state: State<'_, AppState>) -> AppResult<Vec<Provider>> {
    list(&state)
}

fn list(state: &AppState) -> AppResult<Vec<Provider>> {
    let records = repo::provider::list(&*lock_db(state)?)?;
    records.into_iter().map(|rec| with_key(state, rec)).collect()
}

#[tauri::command]
pub fn provider_create(state: State<'_, AppState>, input: NewProvider) -> AppResult<Provider> {
    create(&state, input)
}

fn create(state: &AppState, input: NewProvider) -> AppResult<Provider> {
    let key = input.api_key.as_deref().map(str::trim).filter(|k| !k.is_empty()).map(str::to_owned);
    let rec = repo::provider::create(&*lock_db(state)?, &input)?;
    if let Some(key) = key {
        if let Err(e) = state.creds.set(&rec.id, &key) {
            // Do not leave a provider behind that the user believes has a key.
            let _ = repo::provider::delete(&*lock_db(state)?, &rec.id);
            return Err(e);
        }
    }
    with_key(state, rec)
}

#[tauri::command]
pub fn provider_update(state: State<'_, AppState>, id: String, patch: ProviderPatch) -> AppResult<Provider> {
    update(&state, &id, &patch)
}

fn update(state: &AppState, id: &str, patch: &ProviderPatch) -> AppResult<Provider> {
    let rec = repo::provider::update(&*lock_db(state)?, id, patch)?;
    with_key(state, rec)
}

/// Also deletes the stored key.
#[tauri::command]
pub fn provider_delete(state: State<'_, AppState>, id: String) -> AppResult<()> {
    delete(&state, &id)
}

fn delete(state: &AppState, id: &str) -> AppResult<()> {
    repo::provider::delete(&*lock_db(state)?, id)?;
    state.creds.delete(id)?;
    state.creds.delete(&codex::codex_access_key(id))?;
    state.creds.delete(&codex::codex_refresh_key(id))
}

#[tauri::command]
pub fn provider_set_key(state: State<'_, AppState>, id: String, key: String) -> AppResult<Provider> {
    set_key(&state, &id, &key)
}

fn set_key(state: &AppState, id: &str, key: &str) -> AppResult<Provider> {
    let key = key.trim();
    if key.is_empty() {
        return Err(AppError::invalid("API key must not be empty"));
    }
    let rec = get_record(state, id)?;
    state.creds.set(id, key)?;
    Ok(rec.into_provider(true))
}

#[tauri::command]
pub fn provider_clear_key(state: State<'_, AppState>, id: String) -> AppResult<Provider> {
    clear_key(&state, &id)
}

fn clear_key(state: &AppState, id: &str) -> AppResult<Provider> {
    let rec = get_record(state, id)?;
    state.creds.delete(id)?;
    Ok(rec.into_provider(false))
}

/// Queries the provider's list-models endpoint (does not persist anything).
#[tauri::command]
pub async fn provider_fetch_models(state: State<'_, AppState>, id: String) -> AppResult<Vec<RemoteModel>> {
    fetch_models(&state, &id).await
}

/// Builds the adapter config for a provider. A missing key becomes an empty string so
/// keyless endpoints (e.g. local servers) still work; remote APIs answer `Auth`.
fn provider_config(state: &AppState, id: &str) -> AppResult<ProviderConfig> {
    let rec = get_record(state, id)?; // guard dropped here
    let cred_key = match rec.auth_mode {
        AuthMode::ApiKey => rec.id.clone(),
        AuthMode::CodexOAuth => codex::codex_access_key(&rec.id),
    };
    let api_key = state.creds.get(&cred_key)?.unwrap_or_default();
    let account_id = rec.account_meta.and_then(|m| m.account_id);
    Ok(ProviderConfig {
        protocol: rec.protocol,
        base_url: rec.base_url,
        api_key,
        auth_mode: rec.auth_mode,
        account_id,
    })
}

async fn fetch_models(state: &AppState, id: &str) -> AppResult<Vec<RemoteModel>> {
    let cfg = provider_config(state, id)?;
    let adapter = provider::adapter_for(cfg, state.http.clone())?;
    adapter.list_models().await
}

#[tauri::command]
pub fn model_list(state: State<'_, AppState>, provider_id: String) -> AppResult<Vec<Model>> {
    let conn = lock_db(&state)?;
    repo::provider::get(&conn, &provider_id)?;
    repo::model::list_for_provider(&conn, &provider_id)
}

/// `name` defaults to `remote_id`.
#[tauri::command]
pub fn model_add(
    state: State<'_, AppState>,
    provider_id: String,
    remote_id: String,
    name: Option<String>,
) -> AppResult<Model> {
    repo::model::add(&*lock_db(&state)?, &provider_id, &remote_id, name.as_deref().unwrap_or(""))
}

#[tauri::command]
pub fn model_delete(state: State<'_, AppState>, id: String) -> AppResult<()> {
    repo::model::delete(&*lock_db(&state)?, &id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{AuthMode, CredentialStore, ErrorKind, InMemoryCredentialStore, Protocol};
    use std::sync::Arc;

    fn state() -> (AppState, Arc<InMemoryCredentialStore>) {
        let creds = Arc::new(InMemoryCredentialStore::new());
        (AppState::new(repo::test_conn(), creds.clone()), creds)
    }

    #[test]
    fn create_with_key_and_has_key() {
        let (state, creds) = state();
        let mut input = repo::provider::sample("with key");
        input.api_key = Some(" sk-123 ".into());
        let p = create(&state, input).unwrap();
        assert!(p.has_key);
        assert_eq!(creds.get(&p.id).unwrap().as_deref(), Some("sk-123"));

        let q = create(&state, repo::provider::sample("no key")).unwrap();
        assert!(!q.has_key);

        let listed = list(&state).unwrap();
        assert_eq!(listed.iter().map(|p| p.has_key).collect::<Vec<_>>(), vec![true, false]);

        // The key never reaches SQLite.
        let conn = lock_db(&state).unwrap();
        let dump: String = conn
            .query_row("SELECT group_concat(id || name || base_url || coalesce(preset_id, '')) FROM providers", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert!(!dump.contains("sk-123"));
    }

    #[test]
    fn set_and_clear_key() {
        let (state, creds) = state();
        let p = create(&state, repo::provider::sample("p")).unwrap();
        assert!(set_key(&state, &p.id, "sk-1").unwrap().has_key);
        assert_eq!(creds.get(&p.id).unwrap().as_deref(), Some("sk-1"));
        assert!(update(&state, &p.id, &ProviderPatch { name: Some("n".into()), ..Default::default() })
            .unwrap()
            .has_key);
        assert_eq!(set_key(&state, &p.id, "  ").unwrap_err().kind, ErrorKind::Invalid);
        assert_eq!(set_key(&state, "missing", "sk").unwrap_err().kind, ErrorKind::NotFound);
        assert_eq!(creds.get("missing").unwrap(), None);

        assert!(!clear_key(&state, &p.id).unwrap().has_key);
        assert_eq!(creds.get(&p.id).unwrap(), None);
        assert_eq!(clear_key(&state, "missing").unwrap_err().kind, ErrorKind::NotFound);
    }

    #[test]
    fn delete_removes_credential() {
        let (state, creds) = state();
        let p = create(&state, repo::provider::sample("p")).unwrap();
        set_key(&state, &p.id, "sk").unwrap();
        delete(&state, &p.id).unwrap();
        assert_eq!(creds.get(&p.id).unwrap(), None);
        assert!(list(&state).unwrap().is_empty());
        assert_eq!(delete(&state, &p.id).unwrap_err().kind, ErrorKind::NotFound);
    }

    #[test]
    fn provider_config_loads_record_and_key() {
        let (state, _) = state();
        let p = create(&state, repo::provider::sample("p")).unwrap();
        let cfg = provider_config(&state, &p.id).unwrap();
        assert_eq!(
            cfg,
            ProviderConfig {
                protocol: Protocol::OpenAiChat,
                base_url: p.base_url.clone(),
                api_key: String::new(),
                auth_mode: AuthMode::ApiKey,
                account_id: None,
            }
        );
        set_key(&state, &p.id, "sk").unwrap();
        assert_eq!(provider_config(&state, &p.id).unwrap().api_key, "sk");
        assert_eq!(provider_config(&state, "missing").unwrap_err().kind, ErrorKind::NotFound);
    }

    #[tokio::test]
    async fn fetch_models_rejects_unsupported_protocol() {
        let (state, _) = state();
        let mut input = repo::provider::sample("g");
        input.protocol = Protocol::Gemini;
        let p = create(&state, input).unwrap();
        assert_eq!(fetch_models(&state, &p.id).await.unwrap_err().kind, ErrorKind::Invalid);
        assert_eq!(fetch_models(&state, "missing").await.unwrap_err().kind, ErrorKind::NotFound);
    }
}
