//! Model registry: configured + discovered models across endpoints, role
//! resolution, capability cache (`~/.odex/models_cache.json`).

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

use serde::{Deserialize, Serialize};

use odex_config::{Presets, ResolvedModel, Settings};
use odex_protocol::*;

use crate::client::LlmClient;
use crate::discovery;
use crate::tokens::TokenEstimator;

/// Default window when nothing reports one.
pub const FALLBACK_CONTEXT_WINDOW: u32 = 32_768;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CachedModel {
    pub capabilities: Option<ModelCapabilities>,
    pub structured_output: Option<StructuredOutputMode>,
    pub max_model_len: Option<u32>,
    pub server_version: Option<String>,
    pub doctor_ran_at: Option<i64>,
    pub chars_per_token: Option<f64>,
    pub doctor: Option<DoctorReport>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ModelsCache {
    /// provider id → model id → cached facts
    #[serde(default)]
    pub providers: BTreeMap<String, BTreeMap<String, CachedModel>>,
    /// provider id → the base URL those facts were learned from. An id that now names another
    /// server starts over: what the old server could do says nothing about the new one.
    #[serde(default)]
    pub base_urls: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default)]
struct ProviderState {
    health: Option<EndpointHealth>,
    version: Option<String>,
    models: Vec<DiscoveredModel>,
    error: Option<String>,
    /// The probe that found this (see [`ModelRegistry::refresh`]).
    probe: u64,
}

// Keep pre-existing endpoints first for bare model IDs and the default role.
// A qualified model selection always takes precedence.
fn discovery_order(state: &BTreeMap<String, ProviderState>) -> impl Iterator<Item = (&String, &ProviderState)> {
    state
        .iter()
        .filter(|(id, _)| *id != odex_config::ROGUE_PROVIDER_ID)
        .chain(state.get_key_value(odex_config::ROGUE_PROVIDER_ID))
}

/// A resolved model ready to call.
#[derive(Clone)]
pub struct ModelHandle {
    pub model: ResolvedModel,
    pub client: Arc<LlmClient>,
    pub context_window: u32,
}

impl ModelHandle {
    pub fn key(&self) -> &str {
        &self.model.key
    }
}

struct TokenizerEntry {
    stamp: Option<(u64, Option<std::time::SystemTime>)>,
    loaded: Arc<OnceLock<crate::tokenizer::Loaded>>,
}

pub struct ModelRegistry {
    settings: RwLock<(Settings, Arc<Presets>)>,
    clients: RwLock<BTreeMap<String, Arc<LlmClient>>>,
    state: RwLock<BTreeMap<String, ProviderState>>,
    cache: RwLock<ModelsCache>,
    cache_path: Option<PathBuf>,
    cache_dirty: AtomicBool,
    cache_writer: Mutex<()>,
    secrets: RwLock<BTreeMap<String, String>>,
    /// Probes started so far: each `refresh` takes the next number.
    probes: AtomicU64,
    estimators: Mutex<HashMap<String, TokenEstimator>>,
    /// Single-flight loading per path and file revision, including failed loads.
    tokenizers: Mutex<HashMap<PathBuf, TokenizerEntry>>,
}

pub fn secret_key_for_provider(id: &str) -> String {
    format!("provider:{id}:api_key")
}

impl ModelRegistry {
    pub fn new(settings: Settings, presets: Presets, cache_path: Option<PathBuf>) -> Self {
        let cache = cache_path
            .as_ref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        let r = Self {
            settings: RwLock::new((settings, Arc::new(presets))),
            clients: RwLock::new(BTreeMap::new()),
            state: RwLock::new(BTreeMap::new()),
            cache: RwLock::new(cache),
            cache_path,
            cache_dirty: AtomicBool::new(false),
            cache_writer: Mutex::new(()),
            secrets: RwLock::new(BTreeMap::new()),
            probes: AtomicU64::new(0),
            estimators: Mutex::new(HashMap::new()),
            tokenizers: Mutex::new(HashMap::new()),
        };
        r.rebuild_clients();
        r
    }

    pub fn presets(&self) -> Arc<Presets> {
        self.settings.read().unwrap().1.clone()
    }

    pub fn settings(&self) -> Settings {
        self.settings.read().unwrap().0.clone()
    }

    pub fn update_settings(&self, settings: Settings) {
        self.update_catalog(settings, self.presets());
    }

