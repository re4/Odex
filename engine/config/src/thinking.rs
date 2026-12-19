//! Thinking modes: how a model's reasoning is switched off, on, or to a level, and which modes
//! to offer for it.
//!
//! A model's `reasoning_effort_map` says what to merge into the request for each effort. Models
//! differ in how many *different* requests that makes: a Qwen3 has an on/off switch, so its six
//! efforts are two modes; a Qwen4 has four (off, low, high, extra high); a thinking-only model
//! has none to choose from. [`levels`] folds the efforts into those modes.
//!
//! A model without a map can name a [`ThinkingControl`] instead (`thinking = "enable_thinking"`),
//! and a model that reasons but has neither gets the `reasoning_effort` request field, which
//! vLLM 0.30+ understands for every reasoning parser.

use std::collections::BTreeMap;

use odex_protocol::{ReasoningEffort, ThinkingControl, ThinkingLevel};
use serde_json::{json, Value};

type EffortMap = BTreeMap<ReasoningEffort, Value>;

const OFF: [ReasoningEffort; 2] = [ReasoningEffort::None, ReasoningEffort::Minimal];
const ON: [ReasoningEffort; 4] =
    [ReasoningEffort::Low, ReasoningEffort::Medium, ReasoningEffort::High, ReasoningEffort::Xhigh];

/// The effort map a control stands for (empty for `auto`, `none` and `always`).
pub fn control_map(control: ThinkingControl) -> EffortMap {
    let mut m = EffortMap::new();
    match control {
        ThinkingControl::Auto | ThinkingControl::None | ThinkingControl::Always => {}
        ThinkingControl::EnableThinking | ThinkingControl::Thinking => {
            let key = if control == ThinkingControl::Thinking { "thinking" } else { "enable_thinking" };
            for e in OFF {
                m.insert(e, json!({"chat_template_kwargs": {key: false}}));
            }
            for e in ON {
                m.insert(e, json!({"chat_template_kwargs": {key: true}}));
            }
        }
        ThinkingControl::ReasoningEffort => {
            // `enable_thinking` rides along for servers that do not derive it from the effort
            m.insert(
                ReasoningEffort::None,
                json!({"reasoning_effort": "none", "chat_template_kwargs": {"enable_thinking": false}}),
            );
            for e in [ReasoningEffort::Low, ReasoningEffort::Medium, ReasoningEffort::High] {
                m.insert(e, json!({"reasoning_effort": e.as_str(), "chat_template_kwargs": {"enable_thinking": true}}));
            }
        }
        ThinkingControl::TemplateEffort => {
            m.insert(
                ReasoningEffort::None,
                json!({"chat_template_kwargs": {"reasoning_effort": "none", "enable_thinking": false}}),
            );
            for e in [ReasoningEffort::Low, ReasoningEffort::Medium, ReasoningEffort::High] {
                m.insert(e, json!({"chat_template_kwargs": {"reasoning_effort": e.as_str()}}));
            }
        }
    }
    m
}

/// A request field wherever a mapping may carry it: top level or `chat_template_kwargs`.
fn field<'a>(mapping: &'a Value, key: &str) -> Option<&'a Value> {
    mapping.get("chat_template_kwargs").and_then(|k| k.get(key)).or_else(|| mapping.get(key))
}

/// Does this request mapping switch thinking off?
pub fn is_off(mapping: &Value) -> bool {
    let flag_off = |k: &str| field(mapping, k).and_then(Value::as_bool) == Some(false);
    let zero = |k: &str| field(mapping, k).and_then(Value::as_i64) == Some(0);
    let word = |k: &str, words: &[&str]| field(mapping, k).and_then(Value::as_str).is_some_and(|v| words.contains(&v));
    flag_off("enable_thinking")
        || flag_off("thinking")
        || zero("thinking_budget")
        || zero("thinking_token_budget")
        || word("reasoning_effort", &["none", "off", "no_think"])
        || word("thinking_mode", &["disabled", "off"])
}

fn effort_name(e: ReasoningEffort) -> &'static str {
    match e {
        ReasoningEffort::None => "None",
        ReasoningEffort::Minimal => "Minimal",
        ReasoningEffort::Low => "Low",
        ReasoningEffort::Medium => "Medium",
        ReasoningEffort::High => "High",
        ReasoningEffort::Xhigh => "Extra high",
    }
}

fn word_label(v: &str) -> String {
    match v {
        "xhigh" => "Extra high".to_string(),
        other => {
            let mut c = other.replace('_', " ").chars().collect::<Vec<_>>();
            if let Some(f) = c.first_mut() {
                *f = f.to_ascii_uppercase();
            }
            c.into_iter().collect()
        }
    }
}

fn budget_label(n: i64) -> String {
    match n {
        n if n < 0 => "Unlimited".to_string(),
        n if n >= 1024 && n % 1024 == 0 => format!("{}K tokens", n / 1024),
        n => format!("{n} tokens"),
    }
}

