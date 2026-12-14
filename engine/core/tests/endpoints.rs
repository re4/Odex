//! Adding, re-keying and removing endpoints: what is saved, and what is left behind.

mod common;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use common::*;
use odex_core::{api, EventSink};
use odex_mock_vllm::{MockConfig, MockModel, MockReply, MockServer};
use odex_protocol::config_types::ModelProviderToml;
use odex_protocol::*;
use serde_json::{json, Value};

fn endpoint(id: &str, url: &str, api_key: Option<&str>) -> ProviderUpsertParams {
    ProviderUpsertParams {
        id: id.into(),
        provider: ModelProviderToml { base_url: Some(url.into()), ..Default::default() },
        api_key: api_key.map(String::from),
    }
}

fn provider<'a>(list: &'a [ProviderInfo], id: &str) -> &'a ProviderInfo {
    list.iter().find(|p| p.id == id).unwrap_or_else(|| panic!("no endpoint {id}"))
}

/// A client that keeps secrets, as the desktop app does, or fails to.
struct KeyStore {
    broken: bool,
    stored: Mutex<BTreeMap<String, String>>,
    updates: Mutex<Vec<ProvidersNotification>>,
}

impl KeyStore {
    fn new(broken: bool) -> Arc<Self> {
        Arc::new(Self { broken, stored: Mutex::new(BTreeMap::new()), updates: Mutex::new(vec![]) })
    }
}

#[async_trait]
impl EventSink for KeyStore {
    fn notify(&self, method: &str, params: Value) {
        if method == notification::PROVIDERS_UPDATED {
            self.updates.lock().unwrap().push(serde_json::from_value(params).unwrap());
        }
    }
    async fn request(&self, method: &str, params: Value) -> anyhow::Result<Value> {
        anyhow::ensure!(method == server_request::SECRETS_STORE, "unsupported {method}");
        anyhow::ensure!(!self.broken, "OS secret storage is unavailable (DPAPI failed)");
        let p: SecretsStoreParams = serde_json::from_value(params)?;
        let mut stored = self.stored.lock().unwrap();
        match p.value {
            Some(v) => stored.insert(p.key, v),
            None => stored.remove(&p.key),
        };
        Ok(json!({}))
    }
    fn capabilities(&self) -> ClientCapabilities {
        ClientCapabilities { secrets: true, ..Default::default() }
    }
}