    pub fn update_catalog(&self, settings: Settings, presets: Arc<Presets>) {
        let paths: std::collections::HashSet<_> =
            settings.models.values().filter_map(|m| m.tokenizer_path.clone()).collect();
        *self.settings.write().unwrap() = (settings, presets);
        self.rebuild_clients();
        self.tokenizers
            .lock()
            .unwrap()
            .retain(|path, entry| paths.contains(path) && !matches!(entry.loaded.get(), Some(Err(_))));
    }

    /// Replace the secrets. Returns whether an endpoint's API key changed: what the last probe
    /// found with the old key (an "unauthorized", say) is then out of date, so `refresh` again.
    pub fn set_secrets(&self, secrets: BTreeMap<String, String>) -> bool {
        *self.secrets.write().unwrap() = secrets;
        self.apply_secrets()
    }

    /// Set or clear one secret. Returns whether an endpoint's API key changed (see `set_secrets`).
    pub fn set_secret(&self, key: &str, value: Option<String>) -> bool {
        {
            let mut s = self.secrets.write().unwrap();
            match value {
                Some(v) if !v.is_empty() => {
                    s.insert(key.to_string(), v);
                }
                _ => {
                    s.remove(key);
                }
            }
        }
        self.apply_secrets()
    }

    fn apply_secrets(&self) -> bool {
        let secrets = self.secrets.read().unwrap();
        let mut changed = false;
        for (id, c) in self.clients.read().unwrap().iter() {
            let key = match secrets.get(&secret_key_for_provider(id)) {
                // Never forward a linked account key to an edited base URL.
                Some(_) if id == odex_config::ROGUE_PROVIDER_ID && c.provider.base_url != odex_config::ROGUE_API => {
                    None
                }
                Some(k) => Some(k.clone()),
                None => c.provider.api_key.clone(),
            };
            changed |= c.set_api_key(key);
        }
        changed
    }

    fn rebuild_clients(&self) {
        let guard = self.settings.read().unwrap();
        let settings = &guard.0;
        let mut clients = self.clients.write().unwrap();
        let mut next = BTreeMap::new();
        for (id, p) in &settings.providers {
            // keep the existing client (and its queue) when unchanged
            let keep = clients.get(id).filter(|c| &c.provider == p).cloned();
            let c = keep.unwrap_or_else(|| Arc::new(LlmClient::new(p.clone(), None)));
            next.insert(id.clone(), c);
        }
        // An endpoint that was removed, switched off or pointed at another server: what its last
        // probe found (its health, the models it listed) is true of nothing any more.
        let gone: Vec<String> = clients
            .iter()
            .filter(|(id, old)| match next.get(*id) {
                Some(new) => !new.provider.enabled || new.provider.base_url != old.provider.base_url,
                None => true,
            })
            .map(|(id, _)| id.clone())
            .collect();
        let urls: BTreeMap<String, String> =
            next.iter().map(|(id, c)| (id.clone(), c.provider.base_url.clone())).collect();
        *clients = next;
        drop(clients);
        drop(guard);
        if !gone.is_empty() {
            self.state.write().unwrap().retain(|id, _| !gone.contains(id));
            // ratios measured on those servers; the others are seeded again from the cache
            self.estimators.lock().unwrap().clear();
        }
        self.reconcile_cache(&urls);
        self.apply_secrets();
    }

    /// Keep the cache to the endpoints that exist, each as it is now. Entries of a removed
    /// endpoint go, and so do entries learned from another base URL: an id reused for a different
    /// server would otherwise inherit that server's context sizes and Doctor findings.
    fn reconcile_cache(&self, urls: &BTreeMap<String, String>) {
        let mut cache = self.cache.write().unwrap();
        let entries = cache.providers.len();
        cache.providers.retain(|id, _| urls.contains_key(id));
        for (id, url) in urls {
            // no URL on record: a cache from before they were recorded, taken as this endpoint's
            if cache.base_urls.get(id).is_some_and(|known| known != url) {
                cache.providers.remove(id);
            }
        }
        let changed = cache.providers.len() != entries || cache.base_urls != *urls;
        cache.base_urls = urls.clone();
        drop(cache);
        if changed {
            self.cache_dirty.store(true, Ordering::Release);
            self.save_cache();
        }
    }

    pub fn client(&self, provider_id: &str) -> Option<Arc<LlmClient>> {
        self.clients.read().unwrap().get(provider_id).cloned()
    }

