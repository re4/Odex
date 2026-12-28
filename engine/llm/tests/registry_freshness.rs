//! What the registry knows about an endpoint has to stay true of the endpoint as it is now:
//! answers to probes can arrive out of order, and endpoints get removed, moved and re-keyed.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use odex_config::{OdexHome, Presets, Settings};
use odex_llm::registry::secret_key_for_provider;
use odex_llm::ModelRegistry;
use odex_mock_vllm::{MockConfig, MockModel, MockServer};
use odex_protocol::config_types::{ConfigToml, ModelProviderToml, ModelToml};
use odex_protocol::{DoctorReport, EndpointHealth, ModelCapabilities, ModelRole};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn settings(providers: &[(&str, &str)], edit: impl FnOnce(&mut ConfigToml)) -> Settings {
    let mut cfg = ConfigToml::default();
    for (id, url) in providers {
        cfg.model_providers
            .insert(id.to_string(), ModelProviderToml { base_url: Some(url.to_string()), ..Default::default() });
    }
    edit(&mut cfg);
    let home = OdexHome::at(std::env::temp_dir().join("odex-registry-freshness"));
    Settings::resolve(&cfg, &Presets::builtin(), &home)
}

fn registry(providers: &[(&str, &str)], cache: Option<&Path>) -> ModelRegistry {
    ModelRegistry::new(settings(providers, |_| {}), Presets::builtin(), cache.map(Path::to_path_buf))
}

async fn serving(model: &str) -> MockServer {
    MockServer::start(MockConfig {
        models: vec![MockModel { id: model.into(), max_model_len: 8192 }],
        ..Default::default()
    })
    .await
}

fn keys(reg: &ModelRegistry) -> Vec<String> {
    reg.list().into_iter().map(|m| m.key).collect()
}

#[test]
fn previously_linked_rogue_accounts_move_to_the_new_origin_only() {
    use odex_config::ROGUE_PROVIDER_ID as ID;
    let legacy = "https://rogueintelligence.lol/v1";
    let cfg = settings(&[(ID, legacy), ("manual", legacy)], |cfg| {
        cfg.model_providers.get_mut(ID).unwrap().name = Some("RogueIntelligence".into());
        cfg.model_providers.get_mut("manual").unwrap().name = Some("My server".into());
    });
    assert_eq!(cfg.providers[ID].name, "Rogue");
    assert_eq!(cfg.providers[ID].base_url, "https://rogue.st/v1");
    assert_eq!(cfg.providers["manual"].base_url, legacy);
    assert_eq!(cfg.providers["manual"].name, "My server");

    let reg = ModelRegistry::new(cfg, Presets::builtin(), None);
    assert!(reg.set_secret(&secret_key_for_provider(ID), Some("linked-device".into())));
    assert!(reg.client(ID).unwrap().has_api_key());
    assert!(!reg.client("manual").unwrap().has_api_key());

    let edited = "https://rogueintelligence.lol/v1/custom";
    reg.update_settings(settings(&[(ID, edited)], |_| {}));
    assert_eq!(reg.providers()[0].base_url, edited);
    assert!(!reg.client(ID).unwrap().has_api_key());
}

#[tokio::test]
async fn linked_account_does_not_replace_an_existing_vllm_or_send_its_key_elsewhere() {
    use odex_config::{ROGUE_API, ROGUE_PROVIDER_ID};
    let local = serving("coder").await;
    let other = serving("coder").await;
    let reg = registry(&[(ROGUE_PROVIDER_ID, ROGUE_API)], None);
    let key = secret_key_for_provider(ROGUE_PROVIDER_ID);
    assert!(reg.set_secret(&key, Some("dedicated".into())));
    assert!(reg.providers()[0].has_api_key);
    reg.update_settings(settings(&[(ROGUE_PROVIDER_ID, &other.url), ("workstation", &local.url)], |_| {}));
    assert!(!reg.client(ROGUE_PROVIDER_ID).unwrap().has_api_key());
    reg.refresh().await;
    assert_eq!(reg.default_main().as_deref(), Some("workstation:coder"));
    assert_eq!(reg.resolve("coder").unwrap().model.provider_id, "workstation");
    assert_eq!(reg.resolve("rogue-account:coder").unwrap().model.provider_id, ROGUE_PROVIDER_ID);
}

