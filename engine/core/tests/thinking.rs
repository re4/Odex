//! Thinking modes: what a thread's mode sends to the model, and choosing how a model's thinking
//! is switched (`model/setThinking`).

mod common;

use common::*;
use odex_mock_vllm::MockReply;
use odex_protocol::*;

async fn run_with(h: &Harness, effort: Option<ReasoningEffort>) -> serde_json::Value {
    let tid = h.thread(PermissionMode::Auto).await;
    if let Some(e) = effort {
        odex_core::api::thread_update(
            &h.engine,
            ThreadUpdateParams { thread_id: tid.clone(), effort: Some(e), ..Default::default() },
        )
        .await
        .unwrap();
    }
    h.server.push(MockReply::text("ok"));
    h.run(&tid, "hi").await;
    h.server.last_request().unwrap().body
}

fn mock_model(h: &Harness) -> ModelInfo {
    odex_core::api::model_list(&h.engine).models.into_iter().find(|m| m.model_id == "mock-coder").unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_model_without_a_preset_gets_a_thinking_control() {
    let h = harness(32768, "").await;
    // nothing known about the model: no modes, nothing sent
    let m = mock_model(&h);
    assert_eq!((m.thinking.as_str(), m.thinking_levels.len()), ("none", 0));
    let body = run_with(&h, Some(ReasoningEffort::High)).await;
    assert!(body.get("reasoning_effort").is_none() && body.get("chat_template_kwargs").is_none(), "{body}");

    // pick the on/off switch for it
    let list = odex_core::api::model_set_thinking(
        &h.engine,
        ModelThinkingParams {
            key: m.key.clone(),
            control: Some(ThinkingControl::EnableThinking),
            ..Default::default()
        },
    )
    .unwrap();
    let m = list.models.into_iter().find(|x| x.model_id == "mock-coder").unwrap();
    assert_eq!(m.key, "mock:mock-coder", "the model keeps its key");
    assert_eq!(m.thinking, "toggle");
    assert_eq!(m.thinking_levels.iter().map(|l| l.label.as_str()).collect::<Vec<_>>(), ["Off", "On"]);
    assert_eq!(m.thinking_control, ThinkingControl::EnableThinking);
    let toml = std::fs::read_to_string(h.home.path().join("config.toml")).unwrap();
    assert!(toml.contains("[models.\"mock:mock-coder\"]"), "{toml}");
    assert!(toml.contains("provider = \"mock\"") && toml.contains("model = \"mock-coder\""), "{toml}");
    assert!(toml.contains("thinking = \"enable_thinking\""), "{toml}");

    let off = run_with(&h, Some(ReasoningEffort::None)).await;
    assert_eq!(off["chat_template_kwargs"]["enable_thinking"], false, "{off}");
    let on = run_with(&h, Some(ReasoningEffort::Medium)).await;
    assert_eq!(on["chat_template_kwargs"]["enable_thinking"], true);
    // no mode chosen and no default: the server decides
    let unset = run_with(&h, None).await;
    assert!(unset.get("chat_template_kwargs").is_none(), "{unset}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn levels_default_mode_and_kept_thinking() {
    let h = harness(32768, "").await;
    let key = mock_model(&h).key;
    let set = |p: ModelThinkingParams| odex_core::api::model_set_thinking(&h.engine, p).unwrap();
    set(ModelThinkingParams {
        key: key.clone(),
        control: Some(ThinkingControl::ReasoningEffort),
        default_effort: Some("low".into()),
        keep_thinking: Some(true),
    });
    let m = mock_model(&h);
    assert_eq!(m.thinking, "levels");
    assert_eq!(
        m.thinking_levels.iter().map(|l| l.label.as_str()).collect::<Vec<_>>(),
        ["Off", "Low", "Medium", "High"]
    );
    assert_eq!(m.default_effort, Some(ReasoningEffort::Low));
    assert!(m.keeps_thinking);

    // the default mode is used when the thread has none
    let body = run_with(&h, None).await;
    assert_eq!(body["reasoning_effort"], "low", "{body}");
    let body = run_with(&h, Some(ReasoningEffort::High)).await;
    assert_eq!(body["reasoning_effort"], "high");
    let body = run_with(&h, Some(ReasoningEffort::None)).await;
    assert_eq!(body["reasoning_effort"], "none");
    assert_eq!(body["chat_template_kwargs"]["enable_thinking"], false);

    // a thread goes back to the model's default with `defaultEffort`
    let tid = h.thread(PermissionMode::Auto).await;
    let upd = |p: ThreadUpdateParams| async { odex_core::api::thread_update(&h.engine, p).await.unwrap().thread };
    let t =
        upd(ThreadUpdateParams { thread_id: tid.clone(), effort: Some(ReasoningEffort::High), ..Default::default() })
            .await;
    assert_eq!(t.effort, Some(ReasoningEffort::High));
    let t = upd(ThreadUpdateParams { thread_id: tid.clone(), default_effort: Some(true), ..Default::default() }).await;
    assert_eq!(t.effort, None);

    // switching the control drops a default that the new control may not have; `auto` removes it
    set(ModelThinkingParams { key: key.clone(), control: Some(ThinkingControl::Always), ..Default::default() });
    let m = mock_model(&h);
    assert_eq!((m.thinking.as_str(), m.thinking_levels.len(), m.default_effort), ("none", 0, None));
    set(ModelThinkingParams {
        key: key.clone(),
        control: Some(ThinkingControl::Auto),
        keep_thinking: Some(false),
        ..Default::default()
    });
    let toml = std::fs::read_to_string(h.home.path().join("config.toml")).unwrap();
    assert!(!toml.contains("thinking ="), "{toml}");
    assert!(!mock_model(&h).keeps_thinking);
    assert!(odex_core::api::model_set_thinking(
        &h.engine,
        ModelThinkingParams { key, default_effort: Some("turbo".into()), ..Default::default() }
    )
    .is_err());
}

/// A harness whose endpoint serves `model_id` as the main model, so a preset can match it.
async fn harness_serving(model_id: &str) -> (Harness, ModelInfo) {
    let h = harness_with(
        odex_mock_vllm::MockConfig {
            models: vec![odex_mock_vllm::MockModel { id: model_id.into(), max_model_len: 32768 }],
            ..Default::default()
        },
        "",
    )
    .await;
    std::fs::write(
        h.home.path().join("config.toml"),
        std::fs::read_to_string(h.home.path().join("config.toml"))
            .unwrap()
            .replace("mock:mock-coder", &format!("mock:{model_id}")),
    )
    .unwrap();
    h.engine.reload_config().unwrap();
    h.engine.registry.refresh().await;
    let m = odex_core::api::model_list(&h.engine).models.into_iter().find(|m| m.model_id == model_id).unwrap();
    (h, m)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn qwen4_modes_reach_the_request() {
    // a served id the Qwen4 preset matches
    let (h, m) = harness_serving("qwen4-35b-a3b-iq8r").await;
    assert_eq!(m.preset.as_deref(), Some("qwen4"));
    assert_eq!(m.thinking, "levels");
    assert_eq!(
        m.thinking_levels.iter().map(|l| (l.label.as_str(), l.effort)).collect::<Vec<_>>(),
        [
            ("Off", ReasoningEffort::None),
            ("Low", ReasoningEffort::Minimal),
            ("High", ReasoningEffort::High),
            ("Extra high", ReasoningEffort::Xhigh)
        ]
    );
    assert!(m.keeps_thinking);

    let body = run_with(&h, None).await;
    assert_eq!(body["reasoning_effort"], "high", "the model's default mode: {body}");
    assert_eq!(body["chat_template_kwargs"]["preserve_thinking"], true);
    assert_eq!(body["temperature"], 1.0);
    let body = run_with(&h, Some(ReasoningEffort::None)).await;
    assert_eq!(body["reasoning_effort"], "none");
    assert_eq!(body["chat_template_kwargs"]["enable_thinking"], false);
    assert_eq!(body["chat_template_kwargs"]["preserve_thinking"], true, "model kwargs survive the mode's: {body}");
    assert_eq!(body["temperature"], 0.7, "the non-thinking sampling profile");
    let body = run_with(&h, Some(ReasoningEffort::Xhigh)).await;
    assert_eq!(body["reasoning_effort"], "xhigh");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn muse_original_uses_a_system_line() {
    let (h, m) = harness_serving("meta-models/Muse-Glimmer-30B").await;
    assert_eq!(m.thinking_levels.len(), 4);
    let body = run_with(&h, Some(ReasoningEffort::Medium)).await;
    assert!(body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["role"] == "system"
            && m["content"].as_str().is_some_and(|s| s.contains("Reasoning strength: medium"))));
    assert!(body.get("reasoning_effort").is_none() && body.get("odex_system_strength").is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn muse_glimmer_always_thinks_at_one_of_four_strengths() {
    let (h, m) = harness_serving("meta-models/Muse-Glimmer-1.5-30B").await;
    assert_eq!(m.preset.as_deref(), Some("muse-glimmer-1_5"));
    assert_eq!(m.thinking, "levels");
    assert_eq!(
        m.thinking_levels.iter().map(|l| (l.label.as_str(), l.effort, l.off)).collect::<Vec<_>>(),
        [
            ("Low", ReasoningEffort::None, false),
            ("Medium", ReasoningEffort::Medium, false),
            ("High", ReasoningEffort::High, false),
            ("Extra high", ReasoningEffort::Xhigh, false)
        ]
    );
    assert_eq!(m.default_effort, Some(ReasoningEffort::Xhigh));
    assert!(!m.keeps_thinking);

    // the strength goes out as the request field and as a template argument: the card names both
    let sent = |body: &serde_json::Value| {
        assert_eq!(body["reasoning_effort"], body["chat_template_kwargs"]["reasoning_effort"], "{body}");
        body["reasoning_effort"].as_str().unwrap().to_string()
    };
    let body = run_with(&h, None).await;
    assert_eq!(sent(&body), "xhigh", "the model's default strength: {body}");
    assert_eq!(body["temperature"], 1.0);
    assert_eq!(body["top_p"], 0.95);
    assert_eq!(body["top_k"], 64);
    assert_eq!(sent(&run_with(&h, Some(ReasoningEffort::Medium)).await), "medium");
    assert_eq!(sent(&run_with(&h, Some(ReasoningEffort::High)).await), "high");
    // there is no off: the template rejects `none`, so the lowest strength is sent instead
    let body = run_with(&h, Some(ReasoningEffort::None)).await;
    assert_eq!(sent(&body), "low");
    assert!(body["chat_template_kwargs"].get("enable_thinking").is_none(), "{body}");
    assert_eq!(sent(&run_with(&h, Some(ReasoningEffort::Minimal)).await), "low");
}
