//! The saved API keys reach the engine in `initialize`, after it has started (and has begun
//! probing its endpoints). An endpoint that needs its key must not stay "unauthorized" for that.

use std::sync::RwLock;
use std::time::{Duration, Instant};

use odex_app_server::dispatch_with;
use odex_config::OdexHome;
use odex_core::{Engine, EngineOptions};
use odex_mock_vllm::{MockConfig, MockServer};
use odex_protocol::{ClientCapabilities, EndpointHealth, ProviderInfo};
use serde_json::json;

async fn until(engine: &Engine, what: &str, done: impl Fn(&ProviderInfo) -> bool) -> ProviderInfo {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let p = engine.registry.providers().remove(0);
        if done(&p) {
            return p;
        }
        assert!(Instant::now() < deadline, "the endpoint never became {what}: {:?} {:?}", p.health, p.error);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn keys_that_arrive_in_initialize_reach_an_endpoint_probed_before() {
    let server = MockServer::start(MockConfig { api_key: Some("sk-saved".into()), ..Default::default() }).await;
    let home = tempfile::tempdir().unwrap();
    std::fs::write(
        home.path().join("config.toml"),
        format!("[model_providers.locked]\nbase_url = \"{}\"\n", server.url),
    )
    .unwrap();
    let engine = Engine::new(EngineOptions { home: OdexHome::at(home.path()), profile: None }).unwrap();

    // the engine starts and probes; no client has given it the key yet
    let _background = engine.start_background(false);
    let before = until(&engine, "probed", |p| p.health != EndpointHealth::Unknown).await;
    assert_eq!(before.health, EndpointHealth::Degraded);
    assert!(before.error.as_deref().is_some_and(|e| e.starts_with("unauthorized")), "{:?}", before.error);
    assert!(!before.has_api_key && before.models.is_empty());

    // the client connects with the keys it kept from the last run
    let caps = RwLock::new(ClientCapabilities::default());
    let init = json!({
        "clientInfo": { "name": "test", "version": "0" },
        "capabilities": { "secrets": true },
        "secrets": { "provider:locked:api_key": "sk-saved", "github:token": "unrelated" },
    });
    dispatch_with(&engine, &caps, odex_protocol::method::INITIALIZE, Some(init)).await.unwrap();
    let after = until(&engine, "healthy", |p| p.health == EndpointHealth::Healthy).await;
    assert_eq!(after.error, None);
    assert!(after.has_api_key);
    assert_eq!(after.models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["mock-coder"]);
    assert_eq!(engine.registry.default_main().as_deref(), Some("locked:mock-coder"));
}
