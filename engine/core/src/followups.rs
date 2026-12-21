//! Utility-model side jobs: titles, follow-up suggestions, goal continuation.

use std::sync::Arc;

use serde_json::json;
use tokio_util::sync::CancellationToken;

use odex_llm::types::{ChatMessage, ChatRequest, StructuredOutput};
use odex_protocol::*;

use crate::engine::Engine;
use crate::thread::{now_ms, ThreadRt};
use crate::turn::Finished;

async fn utility(
    engine: &Engine,
    t: &Thread,
    system: &str,
    user: &str,
    schema: Option<serde_json::Value>,
    max_tokens: u32,
) -> Option<String> {
    let h = engine.role_model(ModelRole::Utility, Some(t))?;
    let req = ChatRequest {
        messages: vec![ChatMessage::system(system), ChatMessage::user(user)],
        max_tokens: Some(max_tokens),
        structured: schema.map(|s| StructuredOutput { name: "utility".into(), schema: s }),
        effort: Some(ReasoningEffort::None),
        temperature_override: Some(0.3),
        ..Default::default()
    };
    match h.client.chat(&h.model, &req, &CancellationToken::new()).await {
        Ok(r) => {
            if let Some(u) = r.usage {
                engine.store.record_usage(&h.model.key, &u);
            }
            Some(r.content)
        }
        Err(e) => {
            tracing::debug!("utility call failed: {e}");
            None
        }
    }
}

pub fn spawn_title(engine: Engine, rt: Arc<ThreadRt>, first_message: String) {
    tokio::spawn(async move {
        let t = rt.thread();
        let msg: String = first_message.chars().take(2000).collect();
        let fallback = fallback_title(&msg);
        // an assistant conversation is about the user's day, not about code
        let what =
            if crate::assistant::is_assistant(&t) { "a request to a personal assistant" } else { "a coding task" };
        let title = utility(
            &engine,
            &t,
            &format!("Write a short title (3 to 7 words) for {what}. Reply with the title only, no quotes or punctuation at the end."),
            &msg,
            None,
            32,
        )
        .await
        .map(|s| clean_title(&s))
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback);
        if rt.thread().name.is_none() {
            engine.update_thread(&rt, |t| t.name = Some(title));
        }
    });
}

pub fn fallback_title(msg: &str) -> String {
    let words: Vec<&str> = msg.split_whitespace().take(7).collect();
    let mut s = words.join(" ");
    if s.chars().count() > 60 {
        s = s.chars().take(60).collect();
    }
    if s.is_empty() {
        "New thread".into()
    } else {
        s
    }
}

fn clean_title(s: &str) -> String {
    let line = s.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
    let line = line.trim_matches(|c| c == '"' || c == '\'' || c == '*' || c == '#').trim();
    let line = line.strip_prefix("Title:").unwrap_or(line).trim();
    line.trim_end_matches('.').chars().take(80).collect()
}

pub fn spawn_followups(engine: Engine, rt: Arc<ThreadRt>, final_text: String) {
    tokio::spawn(async move {
        let t = rt.thread();
        let task = rt.original_task.lock().unwrap().clone().unwrap_or_default();
        let schema = json!({"type": "object", "properties": {"suggestions": {"type": "array", "items": {"type": "string"}, "maxItems": 3}}, "required": ["suggestions"]});
        let user = format!(
            "Task: {}\n\nAgent's latest reply:\n{}\n\nSuggest up to 3 short next prompts (under 10 words each) the user is likely to send next. JSON only.",
            task.chars().take(1500).collect::<String>(),
            final_text.chars().take(3000).collect::<String>()
        );
        let Some(out) = utility(
            &engine,
            &t,
            if crate::assistant::is_assistant(&t) {
                "You suggest helpful follow-up prompts for a conversation with a personal assistant."
            } else {
                "You suggest helpful follow-up prompts for a coding assistant conversation."
            },
            &user,
            Some(schema),
            200,
        )
        .await
        else {
            return;
        };
        let Ok((v, _)) = odex_llm::repair::parse_lenient(&out) else { return };
        let suggestions: Vec<String> = v
            .get("suggestions")
            .and_then(|s| s.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(|s| s.trim().to_string()))
                    .filter(|s| !s.is_empty() && s.len() < 120)
                    .take(3)
                    .collect()
            })
            .unwrap_or_default();
        if suggestions.is_empty() || rt.is_running() {
            return;
        }
        *rt.followups.lock().unwrap() = suggestions.clone();
        engine.emitter().followups(&rt.id, suggestions);
    });
}