/// A Doctor run that found the model cannot call tools.
fn doctor_found_no_tools(provider: &str, model: &str) -> DoctorReport {
    DoctorReport {
        provider_id: provider.into(),
        model_id: model.into(),
        base_url: String::new(),
        server_version: None,
        checks: vec![],
        suggested_flags: vec![],
        suggested_command: None,
        ran_at: 1,
        inferred_capabilities: ModelCapabilities {
            tools: false,
            vision: false,
            parallel_tools: false,
            reasoning: false,
        },
    }
}

/// What a held `/models` request is answered with: `(status line, body)`.
type Answer = (&'static str, &'static str);

/// An endpoint whose answers to `/models` can be held back. `answer(n, authorized)` decides the
/// reply to the n-th such request and whether it waits for [`Held::release`] first.
struct Held {
    url: String,
    /// Requests that are waiting to be answered.
    waiting: Arc<AtomicUsize>,
    release: tokio::sync::watch::Sender<bool>,
}

impl Held {
    async fn start(answer: fn(usize, bool) -> (bool, Answer)) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/v1", listener.local_addr().unwrap());
        let waiting = Arc::new(AtomicUsize::new(0));
        let (release, released) = tokio::sync::watch::channel(false);
        let (asked, held) = (Arc::new(AtomicUsize::new(0)), waiting.clone());
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let (asked, held, mut released) = (asked.clone(), held.clone(), released.clone());
                tokio::spawn(async move {
                    let mut head = Vec::new();
                    let mut chunk = [0u8; 1024];
                    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                        match socket.read(&mut chunk).await {
                            Ok(n) if n > 0 => head.extend_from_slice(&chunk[..n]),
                            _ => return,
                        }
                    }
                    let head = String::from_utf8_lossy(&head).to_lowercase();
                    let (status, body) = if head.starts_with("get /v1/models") {
                        let n = asked.fetch_add(1, Ordering::SeqCst);
                        let (hold, reply) = answer(n, head.contains("authorization: bearer good"));
                        if hold {
                            held.fetch_add(1, Ordering::SeqCst);
                            let _ = released.wait_for(|open| *open).await;
                        }
                        reply
                    } else {
                        // `/health` and `/version`: not a vLLM server
                        ("404 Not Found", "{}")
                    };
                    let reply = format!(
                        "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(reply.as_bytes()).await;
                });
            }
        });
        Self { url, waiting, release }
    }

    async fn until_waiting(&self, n: usize) {
        for _ in 0..500 {
            if self.waiting.load(Ordering::SeqCst) >= n {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("the endpoint was never asked");
    }

    fn release(&self) {
        let _ = self.release.send(true);
    }
}

const NEEDS_KEY: Answer = ("401 Unauthorized", r#"{"error":{"message":"Sign in or provide a valid API key."}}"#);

/// The app starts: the endpoints are probed at once, and the saved keys arrive a moment later.
/// The answer to the keyless probe ("unauthorized") used to be taken as the endpoint's state,
/// whenever it came in, although the key was there by then.
#[tokio::test]
async fn an_answer_asked_without_the_key_does_not_outlive_the_key() {
    let endpoint = Held::start(|_, authorized| match authorized {
        true => (false, ("200 OK", r#"{"data":[{"id":"served","max_model_len":8192}]}"#)),
        false => (true, NEEDS_KEY),
    })
    .await;
    let reg = Arc::new(registry(&[("locked", &endpoint.url)], None));
    let keyless = tokio::spawn({
        let reg = reg.clone();
        async move { reg.refresh().await }
    });
    endpoint.until_waiting(1).await;

    // the key arrives while that probe is still out: say so, so the caller probes again
    assert!(reg.set_secret(&secret_key_for_provider("locked"), Some("good".into())));
    assert!(!reg.set_secret(&secret_key_for_provider("locked"), Some("good".into())), "the same key again");
    assert!(!reg.set_secret("comfyui:api_key", Some("x".into())), "not an endpoint's key");
    reg.refresh().await;
    let now = reg.providers().remove(0);
    assert_eq!((now.health, now.error.clone()), (EndpointHealth::Healthy, None));
    assert_eq!(keys(&reg), ["locked:served"]);

    // the keyless probe is answered last
    endpoint.release();
    keyless.await.unwrap();
    let after = reg.providers().remove(0);
    assert_eq!((after.health, after.error), (EndpointHealth::Healthy, None), "the stale answer won");
    assert_eq!(keys(&reg), ["locked:served"]);
}

/// Two probes of the same endpoint, same key: the one that started later knows more, whichever
/// answer arrives last.
#[tokio::test]
async fn a_late_answer_to_an_older_probe_does_not_replace_a_newer_one() {
    let endpoint = Held::start(|n, _| match n {
        0 => (true, ("200 OK", r#"{"data":[{"id":"before"}]}"#)),
        _ => (false, ("200 OK", r#"{"data":[{"id":"after"}]}"#)),
    })
    .await;
    let reg = Arc::new(registry(&[("slow", &endpoint.url)], None));
    let older = tokio::spawn({
        let reg = reg.clone();
        async move { reg.refresh().await }
    });
    endpoint.until_waiting(1).await;
    reg.refresh().await;
    assert_eq!(keys(&reg), ["slow:after"]);
    endpoint.release();
    older.await.unwrap();
    assert_eq!(keys(&reg), ["slow:after"], "the older probe's listing replaced the newer one");
}

/// An endpoint is redefined while a probe of it is out: the answer is about the old server.
#[tokio::test]
async fn an_answer_from_the_server_an_endpoint_pointed_at_before_is_dropped() {
    let old = Held::start(|_, _| (true, ("200 OK", r#"{"data":[{"id":"old-server"}]}"#))).await;
    let new = serving("new-server").await;
    let reg = Arc::new(registry(&[("ep", &old.url)], None));
    let stale = tokio::spawn({
        let reg = reg.clone();
        async move { reg.refresh().await }
    });
    old.until_waiting(1).await;
    reg.update_settings(settings(&[("ep", &new.url)], |_| {}));
    old.release();
    stale.await.unwrap();
    assert!(keys(&reg).is_empty(), "{:?}", keys(&reg));
    assert_eq!(reg.providers()[0].health, EndpointHealth::Unknown);
    reg.refresh().await;
    assert_eq!(keys(&reg), ["ep:new-server"]);
}

/// Removing an endpoint used to leave its models in the list (and its findings in the cache)
/// until the app was restarted.
#[tokio::test]
async fn a_removed_endpoint_takes_what_was_known_about_it_along() {
    let (a, b) = (serving("alpha").await, serving("beta").await);
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("models_cache.json");
    let reg = registry(&[("a", &a.url), ("b", &b.url)], Some(&cache));
    reg.refresh().await;
    reg.record_doctor(&doctor_found_no_tools("a", "alpha"));
    assert_eq!(keys(&reg), ["a:alpha", "b:beta"]);
    assert_eq!(reg.default_main().as_deref(), Some("a:alpha"));

    reg.update_settings(settings(&[("b", &b.url)], |_| {}));
    assert_eq!(keys(&reg), ["b:beta"]);
    assert_eq!(reg.default_main().as_deref(), Some("b:beta"));
    assert_eq!(reg.providers().iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), ["b"]);
    assert!(reg.resolve("alpha").is_none() && reg.resolve("a:alpha").is_none());
    assert!(reg.cached("a", "alpha").is_none());
    assert!(reg.cached("b", "beta").is_some());

    // an endpoint added later under the same id is a new endpoint
    let back = registry(&[("a", &b.url), ("b", &b.url)], Some(&cache));
    assert!(back.cached("a", "alpha").is_none(), "the cache file kept the removed endpoint");
}

/// An endpoint id pointed at another server used to keep what Doctor found on the old one, so a
/// model there that could not call tools switched tools off for its namesake here.
#[tokio::test]
async fn an_endpoint_moved_to_another_server_starts_over() {
    let (first, second) = (serving("qwen").await, serving("qwen").await);
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("models_cache.json");
    let reg = registry(&[("ep", &first.url)], Some(&cache));
    reg.refresh().await;
    reg.record_doctor(&doctor_found_no_tools("ep", "qwen"));
    assert!(!reg.resolve("ep:qwen").unwrap().model.capabilities.tools);

    // the same server after a restart: the findings stand
    let same = registry(&[("ep", &first.url)], Some(&cache));
    assert!(!same.resolve("ep:qwen").unwrap().model.capabilities.tools);

    // moved while running: nothing of the old server is left, also before the next probe
    reg.update_settings(settings(&[("ep", &second.url)], |_| {}));
    assert!(reg.cached("ep", "qwen").is_none());
    assert!(keys(&reg).is_empty());
    assert_eq!(reg.providers()[0].health, EndpointHealth::Unknown);
    reg.refresh().await;
    assert!(reg.resolve("ep:qwen").unwrap().model.capabilities.tools);

    // moved while Odex was not running (config.toml edited by hand): found at the next start
    reg.record_doctor(&doctor_found_no_tools("ep", "qwen"));
    let moved = registry(&[("ep", &first.url)], Some(&cache));
    assert!(moved.cached("ep", "qwen").is_none());
}

/// A cache written before base URLs were recorded: what it says about a configured endpoint is
/// kept, what it says about endpoints that no longer exist is not.
#[tokio::test]
async fn a_cache_without_base_urls_is_adopted() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("models_cache.json");
    let old = r#"{ "providers": {
        "kept": { "m": { "max_model_len": 1234 } },
        "removed-long-ago": { "m": { "max_model_len": 99 } }
    } }"#;
    std::fs::write(&cache, old).unwrap();
    let reg = registry(&[("kept", "http://127.0.0.1:1/v1")], Some(&cache));
    assert_eq!(reg.cached("kept", "m").unwrap().max_model_len, Some(1234));
    assert!(reg.cached("removed-long-ago", "m").is_none());
    let on_disk: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&cache).unwrap()).unwrap();
    assert_eq!(on_disk["base_urls"]["kept"], "http://127.0.0.1:1/v1");
    assert!(on_disk["providers"].get("removed-long-ago").is_none());
}

/// `roles.main` (or a `[models]` entry) naming an endpoint that is gone used to be returned as
/// the default model anyway, so nothing resolved: "No model is available", with a healthy
/// endpoint right there.
#[tokio::test]
async fn a_main_role_that_names_nothing_is_passed_over() {
    let b = serving("beta").await;
    let stale = settings(&[("b", &b.url)], |cfg| {
        cfg.roles = BTreeMap::from([("main".to_string(), "gone:model".to_string())]);
        cfg.models.insert(
            "orphan".into(),
            ModelToml { provider: Some("gone".into()), model: Some("model".into()), ..Default::default() },
        );
    });
    let reg = ModelRegistry::new(stale, Presets::builtin(), None);
    assert_eq!(reg.default_main(), None, "nothing is known before the first probe");
    reg.refresh().await;
    assert_eq!(reg.default_main().as_deref(), Some("b:beta"));
    let main = reg.resolve_role(ModelRole::Main, None).expect("a model");
    assert_eq!(main.model.model_id, "beta");
    // a thread still set to the removed endpoint's model
    let thread = reg.resolve_role(ModelRole::Main, Some("gone:model")).expect("a model");
    assert_eq!(thread.model.model_id, "beta");

    // a main role that does resolve is still what counts, served right now or not
    let set = settings(&[("b", &b.url)], |cfg| {
        cfg.roles = BTreeMap::from([("main".to_string(), "b:not-listed".to_string())]);
    });
    reg.update_settings(set);
    assert_eq!(reg.default_main().as_deref(), Some("b:not-listed"));
}