    pub fn provider_ids(&self) -> Vec<String> {
        self.clients.read().unwrap().keys().cloned().collect()
    }

    /// Probe every enabled endpoint in parallel (`/v1/models`, `/health`, `/version`).
    ///
    /// Probes overlap (startup, a settings change, the Refresh button) and an answer only says
    /// what was true of the endpoint and key it was asked with. So an answer is dropped when the
    /// endpoint was removed or redefined or its key changed while it was on its way (whoever
    /// changed that probes again), and when a probe started later has already answered.
    pub async fn refresh(&self) {
        let probe = self.probes.fetch_add(1, Ordering::SeqCst) + 1;
        let clients: Vec<(String, Arc<LlmClient>, u64)> = self
            .clients
            .read()
            .unwrap()
            .iter()
            .filter(|(_, c)| c.provider.enabled)
            .map(|(k, v)| (k.clone(), v.clone(), v.key_generation()))
            .collect();
        let futs = clients.into_iter().map(|(id, c, key)| async move {
            let p = discovery::probe(&c).await;
            (id, c, key, p)
        });
        let results = futures::future::join_all(futs).await;
        let current = self.clients.read().unwrap().clone();
        let mut state = self.state.write().unwrap();
        let mut cache = self.cache.write().unwrap();
        for (id, client, key, p) in results {
            let asked_as_it_is_now =
                current.get(&id).is_some_and(|c| Arc::ptr_eq(c, &client)) && client.key_generation() == key;
            let newer_answer_known = state.get(&id).is_some_and(|s| s.probe > probe);
            if !asked_as_it_is_now || newer_answer_known {
                continue;
            }
            let health = if !p.reachable {
                EndpointHealth::Unreachable
            } else if p.error.is_some() || p.healthy == Some(false) {
                EndpointHealth::Degraded
            } else {
                EndpointHealth::Healthy
            };
            for m in &p.models {
                let entry = cache.providers.entry(id.clone()).or_default().entry(m.id.clone()).or_insert_with(|| {
                    self.cache_dirty.store(true, Ordering::Release);
                    CachedModel::default()
                });
                if m.max_model_len.is_some() && entry.max_model_len != m.max_model_len {
                    entry.max_model_len = m.max_model_len;
                    self.cache_dirty.store(true, Ordering::Release);
                }
                if p.version.is_some() && p.version != entry.server_version {
                    entry.server_version = p.version.clone();
                    self.cache_dirty.store(true, Ordering::Release);
                }
            }
            state.insert(
                id,
                ProviderState { health: Some(health), version: p.version, models: p.models, error: p.error, probe },
            );
        }
        drop(state);
        drop(cache);
        self.save_cache();
    }

    pub fn save_cache(&self) {
        use std::io::Write;
        let Some(path) = &self.cache_path else { return };
        // Take a fresh snapshot *after* acquiring the writer lock. A slow write
        // must never replace a newer probe or truncate the last good cache.
        let _writer = self.cache_writer.lock().unwrap();
        if !self.cache_dirty.swap(false, Ordering::AcqRel) {
            return;
        }
        let persist = || -> std::io::Result<()> {
            let bytes = serde_json::to_vec_pretty(&*self.cache.read().unwrap())?;
            let dir = path.parent().unwrap_or_else(|| std::path::Path::new("."));
            let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
            tmp.write_all(&bytes)?;
            tmp.persist(path).map_err(|e| e.error)?;
            Ok(())
        };
        if let Err(e) = persist() {
            self.cache_dirty.store(true, Ordering::Release);
            tracing::warn!("could not write the models cache: {e}");
        }
    }

    pub fn record_doctor(&self, report: &DoctorReport) {
        {
            let mut cache = self.cache.write().unwrap();
            let e = cache
                .providers
                .entry(report.provider_id.clone())
                .or_default()
                .entry(report.model_id.clone())
                .or_default();
            e.capabilities = Some(report.inferred_capabilities);
            e.doctor_ran_at = Some(report.ran_at);
            e.server_version = report.server_version.clone().or(e.server_version.clone());
            let structured_ok =
                report.checks.iter().any(|c| c.id == "structuredOutput" && c.status == CheckStatus::Pass);
            e.structured_output =
                Some(if structured_ok { StructuredOutputMode::JsonSchema } else { StructuredOutputMode::None });
            e.doctor = Some(report.clone());
            self.cache_dirty.store(true, Ordering::Release);
        }
        self.save_cache();
    }

