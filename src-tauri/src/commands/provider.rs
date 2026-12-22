//! Provider, credential and model commands. Keys go to `AppState::creds`, never SQLite,
//! and are never returned; `Provider::has_key` reports whether one is set.
//!
//! Each command delegates to a plain function over `&AppState` so it can be unit-tested
//! without a Tauri runtime. The DB mutex is held only for the repo call itself.

use super::conversation::lock_db;
use crate::auth::codex;
use crate::contract::{
    AppError, AppResult, AuthMode, CapabilityCatalogStatus, Model, ModelCapabilities,
    ModelProbeResult, ModelSyncStatus, NewProvider, Provider, ProviderPatch, ProviderRecord,
    RemoteModel, ThinkingSetting,
};
use crate::provider::{self, ProviderConfig};
use crate::repo;
use crate::AppState;
use tauri::State;

fn with_key(state: &AppState, rec: ProviderRecord) -> AppResult<Provider> {
    let has_key = match rec.auth_mode {
        AuthMode::ApiKey => state.creds.get(&rec.id)?.is_some(),
        AuthMode::CodexOAuth => {
            state
                .creds
                .get(&codex::codex_refresh_key(&rec.id))?
                .is_some()
                || state
                    .creds
                    .get(&codex::codex_access_key(&rec.id))?
                    .is_some()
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
    records
        .into_iter()
        .map(|rec| with_key(state, rec))
        .collect()
}

#[tauri::command]
pub fn provider_create(state: State<'_, AppState>, input: NewProvider) -> AppResult<Provider> {
    create(&state, input)
}

fn create(state: &AppState, input: NewProvider) -> AppResult<Provider> {
    let key = input
        .api_key
        .as_deref()
        .map(str::trim)
        .filter(|k| !k.is_empty())
        .map(str::to_owned);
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
pub fn provider_update(
    state: State<'_, AppState>,
    id: String,
    patch: ProviderPatch,
) -> AppResult<Provider> {
    update(&state, &id, &patch)
}

fn update(state: &AppState, id: &str, patch: &ProviderPatch) -> AppResult<Provider> {
    let rec = repo::provider::update(&*lock_db(state)?, id, patch)?;
    with_key(state, rec)
}

/// Also deletes the stored key and invalidates cached metadata.
#[tauri::command]
pub fn provider_delete(state: State<'_, AppState>, id: String) -> AppResult<()> {
    delete(&state, &id)
}

fn delete(state: &AppState, id: &str) -> AppResult<()> {
    {
        let conn = lock_db(state)?;
        // One SQLite transaction covers the provider row delete (FK cascade to models),
        // the dangling conversation-level selection cleanup, and the global default-model
        // preference cleanup. A failure anywhere rolls the whole DB write back instead of
        // leaving a half-deleted provider with stale references.
        let tx = conn.unchecked_transaction()?;
        // Capture the provider's model ids before the FK cascade so a dangling
        // default-model reference owned by this provider can be dropped.
        let owned_model_ids = repo::model::list_for_provider(&tx, id)?
            .into_iter()
            .map(|model| model.id)
            .collect::<Vec<_>>();
        repo::provider::delete(&tx, id)?;
        let _ = provider::capabilities::clear_metadata_for_provider(
            &tx,
            &state.model_meta_cache,
            id,
        );
        // Drop dangling conversation-level selections that pointed at models owned by
        // this provider. The global default preference is cleared separately below.
        if !owned_model_ids.is_empty() {
            let placeholders = owned_model_ids.iter().map(|_| "?").collect::<Vec<_>>().join(",");
            tx.execute(
                &format!(
                    "UPDATE conversations SET preferred_model_id = NULL \
                     WHERE preferred_model_id IN ({placeholders})"
                ),
                rusqlite::params_from_iter(&owned_model_ids),
            )?;
        }
        if let Some(default_model_id) = repo::settings::get(&tx, repo::settings::KEY_DEFAULT_MODEL_ID)? {
            if owned_model_ids.contains(&default_model_id) {
                repo::settings::delete(&tx, repo::settings::KEY_DEFAULT_MODEL_ID)?;
            }
        }
        let _ = repo::fetch::remove_steps_for_model_provider(&tx, id);
        tx.commit()?;
    }
    state.creds.delete(id)?;
    state.creds.delete(&codex::codex_access_key(id))?;
    state.creds.delete(&codex::codex_refresh_key(id))
}

#[tauri::command]
pub fn provider_set_key(
    state: State<'_, AppState>,
    id: String,
    key: String,
) -> AppResult<Provider> {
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
pub async fn provider_fetch_models(
    state: State<'_, AppState>,
    id: String,
) -> AppResult<Vec<RemoteModel>> {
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

/// Returns the latest remote model sync status for a provider without making any network call.
#[tauri::command]
pub fn provider_sync_status(state: State<'_, AppState>, id: String) -> AppResult<ModelSyncStatus> {
    sync_status(&state, &id)
}

fn sync_status(state: &AppState, id: &str) -> AppResult<ModelSyncStatus> {
    let conn = lock_db(state)?;
    let rec = repo::provider::get(&conn, id)?;
    provider::capabilities::get_sync_status(&conn, &state.model_meta_cache, &rec)
}

async fn fetch_models(state: &AppState, id: &str) -> AppResult<Vec<RemoteModel>> {
    let rec = get_record(state, id)?;
    let fetch_result = if rec.auth_mode == AuthMode::CodexOAuth {
        let oauth_cfg = codex::CodexOAuthConfig::default();
        let (token, account_id) =
            codex::ensure_valid_codex_token(state, &oauth_cfg, id, false).await?;
        let cfg = ProviderConfig {
            protocol: rec.protocol,
            base_url: rec.base_url.clone(),
            api_key: token,
            auth_mode: rec.auth_mode,
            account_id,
        };
        let adapter = provider::adapter_for(cfg, state.http.clone())?;
        match adapter.list_models().await {
            Ok(models) => Ok(models),
            Err(e) if e.kind == crate::contract::ErrorKind::Auth => {
                let (fresh_token, fresh_acct) =
                    codex::ensure_valid_codex_token(state, &oauth_cfg, id, true).await?;
                let retry_cfg = ProviderConfig {
                    protocol: rec.protocol,
                    base_url: rec.base_url.clone(),
                    api_key: fresh_token,
                    auth_mode: rec.auth_mode,
                    account_id: fresh_acct,
                };
                let retry_adapter = provider::adapter_for(retry_cfg, state.http.clone())?;
                retry_adapter.list_models().await
            }
            Err(e) => Err(e),
        }
    } else {
        let cfg = provider_config(state, id)?;
        let adapter = provider::adapter_for(cfg, state.http.clone())?;
        adapter.list_models().await
    };

    // Re-read provider record so account_meta reflects any token refresh that just happened.
    let latest_rec = get_record(state, id)?;
    let now = repo::now_ms();
    match fetch_result {
        Ok(models) => {
            let conn = lock_db(state)?;
            provider::capabilities::store_remote_metadata(
                &conn,
                &state.model_meta_cache,
                &latest_rec,
                &models,
                now,
            )?;
            Ok(models)
        }
        Err(err) => {
            if let Ok(conn) = lock_db(state) {
                let _ = provider::capabilities::record_sync_failure(
                    &conn,
                    &state.model_meta_cache,
                    &latest_rec,
                    now,
                    &err.message,
                );
            }
            Err(err)
        }
    }
}

#[tauri::command]
pub fn model_list(state: State<'_, AppState>, provider_id: String) -> AppResult<Vec<Model>> {
    model_list_impl(&state, &provider_id)
}

fn model_list_impl(state: &AppState, provider_id: &str) -> AppResult<Vec<Model>> {
    let conn = lock_db(state)?;
    repo::provider::get(&conn, provider_id)?;
    repo::model::list_for_provider(&conn, provider_id)
}

fn model_add_impl(
    state: &AppState,
    provider_id: &str,
    remote_id: &str,
    name: Option<&str>,
) -> AppResult<Model> {
    repo::model::add(
        &*lock_db(state)?,
        provider_id,
        remote_id,
        name.unwrap_or(""),
    )
}

/// `name` defaults to `remote_id`.
#[tauri::command]
pub fn model_add(
    state: State<'_, AppState>,
    provider_id: String,
    remote_id: String,
    name: Option<String>,
) -> AppResult<Model> {
    model_add_impl(&state, &provider_id, &remote_id, name.as_deref())
}

#[tauri::command]
pub fn model_delete(state: State<'_, AppState>, id: String) -> AppResult<()> {
    delete_model(&state, &id)
}

fn delete_model(state: &AppState, id: &str) -> AppResult<()> {
    let conn = lock_db(state)?;
    repo::model::delete(&conn, id)?;
    Ok(())
}

#[tauri::command]
pub fn model_capabilities(
    state: State<'_, AppState>,
    model_id: String,
) -> AppResult<ModelCapabilities> {
    capabilities_for(&state, &model_id)
}

fn capabilities_for(state: &AppState, model_id: &str) -> AppResult<ModelCapabilities> {
    let conn = lock_db(state)?;
    provider::capabilities::for_model_with_caches(&conn, &state.model_meta_cache, model_id)
}

fn catalog_status_impl(state: &AppState) -> AppResult<CapabilityCatalogStatus> {
    let conn = lock_db(state)?;
    provider::catalog::catalog_status(&conn, provider::catalog::CATALOG_SOURCE_MODELS_DEV)
}

#[tauri::command]
pub fn capability_catalog_status(
    state: State<'_, AppState>,
) -> AppResult<CapabilityCatalogStatus> {
    catalog_status_impl(&state)
}

fn sync_catalog_entries(
    state: &AppState,
    entries: &[provider::catalog::CatalogModelEntry],
) -> AppResult<CapabilityCatalogStatus> {
    let conn = lock_db(state)?;
    provider::catalog::replace_catalog(
        &conn,
        provider::catalog::CATALOG_SOURCE_MODELS_DEV,
        entries,
    )?;
    provider::catalog::catalog_status(&conn, provider::catalog::CATALOG_SOURCE_MODELS_DEV)
}

#[tauri::command]
pub async fn capability_catalog_sync(
    state: State<'_, AppState>,
) -> AppResult<CapabilityCatalogStatus> {
    let entries = provider::catalog::fetch_models_dev(&state.http).await?;
    sync_catalog_entries(&state, &entries)
}

#[tauri::command]
pub async fn model_probe(
    state: State<'_, AppState>,
    model_id: String,
    thinking: Option<ThinkingSetting>,
) -> AppResult<ModelProbeResult> {
    probe_model(&state, &model_id, thinking).await
}

async fn probe_model(
    state: &AppState,
    model_id: &str,
    thinking: Option<ThinkingSetting>,
) -> AppResult<ModelProbeResult> {
    let (target, adapter) = {
        let conn = lock_db(state)?;
        let model = repo::model::get(&conn, model_id)?;
        let provider_record = repo::provider::get(&conn, &model.provider_id)?;
        if provider_record.auth_mode == AuthMode::CodexOAuth {
            return Err(AppError::invalid(
                "capability probes are not run on ChatGPT / Codex OAuth subscriptions",
            ));
        }
        crate::provider::capabilities::validate_thinking_with_caches(
            &conn,
            &state.model_meta_cache,
            model_id,
            thinking.as_ref(),
        )?;
        let target = crate::runtime::resolve_target(&conn, &*state.creds, model_id)?;
        let adapter = provider::adapter_for(target.config.clone(), state.http.clone())?;
        (target, adapter)
    };

    let request = crate::provider::ChatRequest {
        model: target.model.remote_id,
        system: Some(
            "Compatibility check: answer only with the word OK. Do not expose reasoning.".into(),
        ),
        messages: vec![crate::provider::ChatMessage {
            role: crate::contract::MessageRole::User,
            content: "Synthetic compatibility probe. Reply exactly: OK".into(),
            tool_calls: Vec::new(),
            tool_call_id: None,
            tool_call_name: None,
            images: Vec::new(),
        }],
        tools: Vec::new(),
        temperature: None,
        max_tokens: None,
        thinking,
        reasoning_summary: crate::contract::ReasoningSummaryMode::Off,
    };
    let started = std::time::Instant::now();
    let check = async {
        let stream = adapter
            .stream(request, tokio_util::sync::CancellationToken::new())
            .await?;
        consume_probe_stream(stream).await
    };
    let response_text_observed = tokio::time::timeout(std::time::Duration::from_secs(20), check)
        .await
        .map_err(|_| {
            AppError::new(
                crate::contract::ErrorKind::Network,
                "capability probe timed out",
            )
        })??;
    Ok(ModelProbeResult {
        request_accepted: true,
        response_text_observed,
        duration_ms: started.elapsed().as_millis().min(u64::MAX as u128) as u64,
        note: "只使用合成消息。流式文本输出成功仅说明基础对话连通，不证明可选参数或工具调用已支持。".into(),
    })
}

async fn consume_probe_stream(
    mut stream: futures_util::stream::BoxStream<
        'static,
        AppResult<crate::provider::StreamChunk>,
    >,
) -> AppResult<bool> {
    let mut response_text_observed = false;
    let mut output_bytes = 0usize;
    while let Some(chunk) = futures_util::StreamExt::next(&mut stream).await {
        match chunk? {
            crate::provider::StreamChunk::Delta(text) => {
                response_text_observed |= !text.trim().is_empty();
                output_bytes = output_bytes.saturating_add(text.len());
                if output_bytes > 4096 {
                    return Err(AppError::new(
                        crate::contract::ErrorKind::Provider,
                        "capability probe response exceeded 4 KiB",
                    ));
                }
            }
            crate::provider::StreamChunk::ReasoningDelta(_)
            | crate::provider::StreamChunk::ToolCallStart { .. }
            | crate::provider::StreamChunk::Usage(_) => {}
            crate::provider::StreamChunk::ToolCall(_) => {
                return Err(AppError::new(
                    crate::contract::ErrorKind::Provider,
                    "tool-free capability probe unexpectedly returned a tool call",
                ));
            }
            crate::provider::StreamChunk::TurnComplete(_) => {}
        }
    }
    Ok(response_text_observed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{
        AuthMode, CredentialStore, ErrorKind, InMemoryCredentialStore, Protocol,
    };
    use axum::extract::State as AxumState;
    use axum::http::header::CONTENT_TYPE;
    use axum::http::StatusCode;
    use axum::response::IntoResponse;
    use axum::routing::post;
    use axum::{Json, Router};
    use serde_json::Value;
    use std::sync::{Arc, Mutex};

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
        assert_eq!(
            listed.iter().map(|p| p.has_key).collect::<Vec<_>>(),
            vec![true, false]
        );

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
        assert!(
            update(
                &state,
                &p.id,
                &ProviderPatch {
                    name: Some("n".into()),
                    ..Default::default()
                }
            )
            .unwrap()
            .has_key
        );
        assert_eq!(
            set_key(&state, &p.id, "  ").unwrap_err().kind,
            ErrorKind::Invalid
        );
        assert_eq!(
            set_key(&state, "missing", "sk").unwrap_err().kind,
            ErrorKind::NotFound
        );
        assert_eq!(creds.get("missing").unwrap(), None);

        assert!(!clear_key(&state, &p.id).unwrap().has_key);
        assert_eq!(creds.get(&p.id).unwrap(), None);
        assert_eq!(
            clear_key(&state, "missing").unwrap_err().kind,
            ErrorKind::NotFound
        );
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
    fn deleting_provider_clears_default_model_owned_by_it() {
        let (state, _) = state();
        let conn = lock_db(&state).unwrap();
        let provider_a = repo::provider::create(&conn, &repo::provider::sample("A")).unwrap();
        let provider_b = repo::provider::create(&conn, &repo::provider::sample("B")).unwrap();
        let model_a = repo::model::add(&conn, &provider_a.id, "gpt-a", "Model A").unwrap();
        let model_b = repo::model::add(&conn, &provider_b.id, "gpt-b", "Model B").unwrap();
        repo::settings::set(&conn, repo::settings::KEY_DEFAULT_MODEL_ID, &model_a.id).unwrap();
        drop(conn);

        delete(&state, &provider_a.id).unwrap();
        // Default referenced a model owned by the deleted provider, so it must be cleared.
        let conn = lock_db(&state).unwrap();
        assert_eq!(
            repo::settings::get(&conn, repo::settings::KEY_DEFAULT_MODEL_ID).unwrap(),
            None
        );

        // A provider that still owns the default model keeps its reference when another
        // provider is removed.
        repo::settings::set(&conn, repo::settings::KEY_DEFAULT_MODEL_ID, &model_b.id).unwrap();
        drop(conn);
        delete(&state, &provider_b.id).unwrap();
        let conn = lock_db(&state).unwrap();
        assert_eq!(
            repo::settings::get(&conn, repo::settings::KEY_DEFAULT_MODEL_ID).unwrap(),
            None
        );
    }

    #[test]
    fn deleting_provider_clears_conversation_preferred_model_owned_by_it() {
        let (state, _) = state();
        let conn = lock_db(&state).unwrap();
        let provider_a = repo::provider::create(&conn, &repo::provider::sample("A")).unwrap();
        let provider_b = repo::provider::create(&conn, &repo::provider::sample("B")).unwrap();
        let model_a = repo::model::add(&conn, &provider_a.id, "gpt-a", "Model A").unwrap();
        let model_b = repo::model::add(&conn, &provider_b.id, "gpt-b", "Model B").unwrap();

        let conv_a = repo::conversation::create(&conn, "conv A").unwrap();
        conn.execute(
            "UPDATE conversations SET preferred_model_id = ?1 WHERE id = ?2",
            rusqlite::params![model_a.id, conv_a.id],
        )
        .unwrap();
        let conv_b = repo::conversation::create(&conn, "conv B").unwrap();
        conn.execute(
            "UPDATE conversations SET preferred_model_id = ?1 WHERE id = ?2",
            rusqlite::params![model_b.id, conv_b.id],
        )
        .unwrap();
        drop(conn);

        // Deleting provider A only clears conversations that pointed at A's model.
        delete(&state, &provider_a.id).unwrap();
        let conn = lock_db(&state).unwrap();
        let after_a = repo::conversation::get(&conn, &conv_a.id).unwrap();
        let after_b = repo::conversation::get(&conn, &conv_b.id).unwrap();
        assert_eq!(after_a.preferred_model_id, None);
        assert_eq!(after_b.preferred_model_id, Some(model_b.id));

        // Deleting the other provider clears its own selection without touching the
        // already-cleared conversation.
        drop(conn);
        delete(&state, &provider_b.id).unwrap();
        let conn = lock_db(&state).unwrap();
        let after_b2 = repo::conversation::get(&conn, &conv_b.id).unwrap();
        let after_a2 = repo::conversation::get(&conn, &conv_a.id).unwrap();
        assert_eq!(after_b2.preferred_model_id, None);
        assert_eq!(after_a2.preferred_model_id, None);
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
        assert_eq!(
            provider_config(&state, "missing").unwrap_err().kind,
            ErrorKind::NotFound
        );
    }

    #[tokio::test]
    async fn fetch_models_validates_provider_before_network_access() {
        let (state, _) = state();
        assert_eq!(
            fetch_models(&state, "missing").await.unwrap_err().kind,
            ErrorKind::NotFound
        );
        let mut input = repo::provider::sample("Gemini");
        input.protocol = Protocol::Gemini;
        let provider = create(&state, input).unwrap();
        assert_eq!(provider.protocol, Protocol::Gemini);
    }

    async fn probe_ok(
        AxumState(captured): AxumState<Arc<Mutex<Option<Value>>>>,
        Json(body): Json<Value>,
    ) -> impl IntoResponse {
        *captured.lock().unwrap() = Some(body);
        (
            [(CONTENT_TYPE, "text/event-stream")],
            "data: {\"choices\":[{\"delta\":{\"content\":\"OK\"}}]}\n\ndata: [DONE]\n\n",
        )
    }

    #[tokio::test]
    async fn model_probe_uses_synthetic_request_against_local_mock() {
        let captured = Arc::new(Mutex::new(None));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let app = Router::new()
            .route("/v1/chat/completions", post(probe_ok))
            .with_state(captured.clone());
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let (state, _) = state();
        let mut input = repo::provider::sample("Local probe");
        input.base_url = format!("http://{address}/v1");
        input.api_key = Some("probe-secret".into());
        let provider = create(&state, input).unwrap();
        let model = repo::model::add(
            &*lock_db(&state).unwrap(),
            &provider.id,
            "synthetic-model",
            "Synthetic model",
        )
        .unwrap();

        let result = probe_model(&state, &model.id, None).await.unwrap();
        assert!(result.request_accepted);
        assert!(result.response_text_observed);
        assert!(result.duration_ms < 20_000);

        let request = captured.lock().unwrap().take().unwrap();
        assert_eq!(request["model"], "synthetic-model");
        assert!(request["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|message| {
                message["content"]
                    .as_str()
                    .is_some_and(|content| content.contains("Synthetic compatibility probe"))
            }));
        server.abort();
    }

    #[tokio::test]
    async fn codex_oauth_text_probe_remains_blocked_without_network_call() {
        let (state, _) = state();
        let oauth_provider = create(
            &state,
            NewProvider {
                name: "Codex".into(),
                protocol: Protocol::OpenAiResponses,
                base_url: "https://custom-proxy.example/backend-api/codex".into(),
                preset_id: Some("openai-codex".into()),
                api_key: None,
                auth_mode: Some(AuthMode::CodexOAuth),
            },
        )
        .unwrap();
        let oauth_model = repo::model::add(
            &*lock_db(&state).unwrap(),
            &oauth_provider.id,
            "gpt-5.4",
            "GPT-5.4",
        )
        .unwrap();
        assert_eq!(
            probe_model(&state, &oauth_model.id, None).await.unwrap_err().kind,
            ErrorKind::Invalid
        );
    }

    // ------------------------------------------------------------ Codex OAuth & Unknown-model E2E behavior tests

    fn fake_jwt(payload: Value) -> String {
        use base64::engine::general_purpose::URL_SAFE_NO_PAD;
        use base64::Engine;
        let h = URL_SAFE_NO_PAD.encode(br#"{"alg":"none","typ":"JWT"}"#);
        let b = URL_SAFE_NO_PAD.encode(payload.to_string().as_bytes());
        format!("{h}.{b}.sig")
    }

    fn extract_responses_round2_output(body: &Value) -> Option<(String, String)> {
        let items = body["input"].as_array()?;
        for item in items {
            if item["type"] == "function_call_output" {
                let call_id = item["call_id"].as_str().unwrap_or("").to_owned();
                let output = item["output"].as_str().unwrap_or("").to_owned();
                return Some((call_id, output));
            }
        }
        None
    }

    #[derive(Clone, Default)]
    struct CodexProbeMock {
        model_requests: Arc<Mutex<Vec<(axum::http::HeaderMap, Value)>>>,
        token_requests: Arc<std::sync::atomic::AtomicUsize>,
        scenario: Arc<Mutex<String>>,
        next_account_id: Arc<Mutex<Option<String>>>,
    }

    async fn spawn_codex_mock() -> (String, CodexProbeMock, tokio::task::JoinHandle<()>) {
        use axum::http::StatusCode;
        use axum::response::Response;
        use std::sync::atomic::Ordering;

        let mock = CodexProbeMock::default();
        *mock.scenario.lock().unwrap() = "ok".into();
        *mock.next_account_id.lock().unwrap() = Some("acct_codex_1".into());

        let app = Router::new()
            .route(
                "/oauth/token",
                post(|AxumState(m): AxumState<CodexProbeMock>| async move {
                    let n = m.token_requests.fetch_add(1, Ordering::SeqCst) + 1;
                    let acct = m.next_account_id.lock().unwrap().clone();
                    let mut auth_obj = serde_json::json!({ "chatgpt_plan_type": "plus" });
                    if let Some(id) = acct {
                        auth_obj["chatgpt_account_id"] = Value::String(id);
                    }
                    let id_tok = fake_jwt(serde_json::json!({
                        "email": "codex@example.com",
                        "https://api.openai.com/auth": auth_obj,
                    }));
                    Response::builder()
                        .status(StatusCode::OK)
                        .header(CONTENT_TYPE, "application/json")
                        .body(axum::body::Body::from(
                            serde_json::json!({
                                "access_token": format!("rotated-access-{n}"),
                                "refresh_token": format!("rotated-refresh-{n}"),
                                "id_token": id_tok,
                                "expires_in": 3600
                            })
                            .to_string(),
                        ))
                        .unwrap()
                }),
            )
            .route(
                "/codex/responses",
                post(|AxumState(m): AxumState<CodexProbeMock>, headers: axum::http::HeaderMap, Json(body): Json<Value>| async move {
                    let scenario = m.scenario.lock().unwrap().clone();
                    m.model_requests.lock().unwrap().push((headers, body.clone()));
                    let round2_out = extract_responses_round2_output(&body);

                    if scenario == "auth_401" {
                        return Response::builder()
                            .status(StatusCode::UNAUTHORIZED)
                            .header(CONTENT_TYPE, "application/json")
                            .body(axum::body::Body::from(r#"{"error":{"message":"expired token"}}"#))
                            .unwrap();
                    }
                    if scenario == "rate_limit_429" {
                        return Response::builder()
                            .status(StatusCode::TOO_MANY_REQUESTS)
                            .header(CONTENT_TYPE, "application/json")
                            .body(axum::body::Body::from(r#"{"error":{"message":"rate limit hit"}}"#))
                            .unwrap();
                    }
                    if scenario == "slow" {
                        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                        return Response::builder()
                            .status(StatusCode::OK)
                            .header(CONTENT_TYPE, "text/event-stream")
                            .body(axum::body::Body::from("data: [DONE]\n\n"))
                            .unwrap();
                    }
                    if scenario == "delayed_ok" {
                        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                    }

                    // Artifact creation & update E2E scenarios for real chat turns
                    if scenario == "artifact_create_v1" {
                        if let Some((_, tool_out)) = round2_out {
                            let sse = format!(
                                "event: response.output_text.delta\ndata: {}\n\nevent: response.completed\ndata: {{\"type\":\"response.completed\",\"response\":{{\"output\":[],\"usage\":{{\"input_tokens\":20,\"output_tokens\":8}}}}}}\n\n",
                                serde_json::json!({"type": "response.output_text.delta", "delta": format!("Created v1: {tool_out}")})
                            );
                            return Response::builder()
                                .status(StatusCode::OK)
                                .header(CONTENT_TYPE, "text/event-stream")
                                .body(axum::body::Body::from(sse))
                                .unwrap();
                        }
                        let args = serde_json::json!({
                            "type": "markdown",
                            "title": "Codex E2E 作品",
                            "content": "# Version 1\n\nInitial content"
                        })
                        .to_string();
                        let sse = format!(
                            "event: response.completed\ndata: {}\n\n",
                            serde_json::json!({
                                "type": "response.completed",
                                "response": {
                                    "output": [{
                                        "type": "function_call",
                                        "id": "fc_art_1",
                                        "call_id": "call_art_create_1",
                                        "name": "mc_artifact_create",
                                        "arguments": args
                                    }],
                                    "usage": {"input_tokens": 30, "output_tokens": 12}
                                }
                            })
                        );
                        return Response::builder()
                            .status(StatusCode::OK)
                            .header(CONTENT_TYPE, "text/event-stream")
                            .body(axum::body::Body::from(sse))
                            .unwrap();
                    }
                    if let Some(rest) = scenario.strip_prefix("artifact_update_v2:") {
                        let mut parts = rest.split('|');
                        let art_id = parts.next().unwrap_or("");
                        let base_ver = parts.next().unwrap_or("");
                        if let Some((_, _)) = round2_out {
                            let sse = "event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"delta\":\"Updated to v2\"}\n\nevent: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"output\":[],\"usage\":{\"input_tokens\":22,\"output_tokens\":6}}}\n\n";
                            return Response::builder()
                                .status(StatusCode::OK)
                                .header(CONTENT_TYPE, "text/event-stream")
                                .body(axum::body::Body::from(sse))
                                .unwrap();
                        }
                        let args = serde_json::json!({
                            "artifactId": art_id,
                            "baseVersionId": base_ver,
                            "content": "# Version 2\n\nRefined by Codex",
                            "changeSummary": "Update to v2"
                        })
                        .to_string();
                        let sse = format!(
                            "event: response.completed\ndata: {}\n\n",
                            serde_json::json!({
                                "type": "response.completed",
                                "response": {
                                    "output": [{
                                        "type": "function_call",
                                        "id": "fc_art_2",
                                        "call_id": "call_art_update_2",
                                        "name": "mc_artifact_update",
                                        "arguments": args
                                    }],
                                    "usage": {"input_tokens": 35, "output_tokens": 15}
                                }
                            })
                        );
                        return Response::builder()
                            .status(StatusCode::OK)
                            .header(CONTENT_TYPE, "text/event-stream")
                            .body(axum::body::Body::from(sse))
                            .unwrap();
                    }

                    if scenario == "tool_rejected_400" {
                        return Response::builder()
                            .status(StatusCode::BAD_REQUEST)
                            .header(CONTENT_TYPE, "application/json")
                            .body(axum::body::Body::from(
                                r#"{"error":{"message":"This model does not support tools"}}"#,
                            ))
                            .unwrap();
                    }

                    let sse = "event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"delta\":\"Plain chat reply\"}\n\nevent: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"output\":[],\"usage\":{\"input_tokens\":10,\"output_tokens\":4}}}\n\n".to_owned();
                    Response::builder()
                        .status(StatusCode::OK)
                        .header(CONTENT_TYPE, "text/event-stream")
                        .body(axum::body::Body::from(sse))
                        .unwrap()
                }),
            )
            .with_state(mock.clone());

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        (format!("http://{addr}"), mock, handle)
    }

    fn setup_codex_state(base: &str, account_id: Option<&str>) -> (AppState, ProviderRecord, crate::contract::Model, crate::contract::Model, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("mc-codex-e2e-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let creds = Arc::new(InMemoryCredentialStore::new());
        let state = AppState::new_with_data_dir(repo::test_conn(), creds.clone(), dir.clone()).unwrap();
        let (rec, m_54, m_mini) = {
            let conn = lock_db(&state).unwrap();
            let p = repo::provider::create(
                &conn,
                &NewProvider {
                    name: "ChatGPT Codex".into(),
                    protocol: Protocol::OpenAiResponses,
                    base_url: format!("{base}/codex"),
                    preset_id: Some("openai-codex".into()),
                    api_key: None,
                    auth_mode: Some(AuthMode::CodexOAuth),
                },
            )
            .unwrap();
            let meta = crate::contract::AccountMeta {
                email: Some("codex@example.com".into()),
                plan_type: Some("plus".into()),
                account_id: account_id.map(str::to_owned),
                expires_at: Some(repo::now_ms() + 3_600_000),
            };
            let p = repo::provider::set_account_meta(&conn, &p.id, Some(&meta)).unwrap();
            let m_54 = repo::model::add(&conn, &p.id, "gpt-5.4", "GPT-5.4").unwrap();
            let m_mini = repo::model::add(&conn, &p.id, "gpt-5.1-codex-mini", "Codex Mini").unwrap();
            provider::capabilities::store_remote_metadata(
                &conn,
                &state.model_meta_cache,
                &p,
                &[
                    RemoteModel {
                        remote_id: "gpt-5.4".into(),
                        name: "GPT-5.4".into(),
                        context_tokens: Some(400_000),
                        max_input_tokens: Some(272_000),
                        max_output_tokens: Some(128_000),
                        reasoning_levels: vec!["low".into(), "medium".into(), "high".into(), "xhigh".into()],
                        is_chat_model: Some(true),
                    },
                    RemoteModel {
                        remote_id: "gpt-5.1-codex-mini".into(),
                        name: "Codex Mini".into(),
                        context_tokens: Some(200_000),
                        max_input_tokens: None,
                        max_output_tokens: Some(64_000),
                        reasoning_levels: vec!["low".into(), "high".into()],
                        is_chat_model: Some(true),
                    },
                ],
                repo::now_ms(),
            )
            .unwrap();
            repo::settings::update_runtime_preferences(
                &conn,
                &crate::contract::RuntimePreferencesPatch {
                    tools_enabled: Some(true),
                    artifact_enabled: Some(true),
                    web_search_mode: Some(crate::contract::WebSearchMode::Off),
                    ..Default::default()
                },
            )
            .unwrap();
            (p, m_54, m_mini)
        };
        creds.set(&codex::codex_access_key(&rec.id), "initial-access").unwrap();
        creds.set(&codex::codex_refresh_key(&rec.id), "initial-refresh").unwrap();
        (state, rec, m_54, m_mini, dir)
    }

    #[tokio::test]
    async fn unknown_codex_model_attempts_tools_with_approval_zero_synthetic_probes_and_clean_account_backup_isolation() {
        use crate::contract::{CapabilityState, FeatureState, ToolApprovalDecision};
        use crate::runtime;

        let (base, mock, server) = spawn_codex_mock().await;
        let oauth_cfg = codex::CodexOAuthConfig {
            authorize_url: format!("{base}/oauth/authorize"),
            token_url: format!("{base}/oauth/token"),
            client_id: "test-client".into(),
            redirect_uri: "http://127.0.0.1:0/auth/callback".into(),
            codex_base_url: format!("{base}/codex"),
        };
        let (state, rec, m_54, m_mini, dir) = setup_codex_state(&base, Some("acct_codex_1"));

        // 1. Opening settings / reading capabilities / switching models sends ZERO synthetic HTTP requests.
        let initial_caps = capabilities_for(&state, &m_54.id).unwrap();
        assert_eq!(initial_caps.tool_calling, CapabilityState::Unknown);
        let mini_caps = capabilities_for(&state, &m_mini.id).unwrap();
        assert_eq!(mini_caps.tool_calling, CapabilityState::Unknown);
        let official_provider = ProviderRecord {
            base_url: "https://chatgpt.com/backend-api/codex".into(),
            ..rec.clone()
        };
        let cached_meta = {
            let conn = lock_db(&state).unwrap();
            provider::capabilities::get_cached_metadata(&conn, &state.model_meta_cache, &rec, "gpt-5.4").unwrap()
        };
        let official_caps = provider::capabilities::resolve_with_metadata(&official_provider, "gpt-5.4", cached_meta.as_ref());
        assert_eq!(official_caps.thinking_options.len(), 4);
        assert_eq!(official_caps.tool_calling, CapabilityState::Unknown);

        let initial_avail = {
            let conn = lock_db(&state).unwrap();
            let mcp_snap = runtime::mcp_status_snapshot(&conn, &state.mcp, &state.tools).unwrap();
            runtime::resolve_effective_tools_full(&conn, &*state.creds, Some(&state.model_meta_cache), &state.tools, Some(&mcp_snap), &m_54.id, None).unwrap()
        };
        assert!(initial_avail.available);
        assert!(initial_avail.artifact_available);
        assert_eq!(initial_avail.artifact_status.as_ref().unwrap().state, FeatureState::Available);
        assert_eq!(initial_avail.artifact_status.as_ref().unwrap().label, "可尝试");
        assert_eq!(initial_avail.web_search_status.as_ref().unwrap().state, FeatureState::Disabled);
        assert_eq!(initial_avail.mcp_status.as_ref().unwrap().state, FeatureState::NeedsSetup);
        assert_eq!(
            mock.model_requests.lock().unwrap().len(),
            0,
            "reading capabilities and switching models MUST send zero synthetic requests"
        );

        // 2. Normal OAuth access-token rotation preserves metadata and sends zero model requests.
        let (rotated_token, acct) = codex::ensure_valid_codex_token(&state, &oauth_cfg, &rec.id, true).await.unwrap();
        assert_eq!(rotated_token, "rotated-access-1");
        assert_eq!(acct.as_deref(), Some("acct_codex_1"));
        assert_eq!(mock.model_requests.lock().unwrap().len(), 0);

        // 3. First normal chat on Unknown model sends NO preflight probe, carries tools directly,
        //    and STILL enforces ToolApprovalPolicy::Ask before creating Artifact v1!
        let conv = repo::conversation::create(&*lock_db(&state).unwrap(), "Codex E2E").unwrap();
        *mock.scenario.lock().unwrap() = "artifact_create_v1".into();
        let (prepared1, adapter1, tool_rt1) = {
            let conn = lock_db(&state).unwrap();
            let target = runtime::resolve_target(&conn, &*state.creds, &m_54.id).unwrap();
            let avail = runtime::resolve_effective_tools_with_caches(&conn, &*state.creds, Some(&state.model_meta_cache), &state.tools, &m_54.id, None).unwrap();
            assert!(avail.available);
            for name in repo::settings::ARTIFACT_TOOLS {
                assert!(avail.effective_tools.iter().any(|t| t == name));
            }
            let mut prepared = runtime::begin_send_with_options(&conn, &conv.id, &target, "创建一份作品", None, Some(&avail.effective_tools), &[], Some(&state.model_meta_cache)).unwrap();
            prepared.request.tools = state.tools.definitions_for(&avail.effective_tools).unwrap();
            let adapter = provider::adapter_for(target.config, state.http.clone()).unwrap();
            let rt = runtime::ToolRunContext {
                request_id: "req-v1".into(),
                conversation_id: conv.id.clone(),
                enabled_tools: avail.effective_tools,
                context_budget_tokens: prepared.context_budget_tokens,
                registry: state.tools.clone(),
                approvals: state.tool_approvals.clone(),
                approval_policy: crate::contract::ToolApprovalPolicy::Ask,
                pinned_search: None,
                browser: None,
                fetch_pipeline: None,
                db: Some(state.db.clone()),
                attachment_excerpts: Vec::new(),
            };
            (prepared, adapter, rt)
        };
        let approval_prompts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let approval_prompts_cb = approval_prompts.clone();
        let approvals = state.tool_approvals.clone();
        let outcome1 = runtime::run_stream_with_tools_retry(
            state.db.as_ref(),
            adapter1.as_ref(),
            &prepared1.assistant_message_id,
            prepared1.request,
            tokio_util::sync::CancellationToken::new(),
            None::<fn() -> std::future::Ready<AppResult<Box<dyn provider::ProviderAdapter>>>>,
            Some(tool_rt1),
            move |ev| {
                if let crate::contract::ChatEvent::ToolApprovalRequired { request_id, call_id, approval_id, .. } = ev {
                    approval_prompts_cb.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let _ = approvals.resolve(&request_id, &call_id, &approval_id, ToolApprovalDecision::AllowOnce);
                }
            },
        )
        .await;
        assert_eq!(outcome1.status, crate::contract::MessageStatus::Done);
        assert_eq!(
            approval_prompts.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "unknown model tool call MUST still require user approval under Ask policy"
        );
        // Exactly 2 requests for the real chat turn (initial + tool continuation); no synthetic preflight!
        assert_eq!(mock.model_requests.lock().unwrap().len(), 2);
        let art_list = repo::artifact::list(&*lock_db(&state).unwrap(), &conv.id).unwrap();
        assert_eq!(art_list.len(), 1);
        let art_id = art_list[0].id.clone();
        let v1_id = art_list[0].current_version_id.clone();

        // 4. Follow-up edit generates v2 with user AllowOnce!
        *mock.scenario.lock().unwrap() = format!("artifact_update_v2:{art_id}|{v1_id}");
        let (prepared2, adapter2, tool_rt2) = {
            let conn = lock_db(&state).unwrap();
            let target = runtime::resolve_target(&conn, &*state.creds, &m_54.id).unwrap();
            let avail = runtime::resolve_effective_tools_with_caches(&conn, &*state.creds, Some(&state.model_meta_cache), &state.tools, &m_54.id, None).unwrap();
            let mut prepared = runtime::begin_send_with_options(&conn, &conv.id, &target, "更新为 v2", None, Some(&avail.effective_tools), &[], Some(&state.model_meta_cache)).unwrap();
            prepared.request.tools = state.tools.definitions_for(&avail.effective_tools).unwrap();
            let adapter = provider::adapter_for(target.config, state.http.clone()).unwrap();
            let rt = runtime::ToolRunContext {
                request_id: "req-v2".into(),
                conversation_id: conv.id.clone(),
                enabled_tools: avail.effective_tools,
                context_budget_tokens: prepared.context_budget_tokens,
                registry: state.tools.clone(),
                approvals: state.tool_approvals.clone(),
                approval_policy: crate::contract::ToolApprovalPolicy::Ask,
                pinned_search: None,
                browser: None,
                fetch_pipeline: None,
                db: Some(state.db.clone()),
                attachment_excerpts: Vec::new(),
            };
            (prepared, adapter, rt)
        };
        let approvals2 = state.tool_approvals.clone();
        let outcome2 = runtime::run_stream_with_tools_retry(
            state.db.as_ref(),
            adapter2.as_ref(),
            &prepared2.assistant_message_id,
            prepared2.request,
            tokio_util::sync::CancellationToken::new(),
            None::<fn() -> std::future::Ready<AppResult<Box<dyn provider::ProviderAdapter>>>>,
            Some(tool_rt2),
            move |ev| {
                if let crate::contract::ChatEvent::ToolApprovalRequired { request_id, call_id, approval_id, .. } = ev {
                    let _ = approvals2.resolve(&request_id, &call_id, &approval_id, ToolApprovalDecision::AllowOnce);
                }
            },
        )
        .await;
        assert_eq!(outcome2.status, crate::contract::MessageStatus::Done);
        let history = repo::artifact::history(&*lock_db(&state).unwrap(), &art_id).unwrap();
        assert_eq!(history.len(), 2);

        // 5. Turning Artifact OFF (leaving allowlist empty) stops sending any tool definitions and skill text.
        {
            let conn = lock_db(&state).unwrap();
            repo::settings::update_runtime_preferences(
                &conn,
                &crate::contract::RuntimePreferencesPatch {
                    artifact_enabled: Some(false),
                    allowed_tools: Some(Vec::new()),
                    ..Default::default()
                },
            )
            .unwrap();
            let target = runtime::resolve_target(&conn, &*state.creds, &m_54.id).unwrap();
            let avail = runtime::resolve_effective_tools_with_caches(&conn, &*state.creds, Some(&state.model_meta_cache), &state.tools, &m_54.id, None).unwrap();
            assert!(!avail.available);
            assert!(avail.effective_tools.is_empty());
            assert_eq!(avail.artifact_status.as_ref().unwrap().state, FeatureState::Disabled);
            let mut prepared = runtime::begin_send_with_options(&conn, &conv.id, &target, "关闭后对话", None, Some(&avail.effective_tools), &[], Some(&state.model_meta_cache)).unwrap();
            prepared.request.tools = state.tools.definitions_for(&avail.effective_tools).unwrap();
            assert!(prepared.request.tools.is_empty());
            assert!(!prepared.request.system.as_deref().unwrap_or("").contains("MuseCanvas Artifact skill"));
        }

        // 6. Account switch & logout isolate metadata cleanly without reviving legacy evidence or firing probes.
        let reqs_before_switch = mock.model_requests.lock().unwrap().len();
        {
            let conn = lock_db(&state).unwrap();
            repo::provider::set_account_meta(
                &conn,
                &rec.id,
                Some(&crate::contract::AccountMeta {
                    email: Some("other@example.com".into()),
                    plan_type: Some("pro".into()),
                    account_id: Some("acct_codex_2".into()),
                    expires_at: Some(repo::now_ms() + 3_600_000),
                }),
            )
            .unwrap();
        }
        let switched_caps = capabilities_for(&state, &m_54.id).unwrap();
        assert_eq!(switched_caps.tool_calling, CapabilityState::Unknown);
        assert!(switched_caps.thinking_options.is_empty());
        codex::logout(&state, &rec.id).unwrap();
        assert_eq!(capabilities_for(&state, &m_54.id).unwrap().tool_calling, CapabilityState::Unknown);
        assert_eq!(mock.model_requests.lock().unwrap().len(), reqs_before_switch);

        server.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn real_chat_errors_and_cancel_never_trigger_probe_or_duplicate_resend() {
        use crate::runtime;

        let (base, mock, server) = spawn_codex_mock().await;
        let (state, _rec, m_54, _m_mini, dir) = setup_codex_state(&base, Some("acct_codex_1"));
        let conv = repo::conversation::create(&*lock_db(&state).unwrap(), "Errors").unwrap();

        let run_once = |scenario: &'static str, cancel_early: bool| {
            let mock = mock.clone();
            let conv_id = conv.id.clone();
            let model_id = m_54.id.clone();
            let state = &state;
            async move {
                *mock.scenario.lock().unwrap() = scenario.into();
                let before = mock.model_requests.lock().unwrap().len();
                let (prepared, adapter) = {
                    let conn = lock_db(state).unwrap();
                    let target = runtime::resolve_target(&conn, &*state.creds, &model_id).unwrap();
                    let avail = runtime::resolve_effective_tools_with_caches(&conn, &*state.creds, Some(&state.model_meta_cache), &state.tools, &model_id, None).unwrap();
                    let mut prepared = runtime::begin_send_with_options(&conn, &conv_id, &target, "test", None, Some(&avail.effective_tools), &[], Some(&state.model_meta_cache)).unwrap();
                    prepared.request.tools = state.tools.definitions_for(&avail.effective_tools).unwrap();
                    let adapter = provider::adapter_for(target.config, state.http.clone()).unwrap();
                    (prepared, adapter)
                };
                let cancel = tokio_util::sync::CancellationToken::new();
                if cancel_early {
                    let c2 = cancel.clone();
                    tokio::spawn(async move {
                        tokio::time::sleep(std::time::Duration::from_millis(60)).await;
                        c2.cancel();
                    });
                }
                let out = runtime::run_stream_with_tools_retry(
                    state.db.as_ref(),
                    adapter.as_ref(),
                    &prepared.assistant_message_id,
                    prepared.request,
                    cancel,
                    None::<fn() -> std::future::Ready<AppResult<Box<dyn provider::ProviderAdapter>>>>,
                    None,
                    |_| {},
                )
                .await;
                let sent = mock.model_requests.lock().unwrap().len() - before;
                (out, sent)
            }
        };

        // 1. Explicit tool rejection -> Provider error with guidance, exactly 1 request.
        let (out_reject, sent_reject) = run_once("tool_rejected_400", false).await;
        assert_eq!(sent_reject, 1);
        assert_eq!(out_reject.status, crate::contract::MessageStatus::Error);
        let err_reject = out_reject.error.unwrap();
        assert_eq!(err_reject.kind, ErrorKind::Provider);
        assert!(err_reject.message.contains("关闭工具"));
        assert!(err_reject.message.contains("does not support tools"));

        // 2. HTTP 401 -> Auth error, exactly 1 request (without OAuth refresh retry hook).
        let (out_401, sent_401) = run_once("auth_401", false).await;
        assert_eq!(sent_401, 1);
        assert_eq!(out_401.error.unwrap().kind, ErrorKind::Auth);

        // 3. HTTP 429 -> RateLimit error, exactly 1 request.
        let (out_429, sent_429) = run_once("rate_limit_429", false).await;
        assert_eq!(sent_429, 1);
        assert_eq!(out_429.error.unwrap().kind, ErrorKind::RateLimit);

        // 4. Normal chat cancellation during slow response -> Cancelled cleanly.
        let (out_cancel, _) = run_once("slow", true).await;
        assert_eq!(out_cancel.status, crate::contract::MessageStatus::Cancelled);

        server.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn backup_restore_with_legacy_evidence_revives_nothing_and_keeps_capabilities_consistent() {
        let dir = std::env::temp_dir().join(format!("mc-backup-no-revive-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join(crate::commands::backup::DB_FILE_NAME);
        let conn = crate::db::open(&db_path).unwrap();
        let creds = Arc::new(InMemoryCredentialStore::new());
        let state = AppState::new_with_data_dir(conn, creds, dir.clone()).unwrap();

        let (prov, model) = {
            let conn = lock_db(&state).unwrap();
            let p = repo::provider::create(
                &conn,
                &NewProvider {
                    name: "Custom Gateway".into(),
                    protocol: Protocol::OpenAiChat,
                    base_url: "https://gateway.example/v1".into(),
                    preset_id: None,
                    api_key: None,
                    auth_mode: Some(AuthMode::ApiKey),
                },
            )
            .unwrap();
            let m = repo::model::add(&conn, &p.id, "custom-unknown-model", "Custom").unwrap();
            let now = repo::now_ms();
            conn.execute(
                "INSERT INTO model_capability_evidence (
                    provider_id, account_scope, endpoint, protocol, auth_mode,
                    remote_model_id, capability, state, rule_version, verified_at, expires_at
                 ) VALUES (?1, ?2, ?3, 'openai-chat', 'api-key', ?4, 'toolCalling', 'supported', ?5, ?6, ?7)",
                rusqlite::params![
                    p.id,
                    format!("provider:{}", p.id),
                    "https://gateway.example/v1",
                    m.remote_id,
                    provider::capabilities::RULE_VERSION,
                    now,
                    now + 86_400_000,
                ],
            )
            .unwrap();
            (p, m)
        };

        let before = capabilities_for(&state, &model.id).unwrap();
        assert_eq!(before.tool_calling, crate::contract::CapabilityState::Unknown);

        let archive = dir.join("backup.zip");
        let archive_str = archive.to_string_lossy().into_owned();
        crate::commands::backup::export(&state, &archive_str, true).unwrap();
        let preview = crate::commands::backup::inspect(&state, &archive_str).unwrap();
        crate::commands::backup::restore_confirm(&state, &archive_str, &preview.archive_sha256).unwrap();

        let after = capabilities_for(&state, &model.id).unwrap();
        assert_eq!(after.tool_calling, crate::contract::CapabilityState::Unknown);
        assert_eq!(before, after);
        let ev_count: i64 = lock_db(&state)
            .unwrap()
            .query_row(
                "SELECT COUNT(*) FROM model_capability_evidence WHERE provider_id = ?1",
                [&prov.id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(ev_count, 0, "backup restore must scrub legacy model_capability_evidence rows");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[derive(Default)]
    struct FailingStore {
        inner: InMemoryCredentialStore,
        fail_set: bool,
    }

    impl CredentialStore for FailingStore {
        fn set(&self, provider_id: &str, secret: &str) -> AppResult<()> {
            if self.fail_set {
                return Err(AppError::internal("store set failed"));
            }
            self.inner.set(provider_id, secret)
        }
        fn get(&self, provider_id: &str) -> AppResult<Option<String>> {
            self.inner.get(provider_id)
        }
        fn delete(&self, provider_id: &str) -> AppResult<()> {
            self.inner.delete(provider_id)
        }
    }

    #[test]
    fn create_rolls_back_when_credential_store_fails() {
        let store = Arc::new(FailingStore {
            fail_set: true,
            ..Default::default()
        });
        let state = AppState::new(repo::test_conn(), store);
        let mut input = repo::provider::sample("Failing");
        input.api_key = Some("sk-secret".into());
        assert_eq!(create(&state, input).unwrap_err().kind, ErrorKind::Internal);
        assert!(list(&state).unwrap().is_empty());
        assert!(repo::provider::list(&*lock_db(&state).unwrap())
            .unwrap()
            .is_empty());
    }

    #[test]
    fn model_list_add_delete_sync_status_and_catalog_helpers() {
        let (state, _) = state();
        let provider = create(&state, repo::provider::sample("Local")).unwrap();
        assert!(model_list_impl(&state, &provider.id).unwrap().is_empty());
        assert_eq!(
            model_list_impl(&state, "missing").unwrap_err().kind,
            ErrorKind::NotFound
        );

        let unnamed = model_add_impl(&state, &provider.id, "remote-1", None).unwrap();
        assert_eq!(unnamed.name, "remote-1");
        let named = model_add_impl(&state, &provider.id, "remote-2", Some("Named")).unwrap();
        assert_eq!(named.name, "Named");
        assert_eq!(model_list_impl(&state, &provider.id).unwrap().len(), 2);
        assert!(capabilities_for(&state, &named.id).is_ok());

        let status = sync_status(&state, &provider.id).unwrap();
        assert!(status.last_attempt_at.is_none());
        assert_eq!(
            sync_status(&state, "missing").unwrap_err().kind,
            ErrorKind::NotFound
        );

        delete_model(&state, &unnamed.id).unwrap();
        assert_eq!(model_list_impl(&state, &provider.id).unwrap().len(), 1);
        assert_eq!(
            delete_model(&state, "missing").unwrap_err().kind,
            ErrorKind::NotFound
        );

        let before = catalog_status_impl(&state).unwrap();
        assert_eq!(before.entry_count, 0);
        let entry = provider::catalog::CatalogModelEntry {
            catalog_source: provider::catalog::CATALOG_SOURCE_MODELS_DEV.into(),
            provider_key: "openai".into(),
            model_id: "gpt-test".into(),
            normalized_id: "gpt-test".into(),
            display_name: Some("GPT Test".into()),
            tool_call: Some(true),
            vision: Some(false),
            reasoning: Some(true),
            temperature: Some(true),
            context_tokens: Some(128_000),
            max_input_tokens: None,
            max_output_tokens: Some(8192),
            fetched_at: 123,
        };
        let synced = sync_catalog_entries(&state, std::slice::from_ref(&entry)).unwrap();
        assert_eq!(synced.entry_count, 1);
        assert_eq!(catalog_status_impl(&state).unwrap().entry_count, 1);
    }

    #[tokio::test]
    async fn fetch_models_success_and_failure_record_sync_status() {
        let app = Router::new()
            .route(
                "/ok/v1/models",
                axum::routing::get(|| async {
                    Json(serde_json::json!({
                        "data": [ { "id": "m-ok", "name": "Model OK", "context_length": 8192 } ]
                    }))
                }),
            )
            .route(
                "/bad/v1/models",
                axum::routing::get(|| async { StatusCode::INTERNAL_SERVER_ERROR }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let base = format!("http://{addr}");

        let (state, _) = state();
        let mut ok_input = repo::provider::sample("OK");
        ok_input.base_url = format!("{base}/ok/v1");
        ok_input.api_key = Some("sk-ok".into());
        let ok_provider = create(&state, ok_input).unwrap();
        let models = fetch_models(&state, &ok_provider.id).await.unwrap();
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].remote_id, "m-ok");
        assert_eq!(sync_status(&state, &ok_provider.id).unwrap().last_error, None);

        let mut bad_input = repo::provider::sample("Bad");
        bad_input.base_url = format!("{base}/bad/v1");
        bad_input.api_key = Some("sk-bad".into());
        let bad_provider = create(&state, bad_input).unwrap();
        assert!(fetch_models(&state, &bad_provider.id).await.is_err());
        let failed = sync_status(&state, &bad_provider.id).unwrap();
        assert!(failed.last_error.is_some());
        server.abort();
    }

    #[test]
    fn codex_provider_config_reads_account_meta_and_stored_token() {
        let (state, creds) = state();
        let oauth = create(
            &state,
            NewProvider {
                name: "Codex".into(),
                protocol: Protocol::OpenAiResponses,
                base_url: "https://chatgpt.com/backend-api/codex".into(),
                preset_id: Some("openai-codex".into()),
                api_key: None,
                auth_mode: Some(AuthMode::CodexOAuth),
            },
        )
        .unwrap();
        {
            let conn = lock_db(&state).unwrap();
            repo::provider::set_account_meta(
                &conn,
                &oauth.id,
                Some(&crate::contract::AccountMeta {
                    email: Some("a@b.com".into()),
                    plan_type: Some("plus".into()),
                    account_id: Some("acct_1".into()),
                    expires_at: None,
                }),
            )
            .unwrap();
        }
        creds
            .set(&codex::codex_access_key(&oauth.id), "access-token")
            .unwrap();
        let cfg = provider_config(&state, &oauth.id).unwrap();
        assert_eq!(cfg.api_key, "access-token");
        assert_eq!(cfg.account_id.as_deref(), Some("acct_1"));
        assert_eq!(cfg.auth_mode, AuthMode::CodexOAuth);
        // OAuth providers with no stored token still report has_key false/true correctly.
        let listed = list(&state).unwrap();
        assert!(listed[0].has_key);
    }

    #[tokio::test]
    async fn consume_probe_stream_handles_chunks_errors_and_size_cap() {
        use crate::provider::{StreamChunk, ToolCall, TurnFinishReason};
        let stream_of = |chunks: Vec<AppResult<StreamChunk>>| {
            Box::pin(futures_util::stream::iter(chunks))
        };
        assert!(!consume_probe_stream(stream_of(vec![])).await.unwrap());
        assert!(!consume_probe_stream(stream_of(vec![
            Ok(StreamChunk::Delta("  ".into())),
            Ok(StreamChunk::ReasoningDelta("thinking".into())),
            Ok(StreamChunk::ToolCallStart {
                id: "1".into(),
                name: "n".into(),
            }),
            Ok(StreamChunk::Usage(Default::default())),
            Ok(StreamChunk::TurnComplete(TurnFinishReason::Stop)),
        ]))
        .await
        .unwrap());
        assert!(consume_probe_stream(stream_of(vec![Ok(StreamChunk::Delta("OK".into()))]))
            .await
            .unwrap());
        let err = consume_probe_stream(stream_of(vec![Ok(StreamChunk::Delta("x".repeat(4097)))]))
            .await
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Provider);
        let tool_err = consume_probe_stream(stream_of(vec![Ok(StreamChunk::ToolCall(
            ToolCall {
                id: "1".into(),
                name: "n".into(),
                arguments: "{}".into(),
            },
        ))]))
        .await
        .unwrap_err();
        assert_eq!(tool_err.kind, ErrorKind::Provider);
        let stream_err = consume_probe_stream(stream_of(vec![Err(AppError::new(
            ErrorKind::Network,
            "broken",
        ))]))
        .await
        .unwrap_err();
        assert_eq!(stream_err.kind, ErrorKind::Network);
    }
}