/// Saving an endpoint with its key wrote the config first, which starts a probe, and only then
/// set the key: that probe went out without it, and its "unauthorized" could be what was shown.
#[tokio::test]
async fn an_endpoint_saved_with_its_key_is_never_seen_unauthorized() {
    let h = harness(32768, "").await;
    let store = KeyStore::new(false);
    h.engine.set_sink(store.clone());
    let locked = MockServer::start(MockConfig { api_key: Some("sk-new".into()), ..Default::default() }).await;

    let r = api::provider_upsert(&h.engine, endpoint("locked", &locked.url, Some("sk-new"))).await.unwrap();
    let saved = provider(&r.providers, "locked");
    assert_eq!((saved.health, saved.error.clone()), (EndpointHealth::Healthy, None));
    assert!(saved.has_api_key);
    assert_eq!(store.stored.lock().unwrap().get("provider:locked:api_key").map(String::as_str), Some("sk-new"));

    // both probes it caused (the config change, the save itself) have reported
    let deadline = Instant::now() + Duration::from_secs(10);
    while store.updates.lock().unwrap().len() < 2 {
        assert!(Instant::now() < deadline, "expected two reports");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    for update in store.updates.lock().unwrap().iter() {
        let p = provider(&update.providers, "locked");
        assert_eq!(p.error, None, "reported while saving: {:?}", p.health);
    }
    let now = h.engine.registry.providers();
    assert_eq!(provider(&now, "locked").health, EndpointHealth::Healthy);

    // changing the key of an existing endpoint: the old one is out, the new one probed
    let r = api::provider_upsert(&h.engine, endpoint("locked", &locked.url, Some("sk-wrong"))).await.unwrap();
    let wrong = provider(&r.providers, "locked");
    assert!(wrong.error.as_deref().is_some_and(|e| e.starts_with("unauthorized")), "{:?}", wrong.error);
    let r = api::provider_upsert(&h.engine, endpoint("locked", &locked.url, Some("sk-new"))).await.unwrap();
    assert_eq!(provider(&r.providers, "locked").error, None);
    // saved again without typing a key: the stored one stays
    let r = api::provider_upsert(&h.engine, endpoint("locked", &locked.url, None)).await.unwrap();
    assert_eq!(provider(&r.providers, "locked").health, EndpointHealth::Healthy);
}

/// The client could not store the key (the OS refused, or `secrets.json` is damaged). That used
/// to be swallowed: the endpoint worked until the next start, then had no key.
#[tokio::test]
async fn a_key_that_could_not_be_stored_is_reported() {
    let h = harness(32768, "").await;
    h.engine.set_sink(KeyStore::new(true));
    let locked = MockServer::start(MockConfig { api_key: Some("sk-new".into()), ..Default::default() }).await;

    let err = api::provider_upsert(&h.engine, endpoint("locked", &locked.url, Some("sk-new"))).await.unwrap_err();
    assert!(err.message.contains("could not be stored"), "{}", err.message);
    assert!(err.message.contains("DPAPI failed"), "{}", err.message);
    // the endpoint itself was saved and works for this run
    let now = h.engine.registry.providers();
    assert_eq!(provider(&now, "locked").health, EndpointHealth::Healthy);

    // a client that does not keep secrets at all (the CLI, a remote window) is not an error
    h.engine.set_sink(h.sink.clone());
    api::provider_upsert(&h.engine, endpoint("locked", &locked.url, Some("sk-new"))).await.unwrap();
}

/// Removing an endpoint left the roles, models and hidden models that named it in config.toml:
/// a `main` role pointing at nothing ("No model is available"), and settings that came back to
/// life when another endpoint was added under the same id.
#[tokio::test]
async fn removing_an_endpoint_removes_what_names_it() {
    let h = harness(32768, "").await;
    let store = KeyStore::new(false);
    h.engine.set_sink(store.clone());
    let old = MockServer::start(MockConfig {
        models: vec![MockModel { id: "old-model".into(), max_model_len: 8192 }],
        api_key: Some("sk-old".into()),
        ..Default::default()
    })
    .await;
    api::provider_upsert(&h.engine, endpoint("old", &old.url, Some("sk-old"))).await.unwrap();
    let edit = |key_path: &str, value: Value| ConfigEdit { key_path: key_path.into(), value };
    api::config_write(
        &h.engine,
        ConfigWriteParams {
            edits: vec![
                edit("model", json!("old:old-model")),
                edit("roles.utility", json!("tuned")),
                edit("roles.reviewer", json!("mock:mock-coder")),
                edit("models.tuned.provider", json!("old")),
                edit("models.tuned.model", json!("old-model")),
                edit("models.mine.provider", json!("mock")),
                edit("models.mine.model", json!("mock-coder")),
                edit("hidden_models", json!(["old:hidden-one", "mock:hidden-two"])),
            ],
            project_path: None,
        },
    )
    .unwrap();
    let id = h.thread(PermissionMode::Auto).await;
    let t = h.engine.thread(&id).unwrap().thread();
    assert_eq!(h.engine.main_model(&t).unwrap().model.model_id, "old-model");

    let r = api::provider_remove(&h.engine, ProviderIdParams { id: "old".into() }).await.unwrap();
    assert_eq!(r.providers.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), ["mock"]);
    let user = api::config_read(&h.engine).user;
    assert_eq!(user.model, None);
    assert_eq!(user.roles, BTreeMap::from([("reviewer".to_string(), "mock:mock-coder".to_string())]));
    assert_eq!(user.models.keys().collect::<Vec<_>>(), ["mine"]);
    assert_eq!(user.hidden_models, ["mock:hidden-two"]);
    assert!(store.stored.lock().unwrap().is_empty(), "its key is forgotten too");

    // nothing of it is offered, and work goes on with what is left
    let listed: Vec<String> = api::model_list(&h.engine).models.into_iter().map(|m| m.key).collect();
    assert_eq!(listed, ["mine"], "`mine` is the mock endpoint's model under its configured name");
    assert_eq!(h.engine.main_model(&t).unwrap().model.model_id, "mock-coder");
    h.server.push(MockReply::text("still here"));
    let turn = h.run(&id, "hello").await;
    assert_eq!(turn.status, TurnStatus::Completed);

    // an endpoint added under the same id later starts clean
    let again = MockServer::start(MockConfig {
        models: vec![MockModel { id: "hidden-one".into(), max_model_len: 8192 }],
        ..Default::default()
    })
    .await;
    api::provider_upsert(&h.engine, endpoint("old", &again.url, None)).await.unwrap();
    let listed: Vec<String> = api::model_list(&h.engine).models.into_iter().map(|m| m.key).collect();
    assert_eq!(listed, ["mine", "old:hidden-one"]);
    assert!(!provider(&h.engine.registry.providers(), "old").has_api_key);
}