    pub fn cached(&self, provider: &str, model: &str) -> Option<CachedModel> {
        self.cache.read().unwrap().providers.get(provider).and_then(|m| m.get(model)).cloned()
    }

    fn discovered_len(&self, provider: &str, model_id: &str) -> Option<u32> {
        let st = self.state.read().unwrap();
        st.get(provider)
            .and_then(|s| s.models.iter().find(|m| m.id == model_id))
            .and_then(|m| m.max_model_len)
            .or_else(|| self.cached(provider, model_id).and_then(|c| c.max_model_len))
    }

    pub fn chat_message_limit(&self, model: &ResolvedModel) -> Option<usize> {
        let state = self.state.read().unwrap();
        state
            .get(&model.provider_id)?
            .models
            .iter()
            .find(|m| m.id == model.model_id)?
            .max_chat_messages
            .map(|n| n as usize)
    }

    /// Models a reachable endpoint currently lists (`None` when it was never
    /// probed, is unreachable, or listed nothing).
    pub fn served_models(&self, provider: &str) -> Option<Vec<DiscoveredModel>> {
        let st = self.state.read().unwrap();
        let s = st.get(provider)?;
        if matches!(s.health, None | Some(EndpointHealth::Unreachable)) || s.models.is_empty() {
            return None;
        }
        Some(s.models.clone())
    }

    fn is_discovered(&self, provider: &str, model_id: &str) -> bool {
        self.state.read().unwrap().get(provider).map(|s| s.models.iter().any(|m| m.id == model_id)).unwrap_or(false)
    }

    /// Apply cached Doctor findings unless config pinned them explicitly.
    fn with_cache(&self, mut m: ResolvedModel) -> ResolvedModel {
        let guard = self.settings.read().unwrap();
        let settings = &guard.0;
        let raw = settings.raw.models.get(&m.key);
        if let Some(c) = self.cached(&m.provider_id, &m.model_id) {
            if raw.and_then(|r| r.capabilities).is_none() {
                if let Some(caps) = c.capabilities {
                    // Doctor can only *downgrade* tools/parallel or *detect* vision/reasoning
                    m.capabilities = ModelCapabilities {
                        tools: m.capabilities.tools && caps.tools,
                        parallel_tools: m.capabilities.parallel_tools && caps.parallel_tools,
                        vision: caps.vision,
                        reasoning: m.capabilities.reasoning || caps.reasoning,
                    };
                }
            }
            if raw.and_then(|r| r.structured_output).is_none() {
                if let Some(so) = c.structured_output {
                    m.structured_output = so;
                }
            }
        }
        m
    }

    /// Resolve a model key: `[models.<key>]`, `provider:model_id`, or a bare
    /// served model id on any endpoint.
    pub fn resolve(&self, key: &str) -> Option<ModelHandle> {
        let (settings, presets) = self.settings.read().unwrap().clone();
        let m = if let Some(m) = settings.models.get(key) {
            m.clone()
        } else if let Some((prov, id)) = key.split_once(':').filter(|(p, _)| settings.providers.contains_key(*p)) {
            settings
                .models
                .values()
                .find(|m| m.provider_id == prov && m.model_id == id)
                .cloned()
                .unwrap_or_else(|| ResolvedModel::discovered(prov, id, &presets))
        } else if let Some(m) = settings.models.values().find(|m| m.model_id == key) {
            m.clone()
        } else {
            let st = self.state.read().unwrap();
            let prov = discovery_order(&st)
                .find(|(p, s)| {
                    s.models.iter().any(|d| d.id == key) && !settings.hidden_models.contains(&format!("{p}:{key}"))
                })
                .map(|(p, _)| p.clone())?;
            ResolvedModel::discovered(&prov, key, &presets)
        };
        let m = self.with_cache(m);
        let client = self.client(&m.provider_id)?;
        let context_window = m
            .context_window
            .or_else(|| self.discovered_len(&m.provider_id, &m.model_id))
            .unwrap_or(FALLBACK_CONTEXT_WINDOW);
        Some(ModelHandle { model: m, client, context_window })
    }