pub fn budget_reached(g: &Goal, pending_tokens: u64) -> bool {
    let elapsed = g.paused_at.unwrap_or_else(now_ms).saturating_sub(g.started_at);
    g.time_budget_secs.is_some_and(|b| elapsed >= i64::from(b) * 1000)
        || g.token_budget.is_some_and(|b| g.tokens_used.saturating_add(pending_tokens) >= b)
}

/// A newly loaded thread has no running turn. Never silently spend tokens or
/// charge the time Odex was closed against a saved goal.
pub fn restore_goal(thread: &mut Thread) {
    if let Some(g) = thread.goal.as_mut().filter(|g| g.status == "active") {
        g.status = "paused".into();
        g.paused_at = Some(thread.updated_at.max(g.started_at).min(now_ms()));
    }
}

const CHECKPOINT_LIMIT: usize = 5;

fn checkpoint(text: &str) -> Option<String> {
    let lines = || text.lines().rev().map(str::trim).filter(|l| !l.is_empty());
    let progress = lines()
        .find_map(|line| line.strip_prefix("CHECKPOINT:").map(str::trim))
        .filter(|s| !s.is_empty())
        .or_else(|| lines().find(|line| !line.to_ascii_uppercase().starts_with("GOAL:")))?;
    Some(progress.chars().take(480).collect())
}

/// Update the live metadata in the same critical section as turn completion.
/// A late result must never overwrite a pause, a cleared goal or a replacement.
pub fn goal_after_turn(g: &mut Goal, original: Option<&Goal>, f: &Finished) {
    let Some(original) = original.filter(|o| o.status == "active" && o.started_at == g.started_at) else { return };
    if !matches!(g.status.as_str(), "active" | "paused") {
        return;
    }
    g.tokens_used = g.tokens_used.saturating_add(f.turn.usage.total_tokens);
    if g.status == "paused" || original.objective != g.objective {
        return;
    }
    g.turns = g.turns.saturating_add(1);
    let text = f.final_text.trim();
    // Only a terminal status counts. Code samples or quoted instructions
    // earlier in the response must not prematurely complete a project.
    let last = text.lines().next_back().unwrap_or_default().trim().trim_matches('*').trim();
    let marker = last.to_ascii_uppercase();
    let progress = checkpoint(text);
    let no_progress = progress.is_none();
    let repeated = g.persistent && progress.is_some() && g.checkpoints.last() == progress.as_ref();
    if f.turn.status == TurnStatus::Completed {
        if let Some(update) = progress {
            if g.persistent && !repeated {
                g.checkpoints.push(update.clone());
                if g.checkpoints.len() > CHECKPOINT_LIMIT {
                    g.checkpoints.remove(0);
                }
            }
            g.last_update = Some(update);
        }
    }
    if f.turn.status != TurnStatus::Completed {
        g.status = "paused".into();
    } else if marker == "GOAL: DONE" || (!g.persistent && marker.ends_with(" GOAL: DONE")) {
        g.status = "done".into();
    } else if marker == "GOAL: BLOCKED" || marker.starts_with("GOAL: BLOCKED:") {
        g.status = "blocked".into();
        g.last_update = Some(last.chars().take(480).collect());
    } else if budget_reached(g, 0) {
        g.status = "budgetExhausted".into();
    } else if text.is_empty() || repeated || (g.persistent && no_progress) {
        // Includes a prompt rejected by a hook. Never feed it back in a loop.
        g.status = "blocked".into();
        g.last_update = Some("No new progress was reported. Review the last step before resuming.".into());
    }
    if !matches!(g.status.as_str(), "active" | "done") {
        g.paused_at = Some(now_ms());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles() {
        assert_eq!(clean_title("\"Fix login bug.\"\n"), "Fix login bug");
        assert_eq!(clean_title("Title: Add tests"), "Add tests");
        assert_eq!(
            fallback_title("please refactor the parser module so that it is faster and cleaner"),
            "please refactor the parser module so that"
        );
    }
}