/// The server was down when Odex started, so no model is known; nothing names one either. It
/// came up since. A message used to fail with "No model is available" until someone pressed
/// Refresh in the settings: now the endpoints are asked again first.
#[tokio::test]
async fn a_turn_finds_a_server_that_came_up_after_the_last_probe() {
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let home = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let cfg = format!(
        "[features]\nfollow_up_suggestions = false\nauto_title = false\n[model_providers.late]\nbase_url = \"http://127.0.0.1:{port}/v1\"\nconnect_timeout_ms = 1000\n[projects.'{}']\ntrust_level = \"trusted\"\n",
        work.path().display()
    );
    std::fs::write(home.path().join("config.toml"), cfg).unwrap();
    let engine = odex_core::Engine::new(odex_core::EngineOptions {
        home: odex_config::OdexHome::at(home.path()),
        profile: None,
    })
    .unwrap();
    let sink = TestSink::new();
    engine.set_sink(sink.clone());
    engine.registry.refresh().await;
    assert_eq!(provider(&engine.registry.providers(), "late").health, EndpointHealth::Unreachable);
    assert!(api::model_list(&engine).models.is_empty());

    let server = MockServer::start_on(MockConfig::default(), &format!("127.0.0.1:{port}")).await;
    let h = Harness { server, engine, sink, home, work };
    let id = h.thread(PermissionMode::Auto).await;
    h.server.push(MockReply::text("back again"));
    let turn = h.run(&id, "hello").await;
    assert_eq!(turn.status, TurnStatus::Completed, "{:?}", turn.error);
    assert_eq!(provider(&h.engine.registry.providers(), "late").health, EndpointHealth::Healthy);
}