    /// Model for a role, with an optional per-thread override for `main`.
    pub fn resolve_role(&self, role: ModelRole, thread_main: Option<&str>) -> Option<ModelHandle> {
        if role == ModelRole::Main {
            if let Some(k) = thread_main {
                if let Some(h) = self.resolve(k) {
                    return Some(h);
                }
            }
        }
        let settings = self.settings.read().unwrap().0.clone();
        if let Some(k) = settings.roles.get(&role) {
            if let Some(h) = self.resolve(k) {
                return Some(h);
            }
        }
        if role != ModelRole::Main {
            if let Some(k) = thread_main {
                if let Some(h) = self.resolve(k) {
                    return Some(h);
                }
            }
        }
        self.default_main().and_then(|k| self.resolve(&k))
    }

    /// The model used when nothing else names one: the `main` role, else the first configured
    /// model, else the first discovered chat model. A name that resolves to nothing (its endpoint
    /// was removed, say) is passed over, so one stale name does not leave Odex without a model.
    pub fn default_main(&self) -> Option<String> {
        let (role, configured, hidden) = {
            let guard = self.settings.read().unwrap();
            let settings = &guard.0;
            (
                settings.roles.get(&ModelRole::Main).cloned(),
                settings.models.keys().cloned().collect::<Vec<_>>(),
                settings.hidden_models.clone(),
            )
        };
        if let Some(k) = role.into_iter().chain(configured).find(|k| self.resolve(k).is_some()) {
            return Some(k);
        }
        let st = self.state.read().unwrap();
        for (p, s) in discovery_order(&st) {
            if !self.clients.read().unwrap().contains_key(p) {
                continue;
            }
            if let Some(m) = s
                .models
                .iter()
                .find(|m| !m.id.to_lowercase().contains("embed") && !hidden.contains(&format!("{p}:{}", m.id)))
            {
                return Some(format!("{p}:{}", m.id));
            }
        }
        None
    }

    /// Models an endpoint serves right now that `hidden_models` keeps out of the list, as
    /// `(endpoint id, model id)`. When nothing else is left to run on, these are what to offer.
    pub fn hidden_served(&self) -> Vec<(String, String)> {
        let settings = self.settings.read().unwrap().0.clone();
        let st = self.state.read().unwrap();
        let clients = self.clients.read().unwrap();
        st.iter()
            .filter(|(p, _)| clients.contains_key(*p))
            .flat_map(|(p, s)| s.models.iter().map(move |m| (p.clone(), m.id.clone())))
            .filter(|(p, id)| settings.hidden_models.contains(&format!("{p}:{id}")))
            // a `[models]` entry lists its model whatever `hidden_models` says
            .filter(|(p, id)| !settings.models.values().any(|m| &m.provider_id == p && &m.model_id == id))
            .collect()
    }

    pub fn list(&self) -> Vec<ModelInfo> {
        let (settings, presets) = self.settings.read().unwrap().clone();
        let mut out: Vec<ModelInfo> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let roles_for = |key: &str, model_id: &str, provider: &str| -> Vec<ModelRole> {
            settings
                .roles
                .iter()
                .filter(|(_, v)| v.as_str() == key || v.as_str() == model_id || **v == format!("{provider}:{model_id}"))
                .map(|(r, _)| *r)
                .collect()
        };
        let mk = |m: ResolvedModel, available: bool, this: &Self| -> ModelInfo {
            let m = this.with_cache(m);
            let window = m
                .context_window
                .or_else(|| this.discovered_len(&m.provider_id, &m.model_id))
                .unwrap_or(FALLBACK_CONTEXT_WINDOW);
            let mut efforts: Vec<ReasoningEffort> = m.effort_map().keys().copied().collect();
            efforts.sort();
            ModelInfo {
                thinking_levels: m.thinking_levels(),
                thinking: m.thinking_kind().to_string(),
                thinking_control: m.thinking,
                keeps_thinking: m.reasoning_history == ReasoningHistory::All,
                roles: roles_for(&m.key, &m.model_id, &m.provider_id),
                key: m.key.clone(),
                provider_id: m.provider_id.clone(),
                model_id: m.model_id.clone(),
                display_name: m.display_name.clone(),
                context_window: window,
                max_output_tokens: m.max_output_tokens,
                capabilities: m.capabilities,
                tool_profile: m.tool_profile,
                efforts,
                default_effort: m.default_effort,
                available,
                preset: m.preset.clone(),
            }
        };
        for m in settings.models.values() {
            seen.insert((m.provider_id.clone(), m.model_id.clone()));
            let avail = self.is_discovered(&m.provider_id, &m.model_id);
            out.push(mk(m.clone(), avail, self));
        }
        let st = self.state.read().unwrap().clone();
        for (p, s) in st.iter() {
            for d in &s.models {
                if settings.hidden_models.contains(&format!("{p}:{}", d.id)) {
                    continue;
                }
                if seen.insert((p.clone(), d.id.clone())) {
                    out.push(mk(ResolvedModel::discovered(p, &d.id, &presets), true, self));
                }
            }
        }
        out
    }