/// The thinking modes of a model: its efforts, with the ones whose request mapping is the same
/// folded into one. Each mode is selected through its `effort`: the model's default effort when
/// the mode covers it, otherwise the lowest one.
pub fn levels(map: &EffortMap, default: Option<ReasoningEffort>) -> Vec<ThinkingLevel> {
    let mut groups: Vec<(&Value, Vec<ReasoningEffort>)> = Vec::new();
    for (e, v) in map {
        match groups.iter_mut().find(|(g, _)| *g == v) {
            Some((_, list)) => list.push(*e),
            None => groups.push((v, vec![*e])),
        }
    }
    let toggle = groups.len() == 2 && groups.iter().filter(|(v, _)| is_off(v)).count() == 1;
    groups
        .into_iter()
        .map(|(v, efforts)| {
            let off = is_off(v);
            let effort = default.filter(|d| efforts.contains(d)).unwrap_or(efforts[0]);
            let label = if off {
                "Off".to_string()
            } else if toggle {
                "On".to_string()
            } else if let Some(w) =
                field(v, "reasoning_effort").or_else(|| field(v, "odex_system_strength")).and_then(Value::as_str)
            {
                word_label(w)
            } else if let Some(n) =
                field(v, "thinking_budget").or_else(|| field(v, "thinking_token_budget")).and_then(Value::as_i64)
            {
                budget_label(n)
            } else {
                effort_name(effort).to_string()
            };
            ThinkingLevel { effort, efforts, label, off }
        })
        .collect()
}

/// `none`, `always`, `toggle` or `levels`: what kind of choice the modes are.
pub fn kind(levels: &[ThinkingLevel], reasons: bool) -> &'static str {
    match levels {
        [] | [_] if reasons => "always",
        [] | [_] => "none",
        [a, b] if a.off != b.off => "toggle",
        _ => "levels",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_switch_is_two_modes() {
        let m = control_map(ThinkingControl::EnableThinking);
        assert_eq!(m.len(), 6);
        let l = levels(&m, Some(ReasoningEffort::Medium));
        assert_eq!(l.len(), 2);
        assert_eq!((l[0].label.as_str(), l[0].off, l[0].effort), ("Off", true, ReasoningEffort::None));
        assert_eq!((l[1].label.as_str(), l[1].off, l[1].effort), ("On", false, ReasoningEffort::Medium));
        assert_eq!(l[1].efforts.len(), 4);
        assert_eq!(kind(&l, true), "toggle");
        // DeepSeek / Kimi spell the switch `thinking`
        let m = control_map(ThinkingControl::Thinking);
        assert_eq!(m[&ReasoningEffort::None], json!({"chat_template_kwargs": {"thinking": false}}));
        assert_eq!(levels(&m, None).len(), 2);
    }

    #[test]
    fn effort_controls_have_levels() {
        let m = control_map(ThinkingControl::ReasoningEffort);
        assert_eq!(m[&ReasoningEffort::None]["reasoning_effort"], "none");
        assert_eq!(m[&ReasoningEffort::None]["chat_template_kwargs"]["enable_thinking"], false);
        assert_eq!(m[&ReasoningEffort::High]["reasoning_effort"], "high");
        let l = levels(&m, None);
        assert_eq!(l.iter().map(|x| x.label.as_str()).collect::<Vec<_>>(), ["Off", "Low", "Medium", "High"]);
        assert_eq!(kind(&l, true), "levels");
        let t = control_map(ThinkingControl::TemplateEffort);
        assert_eq!(t[&ReasoningEffort::Low], json!({"chat_template_kwargs": {"reasoning_effort": "low"}}));
        assert!(is_off(&t[&ReasoningEffort::None]));
    }

    #[test]
    fn labels_come_from_what_is_sent() {
        // GLM-5.3: always thinking, three strengths spread over six efforts
        let mut m = EffortMap::new();
        for (e, v) in [
            (ReasoningEffort::None, "low"),
            (ReasoningEffort::Minimal, "low"),
            (ReasoningEffort::Low, "low"),
            (ReasoningEffort::Medium, "high"),
            (ReasoningEffort::High, "high"),
            (ReasoningEffort::Xhigh, "max"),
        ] {
            m.insert(e, json!({"chat_template_kwargs": {"reasoning_effort": v}}));
        }
        let l = levels(&m, Some(ReasoningEffort::Medium));
        assert_eq!(l.iter().map(|x| x.label.as_str()).collect::<Vec<_>>(), ["Low", "High", "Max"]);
        assert!(l.iter().all(|x| !x.off));
        assert_eq!(l[1].effort, ReasoningEffort::Medium, "the default effort selects its mode");
        assert_eq!(kind(&l, true), "levels");

        // Seed-OSS: a thinking budget per effort
        let mut m = EffortMap::new();
        for (e, n) in [(ReasoningEffort::None, 0), (ReasoningEffort::Low, 1024), (ReasoningEffort::High, -1)] {
            m.insert(e, json!({"chat_template_kwargs": {"thinking_budget": n}}));
        }
        let l = levels(&m, None);
        assert_eq!(l.iter().map(|x| x.label.as_str()).collect::<Vec<_>>(), ["Off", "1K tokens", "Unlimited"]);
    }

    #[test]
    fn nothing_to_choose() {
        assert_eq!(kind(&[], true), "always");
        assert_eq!(kind(&[], false), "none");
        assert!(control_map(ThinkingControl::Always).is_empty() && control_map(ThinkingControl::None).is_empty());
        assert!(is_off(&json!({"reasoning_effort": "no_think"})) && is_off(&json!({"thinking_mode": "disabled"})));
        assert!(!is_off(&json!({"reasoning_effort": "low"})) && !is_off(&json!({"temperature": 0.7})));
    }
}
