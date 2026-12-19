//! Model presets (`presets/models.toml`, embedded at build time, plus an
//! optional user override file `~/.odex/presets.toml`).

use std::collections::BTreeMap;
use std::path::Path;

use odex_protocol::config_types::ModelToml;
use odex_protocol::PresetInfo;
use serde::Deserialize;

const BUILTIN: &str = include_str!("../../../presets/models.toml");

#[derive(Debug, Clone, Deserialize)]
struct PresetFile {
    #[serde(default)]
    presets: BTreeMap<String, PresetToml>,
}

#[derive(Debug, Clone, Deserialize)]
struct PresetToml {
    display_name: String,
    #[serde(default)]
    family: String,
    #[serde(default, rename = "match")]
    match_patterns: Vec<String>,
    #[serde(default)]
    serve: String,
    #[serde(default)]
    notes: Option<String>,
    #[serde(default)]
    settings: ModelToml,
}

#[derive(Debug, Clone)]
pub struct Presets {
    list: Vec<PresetInfo>,
}

impl Presets {
    pub fn builtin() -> Self {
        Self::parse(BUILTIN).expect("built-in presets/models.toml must parse")
    }

    /// Built-ins with user overrides merged on top (same id replaces).
    pub fn load(user_file: &Path) -> Self {
        let mut p = Self::builtin();
        if let Ok(text) = std::fs::read_to_string(user_file) {
            match Self::parse(&text) {
                Ok(user) => {
                    for u in user.list {
                        if let Some(existing) = p.list.iter_mut().find(|x| x.id == u.id) {
                            *existing = u;
                        } else {
                            // user presets take precedence when matching
                            p.list.insert(0, u);
                        }
                    }
                }
                Err(e) => tracing::warn!("ignoring {}: {e}", user_file.display()),
            }
        }
        p
    }

    pub fn parse(text: &str) -> anyhow::Result<Self> {
        let file: PresetFile = toml::from_str(text)?;
        // Keep the file order: toml BTreeMap sorts keys, so re-read order from the text.
        let mut order: Vec<String> = Vec::new();
        for line in text.lines() {
            let l = line.trim();
            if let Some(rest) = l.strip_prefix("[presets.") {
                let id = rest.trim_end_matches(']').split('.').next().unwrap_or("").to_string();
                if !id.is_empty() && !order.contains(&id) {
                    order.push(id);
                }
            }
        }
        let mut list = Vec::new();
        for id in order {
            if let Some(p) = file.presets.get(&id) {
                list.push(PresetInfo {
                    id: id.clone(),
                    display_name: p.display_name.clone(),
                    family: p.family.clone(),
                    match_patterns: p.match_patterns.clone(),
                    serve_command: p.serve.clone(),
                    notes: p.notes.clone(),
                    settings: p.settings.clone(),
                });
            }
        }
        Ok(Self { list })
    }

    pub fn all(&self) -> &[PresetInfo] {
        &self.list
    }

    pub fn get(&self, id: &str) -> Option<&PresetInfo> {
        self.list.iter().find(|p| p.id == id)
    }

    /// First preset whose glob matches the served model id (case-insensitive).
    pub fn match_model(&self, model_id: &str) -> Option<&PresetInfo> {
        let lower = model_id.to_lowercase();
        self.list
            .iter()
            .find(|p| p.match_patterns.iter().any(|pat| wildmatch::WildMatch::new(&pat.to_lowercase()).matches(&lower)))
    }