    pub fn providers(&self) -> Vec<ProviderInfo> {
        let st = self.state.read().unwrap();
        self.clients
            .read()
            .unwrap()
            .iter()
            .map(|(id, c)| {
                let s = st.get(id).cloned().unwrap_or_default();
                ProviderInfo {
                    id: id.clone(),
                    name: c.provider.name.clone(),
                    base_url: c.provider.base_url.clone(),
                    wire_api: c.provider.wire_api,
                    enabled: c.provider.enabled,
                    has_api_key: c.has_api_key(),
                    health: s.health.unwrap_or(EndpointHealth::Unknown),
                    version: s.version,
                    models: s.models,
                    max_concurrent_requests: c.provider.max_concurrent_requests,
                    in_flight: c.stats.in_flight.load(std::sync::atomic::Ordering::Relaxed),
                    queued: c.stats.queued.load(std::sync::atomic::Ordering::Relaxed),
                    error: s.error,
                }
            })
            .collect()
    }

    /// Per-model estimator: a chars-per-token ratio calibrated from usage over time, and the
    /// model's own tokenizer for text when `tokenizer_path` names one that loads.
    pub fn estimator(&self, key: &str) -> TokenEstimator {
        let known = self.estimators.lock().unwrap().get(key).cloned();
        let est = match known {
            Some(e) => e,
            None => {
                let ratio = self
                    .resolve(key)
                    .and_then(|h| self.cached(&h.model.provider_id, &h.model.model_id))
                    .and_then(|c| c.chars_per_token);
                let fresh = ratio.map(TokenEstimator::with_ratio).unwrap_or_default();
                self.estimators.lock().unwrap().entry(key.to_string()).or_insert(fresh).clone()
            }
        };
        est.with_counter(self.tokenizer(key).and_then(Result::ok))
    }

    /// The tokenizer configured for a model, loaded on first use: `None` without
    /// `tokenizer_path`, an error when the file cannot be used (token counts are then
    /// estimated, as they are without one).
    pub fn tokenizer(&self, key: &str) -> Option<crate::tokenizer::Loaded> {
        let path = self.settings.read().unwrap().0.models.get(key).and_then(|m| m.tokenizer_path.clone())?;
        let file = crate::tokenizer::tokenizer_file(&path);
        let stamp = file.metadata().ok().map(|m| (m.len(), m.modified().ok()));
        let slot = {
            let mut loaded = self.tokenizers.lock().unwrap();
            let entry = loaded.entry(path).or_insert_with(|| TokenizerEntry { stamp, loaded: Default::default() });
            if entry.stamp != stamp {
                *entry = TokenizerEntry { stamp, loaded: Default::default() };
            }
            entry.loaded.clone()
        };
        Some(
            slot.get_or_init(|| {
                let t = crate::tokenizer::load(&file);
                if let Err(e) = &t {
                    tracing::warn!(
                        model = key,
                        "tokenizer_path could not be used, estimating token counts instead: {e}"
                    );
                }
                t
            })
            .clone(),
        )
    }

    pub fn calibrate(&self, key: &str, chars: usize, tokens: u32) {
        let ratio = {
            let mut e = self.estimators.lock().unwrap();
            let est = e.entry(key.to_string()).or_default();
            est.calibrate(chars, tokens);
            est.ratio()
        };
        if let Some(h) = self.resolve(key) {
            let mut cache = self.cache.write().unwrap();
            let entry = cache
                .providers
                .entry(h.model.provider_id.clone())
                .or_default()
                .entry(h.model.model_id.clone())
                .or_default();
            if entry.chars_per_token != Some(ratio) {
                entry.chars_per_token = Some(ratio);
                self.cache_dirty.store(true, Ordering::Release);
            }
        }
    }
}

#[cfg(all(test, feature = "hf-tokenizer"))]
mod tokenizer_tests {
    use super::*;