/// What a version that left a removed endpoint's settings behind hands over: the one endpoint's
/// only model on the removed list, an entry of an endpoint that is gone, and roles that name that
/// endpoint. The endpoint is healthy and nothing can run. That is not "add an endpoint": the model
/// is named, restoring it is enough, and the stale role does not stand in its way.
#[tokio::test]
async fn a_removed_only_model_is_named_and_comes_back() {
    let server = MockServer::start(MockConfig::default()).await;
    let home = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let cfg = format!(
        "hidden_models = [\"mock:mock-coder\", \"gone:old-model\"]\n[roles]\nmain = \"gone:old-model\"\nutility = \"gone:old-model\"\n[features]\nfollow_up_suggestions = false\nauto_title = false\n[model_providers.mock]\nbase_url = \"{}\"\n[projects.'{}']\ntrust_level = \"trusted\"\n",
        server.url,
        work.path().display()
    );
    std::fs::write(home.path().join("config.toml"), cfg).unwrap();
    let engine = odex_core::Engine::new(odex_core::EngineOptions {
        home: odex_config::OdexHome::at(home.path()),
        profile: None,
    })
    .unwrap();
    let sink = TestSink::new();
    engine.set_sink(sink.clone());
    engine.registry.refresh().await;
    let h = Harness { server, engine, sink, home, work };
    assert_eq!(provider(&h.engine.registry.providers(), "mock").health, EndpointHealth::Healthy);

    let list = api::model_list(&h.engine);
    assert!(list.models.is_empty());
    assert_eq!(list.hidden, ["mock:mock-coder"], "an entry of an endpoint that is gone is nothing to restore");
    assert_eq!(list.default_model, None);

    let id = h.thread(PermissionMode::Auto).await;
    let turn = h.run(&id, "hello").await;
    assert_eq!(turn.status, TurnStatus::Failed);
    let said = turn.error.expect("why it failed").message;
    assert!(
        said.contains("mock-coder, the only model your endpoints serve, was removed from the model list"),
        "{said}"
    );
    assert!(!said.contains("Add a vLLM endpoint"), "{said}");

    // restored, as the app does it: write the list without that entry
    let rest: Vec<&String> = list.hidden.iter().filter(|k| *k != "mock:mock-coder").collect();
    api::config_write(
        &h.engine,
        ConfigWriteParams {
            edits: vec![ConfigEdit { key_path: "hidden_models".into(), value: json!(rest) }],
            project_path: None,
        },
    )
    .unwrap();
    let list = api::model_list(&h.engine);
    assert_eq!(list.models.iter().map(|m| m.key.as_str()).collect::<Vec<_>>(), ["mock:mock-coder"]);
    assert_eq!(list.default_model.as_deref(), Some("mock:mock-coder"), "the role that names nothing is passed over");
    assert!(api::config_read(&h.engine).user.hidden_models.is_empty(), "the stale entry went with that write");
    h.server.push(MockReply::text("back"));
    let turn = h.run(&id, "hello again").await;
    assert_eq!(turn.status, TurnStatus::Completed, "{:?}", turn.error);
}

/// `hidden_models` entries that outlived their endpoint (older versions left them) must not hide
/// the models of an endpoint added under that id later, and they are not listed as removed.
#[tokio::test]
async fn a_new_endpoint_does_not_inherit_models_removed_from_an_old_one() {
    let h = harness(32768, "").await;
    api::config_write(
        &h.engine,
        ConfigWriteParams {
            edits: vec![ConfigEdit {
                key_path: "hidden_models".into(),
                value: json!(["second:mock-coder", "mock:not-wanted"]),
            }],
            project_path: None,
        },
    )
    .unwrap();
    assert_eq!(api::model_list(&h.engine).hidden, ["mock:not-wanted"]);

    let second = MockServer::start(MockConfig::default()).await;
    api::provider_upsert(&h.engine, endpoint("second", &second.url, None)).await.unwrap();
    let listed: Vec<String> = api::model_list(&h.engine).models.into_iter().map(|m| m.key).collect();
    assert_eq!(listed, ["mock:mock-coder", "second:mock-coder"]);
    assert_eq!(api::config_read(&h.engine).user.hidden_models, ["mock:not-wanted"]);
    // saving that endpoint again later leaves a model removed from it since alone
    api::model_remove(&h.engine, ModelRemoveParams { key: "second:mock-coder".into() }).unwrap();
    api::provider_upsert(&h.engine, endpoint("second", &second.url, None)).await.unwrap();
    assert_eq!(api::config_read(&h.engine).user.hidden_models, ["mock:not-wanted", "second:mock-coder"]);
}