    pub fn generic(&self) -> Option<&PresetInfo> {
        self.get("generic")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_parses_and_matches() {
        let p = Presets::builtin();
        assert!(p.all().len() >= 10);
        assert_eq!(p.match_model("Qwen/Qwen3-Coder-30B-A3B-Instruct").unwrap().id, "qwen3-coder");
        assert_eq!(p.match_model("openai/gpt-oss-120b").unwrap().id, "gpt-oss");
        assert_eq!(p.match_model("zai-org/GLM-4.5-Air").unwrap().id, "glm-4_5");
        assert_eq!(p.match_model("zai-org/GLM-4.7-FP8").unwrap().id, "glm-4_7");
        assert_eq!(p.match_model("zai-org/GLM-4.5V").unwrap().id, "glm-4v");
        assert_eq!(p.match_model("Qwen/Qwen3-30B-A3B-Instruct-2507").unwrap().id, "qwen3-instruct");
        assert_eq!(p.match_model("Qwen/Qwen3-30B-A3B-Thinking-2507").unwrap().id, "qwen3-thinking");
        assert_eq!(p.match_model("Qwen/Qwen3-32B-AWQ").unwrap().id, "qwen3-hybrid");
        assert_eq!(p.match_model("Qwen/Qwen3.6-35B-A3B").unwrap().id, "qwen3_5");
        assert_eq!(p.match_model("Qwen/Qwen3-Coder-Next").unwrap().id, "qwen3-coder-next");
        assert_eq!(p.match_model("moonshotai/Kimi-K2-Thinking").unwrap().id, "kimi-k2-thinking");
        assert_eq!(p.match_model("moonshotai/Kimi-K2-Instruct-0905").unwrap().id, "kimi-k2");
        assert_eq!(p.match_model("deepseek-ai/DeepSeek-V3.2").unwrap().id, "deepseek-v3_2");
        assert_eq!(p.match_model("deepseek-ai/DeepSeek-V3.1-Terminus").unwrap().id, "deepseek-v3_1");
        assert_eq!(p.match_model("mistralai/Devstral-Small-2507").unwrap().id, "devstral");
        assert_eq!(p.match_model("Qwen/Qwen3-VL-8B-Instruct").unwrap().id, "qwen3-vl");
        // newer families: the more specific preset wins over the family's older one
        for (model, preset) in [
            ("thinkingmachines/Inkling-2-Small", "inkling"),
            ("thinkingmachines/Inkling-2-Mini", "inkling"),
            ("thinkingmachines/Inkling-NVFP4", "inkling"),
            ("google/gemma-4-31B-it", "gemma-4"),
            ("moonshotai/Kimi-K3", "kimi-k3"),
            ("moonshotai/Kimi-K3.1-Pro", "kimi-k3"),
            ("moonshotai/Kimi-K2.7-Code", "kimi-k2-thinking"),
            ("zai-org/GLM-5.3-Flash", "glm-5_3"),
            ("zai-org/GLM-5.1", "glm-4_7"),
            ("MiniMaxAI/MiniMax-M3", "minimax-m3"),
            ("MiniMaxAI/MiniMax-M3.1-Flash", "minimax-m3_1"),
            ("MiniMaxAI/MiniMax-M2.7", "minimax-m2"),
            ("deepseek-ai/DeepSeek-V4.1-Flash-1017", "deepseek-v4_1"),
            ("deepseek-ai/DeepSeek-V4-Flash-0731", "deepseek-v4"),
            ("tencent/Hy4-FP8", "hy4"),
            ("Qwen/Qwen4-35B-A3B-FP8", "qwen4"),
            ("qwen4-35b-a3b-iq8r", "qwen4"),
            ("meta-models/Muse-Glimmer-1.5-30B", "muse-glimmer-1_5"),
            ("meta-models/Muse-Glimmer-1.5-30B-NVFP4", "muse-glimmer-1_5"),
            ("Muse-Glimmer-1.5-30B-INT4-Q4_K.gguf", "muse-glimmer-1_5"),
            ("glimmer_1_5", "muse-glimmer-1_5"),
        ] {
            assert_eq!(p.match_model(model).unwrap().id, preset, "{model}");
        }
        // Muse Glimmer 1.0 takes its effort from a system prompt line, not from the request
        assert!(p.match_model("meta-models/Muse-Glimmer-30B").is_none());
        assert_eq!(p.get("inkling").unwrap().settings.tool_call_format.as_deref(), Some("inkling"));
        assert_eq!(p.get("deepseek-v4").unwrap().settings.tool_call_format.as_deref(), Some("deepseek_v4"));
        assert!(p.match_model("totally-unknown").is_none());
        assert!(p.generic().is_some());
        // every preset has serve flags with prefix caching
        for preset in p.all() {
            assert!(preset.serve_command.contains("--enable-prefix-caching"), "{}", preset.id);
            // non-thinking presets must not set a reasoning parser
            if !preset.settings.capabilities.and_then(|c| c.reasoning).unwrap_or(false) {
                assert!(!preset.serve_command.contains("--reasoning-parser"), "{}", preset.id);
            }
        }
    }

    #[test]
    fn effort_maps_present() {
        let p = Presets::builtin();
        let q = p.get("qwen3-hybrid").unwrap();
        assert!(q.settings.reasoning_effort_map.contains_key("none"));
    }

    /// The thinking modes each preset family ends up with (efforts that send the same request
    /// are one mode).
    #[test]
    fn thinking_modes_per_preset() {
        let p = Presets::builtin();
        let modes = |model: &str| -> (String, Vec<String>) {
            let r = crate::ResolvedModel::discovered("gpu", model, &p);
            (r.thinking_kind().to_string(), r.thinking_levels().into_iter().map(|l| l.label).collect())
        };
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(modes("Qwen/Qwen4-35B-A3B-FP8"), ("levels".into(), s(&["Off", "Low", "High", "Extra high"])));
        assert_eq!(modes("Qwen/Qwen3.6-35B-A3B"), ("toggle".into(), s(&["Off", "On"])));
        assert_eq!(modes("zai-org/GLM-5.3"), ("levels".into(), s(&["Low", "High", "Max"])));
        assert_eq!(modes("Qwen/Qwen3-Coder-30B-A3B-Instruct"), ("none".into(), vec![]));
        assert_eq!(modes("Qwen/Qwen3-30B-A3B-Thinking-2507"), ("always".into(), vec![]));
        // Qwen4: thinking off also switches to the vendor's non-thinking sampling
        let q4 = crate::ResolvedModel::discovered("gpu", "qwen4-35b-a3b-iq8r", &p);
        let off = q4.effort_body(odex_protocol::ReasoningEffort::None).unwrap();
        assert_eq!(off["reasoning_effort"], "none");
        assert_eq!(off["chat_template_kwargs"]["enable_thinking"], false);
        assert_eq!(off["temperature"], 0.7);
        assert_eq!(q4.default_effort, Some(odex_protocol::ReasoningEffort::High));
        assert_eq!(q4.reasoning_history, odex_protocol::ReasoningHistory::All);
        assert!(q4.thinks_at(None) && !q4.thinks_at(Some(odex_protocol::ReasoningEffort::None)));
        // Muse Glimmer 1.5: four strengths and no off switch. Its chat template raises an error
        // for any other value, so the efforts below `low` send `low`.
        use odex_protocol::ReasoningEffort as E;
        assert_eq!(
            modes("meta-models/Muse-Glimmer-1.5-30B"),
            ("levels".into(), s(&["Low", "Medium", "High", "Extra high"]))
        );
        let mg = crate::ResolvedModel::discovered("gpu", "meta-models/Muse-Glimmer-1.5-30B", &p);
        for (effort, sent) in [
            (E::None, "low"),
            (E::Minimal, "low"),
            (E::Low, "low"),
            (E::Medium, "medium"),
            (E::High, "high"),
            (E::Xhigh, "xhigh"),
        ] {
            let body = mg.effort_body(effort).unwrap();
            assert_eq!(body["reasoning_effort"], sent, "{effort:?}");
            assert_eq!(body["chat_template_kwargs"]["reasoning_effort"], sent, "{effort:?}");
            assert!(mg.thinks_at(Some(effort)), "{effort:?}");
        }
        assert_eq!(mg.default_effort, Some(E::Xhigh));
        let levels = mg.thinking_levels();
        assert!(levels.iter().all(|l| !l.off));
        assert_eq!(levels[0].efforts, [E::None, E::Minimal, E::Low]);
        assert_eq!(levels[3].effort, E::Xhigh);
        // every preset's modes are selectable: each mode's effort is one the preset maps
        for preset in p.all() {
            let m = odex_protocol::config_types::ModelToml { preset: Some(preset.id.clone()), ..Default::default() };
            let r = crate::ResolvedModel::from_toml("m", &m, &p, "gpu");
            for l in r.thinking_levels() {
                assert!(l.efforts.contains(&l.effort), "{}", preset.id);
            }
        }
    }
}