    const TOKENIZER: &str = r#"{
      "version": "1.0", "truncation": null, "padding": null, "added_tokens": [],
      "normalizer": null, "pre_tokenizer": { "type": "Whitespace" }, "post_processor": null, "decoder": null,
      "model": { "type": "WordLevel", "vocab": { "[UNK]": 0, "hello": 1 }, "unk_token": "[UNK]" }
    }"#;

    fn registry(dir: &std::path::Path, tokenizer: &str) -> ModelRegistry {
        use odex_protocol::config_types::{ConfigToml, ModelProviderToml, ModelToml};
        let mut cfg = ConfigToml::default();
        cfg.model_providers.insert(
            "local".into(),
            ModelProviderToml { base_url: Some("http://127.0.0.1:1/v1".into()), ..Default::default() },
        );
        let model = |id: &str, tokenizer_path: Option<String>| ModelToml {
            provider: Some("local".into()),
            model: Some(id.into()),
            tokenizer_path,
            ..Default::default()
        };
        cfg.models.insert("exact".into(), model("m", Some(dir.join(tokenizer).to_string_lossy().into_owned())));
        cfg.models.insert("plain".into(), model("n", None));
        let presets = Presets::builtin();
        let home = odex_config::OdexHome::at(dir.join("home"));
        ModelRegistry::new(Settings::resolve(&cfg, &presets, &home), presets, None)
    }

    #[test]
    fn cache_persists_changes_and_retries_failed_writes() {
        let dir = tempfile::tempdir().unwrap();
        let mut reg = registry(dir.path(), "missing.json");
        let path = dir.path().join("settings").join("models_cache.json");
        reg.cache_path = Some(path.clone());
        reg.calibrate("exact", 8000, 1000);
        reg.save_cache();
        assert!(reg.cache_dirty.load(Ordering::Acquire));
        std::fs::create_dir(path.parent().unwrap()).unwrap();
        reg.save_cache();
        let cache: ModelsCache = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert!(cache.providers["local"]["m"].chars_per_token.is_some());
        assert!(!reg.cache_dirty.load(Ordering::Acquire));
        // A clean save must not overwrite another process's changes.
        std::fs::write(&path, "{}").unwrap();
        reg.save_cache();
        assert_eq!(std::fs::read_to_string(path).unwrap(), "{}");
    }

    #[test]
    fn a_model_with_tokenizer_path_counts_exactly() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("tokenizer.json"), TOKENIZER).unwrap();
        let reg = registry(dir.path(), "tokenizer.json");

        let exact = reg.estimator("exact");
        assert!(exact.is_exact() && matches!(reg.tokenizer("exact"), Some(Ok(_))));
        // 60 words of 1 character: the ratio would say about 36, the tokenizer says 60
        let text = "a ".repeat(60);
        assert_eq!(exact.text(&text), 60);
        let plain = reg.estimator("plain");
        assert!(!plain.is_exact() && reg.tokenizer("plain").is_none());
        assert!(plain.text(&text) < 60);

        // calibration from usage keeps the ratio moving and the tokenizer attached, also when
        // it arrives before the estimator was first asked for
        reg.calibrate("exact", 8000, 1000);
        let again = reg.estimator("exact");
        assert!(again.is_exact());
        assert!(again.ratio() > exact.ratio(), "{} vs {}", again.ratio(), exact.ratio());
        let fresh = registry(dir.path(), "tokenizer.json");
        fresh.calibrate("exact", 8000, 1000);
        assert_eq!(fresh.estimator("exact").text(&text), 60);
    }

    #[test]
    fn an_unusable_tokenizer_falls_back_to_the_ratio() {
        let dir = tempfile::tempdir().unwrap();
        let reg = registry(dir.path(), "missing.json");
        let est = reg.estimator("exact");
        assert!(!est.is_exact());
        assert!(est.text("hello hello hello") > 0);
        let why = reg.tokenizer("exact").expect("a path is configured").err().expect("it does not load");
        assert!(why.contains("missing.json"), "{why}");
        // Repairing a missing or broken file takes effect without a settings reload.
        std::fs::write(dir.path().join("missing.json"), TOKENIZER).unwrap();
        assert!(reg.estimator("exact").is_exact());
        std::fs::write(dir.path().join("missing.json"), "invalid").unwrap();
        assert!(!reg.estimator("exact").is_exact());
        std::fs::write(dir.path().join("missing.json"), TOKENIZER).unwrap();
        reg.update_settings(reg.settings());
        assert!(reg.estimator("exact").is_exact());
    }
}
