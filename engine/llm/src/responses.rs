//! vLLM's Responses API (`POST /v1/responses`), used for endpoints with `wire_api = "responses"`.
//!
//! The rest of the client speaks Chat Completions. This module is the bridge, in both
//! directions: [`request_from_chat`] rewrites a finished chat-completions body as a Responses
//! request, and [`StreamTranslator`] turns the Responses event stream back into the chat chunks
//! the stream assembler reads. Everything downstream is therefore shared: `<think>` stripping,
//! the fallback tool-call parser, usage accounting, retries.
//!
//! The shapes follow vLLM's `entrypoints/openai/responses` (request model and
//! `streaming_events.py`) for ordinary, non-Harmony models.

use std::collections::HashMap;

use serde_json::{json, Map, Value};

/// Rewrite a `/chat/completions` body as a `/responses` body.
///
/// Messages become input items (`function_call` / `function_call_output` for tool calls and
/// their results, a `reasoning` item for replayed reasoning), tools take the flat function
/// shape, `max_tokens` becomes `max_output_tokens`, `response_format` becomes `text.format`
/// and a top-level `reasoning_effort` becomes `reasoning.effort`. Every other key (sampling,
/// `chat_template_kwargs`, extras from the config) is passed through: vLLM accepts them here
/// too. Nothing is stored server-side.
pub fn request_from_chat(chat: Value) -> Value {
    let Value::Object(chat) = chat else { return chat };
    let mut out = Map::new();
    for (key, value) in chat {
        match key.as_str() {
            "messages" => {
                out.insert("input".into(), Value::Array(input_items(&value)));
            }
            "tools" => {
                let tools = value.as_array().map(|t| t.iter().map(flat_tool).collect()).unwrap_or_default();
                out.insert("tools".into(), Value::Array(tools));
            }
            "max_tokens" | "max_completion_tokens" => {
                out.insert("max_output_tokens".into(), value);
            }
            "response_format" => {
                if let Some(format) = text_format(&value) {
                    out.insert("text".into(), json!({ "format": format }));
                }
            }
            "guided_json" => {
                out.insert(
                    "text".into(),
                    json!({ "format": { "type": "json_schema", "name": "output", "schema": value, "strict": true } }),
                );
            }
            "reasoning_effort" => {
                out.insert("reasoning".into(), json!({ "effort": value }));
            }
            // chat-only: usage always comes with the final Responses event
            "stream_options" => {}
            _ => {
                out.insert(key, value);
            }
        }
    }
    out.insert("store".into(), json!(false));
    Value::Object(out)
}

/// `{"type":"function","function":{name,…}}` → `{"type":"function","name":…,…}`.
fn flat_tool(tool: &Value) -> Value {
    let f = tool.get("function").unwrap_or(tool);
    let mut flat = json!({ "type": "function", "name": f["name"], "parameters": f["parameters"] });
    if let Some(d) = f.get("description").filter(|d| !d.is_null()) {
        flat["description"] = d.clone();
    }
    flat
}

/// `response_format` → the value of `text.format`.
fn text_format(response_format: &Value) -> Option<Value> {
    match response_format.get("type").and_then(Value::as_str)? {
        "json_schema" => {
            let js = response_format.get("json_schema")?;
            let mut format = json!({ "type": "json_schema", "name": js.get("name").cloned().unwrap_or(json!("output")), "schema": js["schema"] });
            if let Some(strict) = js.get("strict") {
                format["strict"] = strict.clone();
            }
            Some(format)
        }
        "json_object" => Some(json!({ "type": "json_object" })),
        _ => None,
    }
}

fn input_items(messages: &Value) -> Vec<Value> {
    let mut items = Vec::new();
    for m in messages.as_array().into_iter().flatten() {
        let role = m.get("role").and_then(Value::as_str).unwrap_or("user");
        match role {
            "tool" => items.push(json!({
                "type": "function_call_output",
                "call_id": m.get("tool_call_id").cloned().unwrap_or(json!("")),
                "output": content_text(m.get("content")),
            })),
            "assistant" => {
                let reasoning =
                    ["reasoning_content", "reasoning"].iter().find_map(|k| m.get(*k).and_then(Value::as_str));
                if let Some(r) = reasoning.filter(|r| !r.is_empty()) {
                    items.push(json!({ "type": "reasoning", "summary": [], "content": [{ "type": "reasoning_text", "text": r }] }));
                }
                let text = content_text(m.get("content"));
                if !text.is_empty() {
                    items.push(json!({ "role": "assistant", "content": text }));
                }
                for call in m.get("tool_calls").and_then(Value::as_array).into_iter().flatten() {
                    items.push(json!({
                        "type": "function_call",
                        "call_id": call.get("id").cloned().unwrap_or(json!("")),
                        "name": call["function"]["name"],
                        "arguments": call["function"].get("arguments").cloned().unwrap_or(json!("{}")),
                    }));
                }
            }
            _ => items.push(json!({ "role": role, "content": input_content(m.get("content")) })),
        }
    }
    items
}

/// Text of a chat `content` value (a string, or the text parts of a list).
fn content_text(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(parts)) => {
            parts.iter().filter_map(|p| p.get("text").and_then(Value::as_str)).collect::<Vec<_>>().join("\n")
        }
        _ => String::new(),
    }
}

/// A user or system message's content: a string as it is, parts as `input_text` / `input_image`.
fn input_content(content: Option<&Value>) -> Value {
    match content {
        Some(Value::Array(parts)) => Value::Array(
            parts
                .iter()
                .filter_map(|p| match p.get("type").and_then(Value::as_str) {
                    Some("text") => Some(json!({ "type": "input_text", "text": p["text"] })),
                    Some("image_url") => {
                        let url = p["image_url"].get("url").cloned().unwrap_or_else(|| p["image_url"].clone());
                        Some(json!({ "type": "input_image", "image_url": url, "detail": "auto" }))
                    }
                    _ => None,
                })
                .collect(),
        ),
        Some(Value::String(s)) => Value::String(s.clone()),
        _ => Value::String(String::new()),
    }
}

/// Turns Responses stream events into chat-completions chunks (as JSON text, plus the final
/// `[DONE]`) for [`crate::stream::Assembler`].
#[derive(Default)]
pub struct StreamTranslator {
    /// Function-call item id → its index among the tool calls, and how many argument
    /// characters have been streamed for it.
    calls: HashMap<String, (usize, usize)>,
    /// Text or reasoning was streamed as deltas (else the final response's output is used).
    streamed_text: bool,
}

fn chunk(delta: Value) -> String {
    json!({ "choices": [{ "index": 0, "delta": delta }] }).to_string()
}

impl StreamTranslator {
    fn call_started(&mut self, item: &Value) -> String {
        let index = self.calls.len();
        let id = item.get("id").and_then(Value::as_str).unwrap_or("").to_string();
        let args = item.get("arguments").and_then(Value::as_str).unwrap_or("");
        self.calls.insert(id, (index, args.chars().count()));
        chunk(json!({ "tool_calls": [{
            "index": index,
            "id": item.get("call_id").cloned().unwrap_or(json!("")),
            "type": "function",
            "function": { "name": item["name"], "arguments": args },
        }] }))
    }

    /// The chat chunks one event stands for. `Err` is an error the server reported in the
    /// stream (the attempt failed; nothing more follows).
    pub fn translate(&mut self, payload: &str) -> Result<Vec<String>, String> {
        let Ok(ev) = serde_json::from_str::<Value>(payload.trim()) else { return Ok(vec![]) };
        let kind = ev.get("type").and_then(Value::as_str).unwrap_or("");
        let delta = || ev.get("delta").and_then(Value::as_str).unwrap_or("").to_string();
        let item_id = || ev.get("item_id").and_then(Value::as_str).unwrap_or("");
        Ok(match kind {
            "response.output_text.delta" => {
                self.streamed_text = true;
                vec![chunk(json!({ "content": delta() }))]
            }
            "response.reasoning_text.delta" | "response.reasoning_summary_text.delta" => {
                self.streamed_text = true;
                vec![chunk(json!({ "reasoning": delta() }))]
            }
            "response.output_item.added" if ev["item"]["type"] == "function_call" => {
                vec![self.call_started(&ev["item"])]
            }
            "response.function_call_arguments.delta" => match self.calls.get_mut(item_id()) {
                Some((index, sent)) => {
                    let d = delta();
                    *sent += d.chars().count();
                    vec![chunk(json!({ "tool_calls": [{ "index": *index, "function": { "arguments": d } }] }))]
                }
                None => vec![],
            },
            "response.output_item.done" if ev["item"]["type"] == "function_call" => {
                let item = &ev["item"];
                let id = item.get("id").and_then(Value::as_str).unwrap_or("");
                let full: Vec<char> = item.get("arguments").and_then(Value::as_str).unwrap_or("").chars().collect();
                match self.calls.get_mut(id) {
                    // announced: send whatever part of the arguments was not streamed
                    Some((index, sent)) if *sent < full.len() => {
                        let rest: String = full[*sent..].iter().collect();
                        *sent = full.len();
                        vec![chunk(json!({ "tool_calls": [{ "index": *index, "function": { "arguments": rest } }] }))]
                    }
                    Some(_) => vec![],
                    // never announced: the finished item is all there is
                    None => vec![self.call_started(item)],
                }
            }
            "response.completed" | "response.incomplete" => {
                let response = &ev["response"];
                let mut out = Vec::new();
                if !self.streamed_text {
                    out.extend(self.chunks_of_final_output(response));
                }
                let incomplete = kind == "response.incomplete" || response["status"] == "incomplete";
                let finish = if incomplete {
                    "length"
                } else if self.calls.is_empty() {
                    "stop"
                } else {
                    "tool_calls"
                };
                let u = &response["usage"];
                let n = |v: &Value| v.as_u64().unwrap_or(0);
                out.push(
                    json!({
                        "model": response.get("model").cloned().unwrap_or(Value::Null),
                        "choices": [{ "index": 0, "delta": {}, "finish_reason": finish }],
                        "usage": {
                            "prompt_tokens": n(&u["input_tokens"]),
                            "completion_tokens": n(&u["output_tokens"]),
                            "total_tokens": n(&u["total_tokens"]),
                            "prompt_tokens_details": { "cached_tokens": n(&u["input_tokens_details"]["cached_tokens"]) },
                            "completion_tokens_details": { "reasoning_tokens": n(&u["output_tokens_details"]["reasoning_tokens"]) },
                        },
                    })
                    .to_string(),
                );
                out.push("[DONE]".into());
                out
            }
            "response.failed" | "error" => return Err(error_message(&ev)),
            _ if ev.get("error").is_some_and(|e| !e.is_null()) => return Err(error_message(&ev)),
            _ => vec![],
        })
    }

    /// A server that sent no deltas: read the text, reasoning and calls off the final response.
    fn chunks_of_final_output(&mut self, response: &Value) -> Vec<String> {
        let mut out = Vec::new();
        for item in response["output"].as_array().into_iter().flatten() {
            let texts = |kind: &str| -> String {
                item["content"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|p| p["type"] == kind)
                    .filter_map(|p| p["text"].as_str())
                    .collect::<Vec<_>>()
                    .join("")
            };
            match item["type"].as_str() {
                Some("message") => out.push(chunk(json!({ "content": texts("output_text") }))),
                Some("reasoning") => out.push(chunk(json!({ "reasoning": texts("reasoning_text") }))),
                Some("function_call") if !self.calls.contains_key(item["id"].as_str().unwrap_or("")) => {
                    out.push(self.call_started(item))
                }
                _ => {}
            }
        }
        out
    }
}

fn error_message(ev: &Value) -> String {
    [&ev["error"]["message"], &ev["response"]["error"]["message"], &ev["message"]]
        .into_iter()
        .find_map(Value::as_str)
        .unwrap_or("the server reported an error in the stream")
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stream::Assembler;
    use crate::types::{ChatEvent, FinishReason, ToolSpec};

    #[test]
    fn request_is_rewritten_for_the_responses_api() {
        let chat = json!({
            "model": "m", "stream": true, "stream_options": {"include_usage": true},
            "messages": [
                {"role": "system", "content": "be brief"},
                {"role": "user", "content": [{"type": "text", "text": "what is this?"}, {"type": "image_url", "image_url": {"url": "data:image/png;base64,AAAA"}}]},
                {"role": "assistant", "content": null, "reasoning_content": "look at the file", "tool_calls": [
                    {"id": "call_1", "type": "function", "function": {"name": "read_file", "arguments": "{\"path\":\"a.txt\"}"}}]},
                {"role": "tool", "tool_call_id": "call_1", "name": "read_file", "content": "hello"},
                {"role": "assistant", "content": "It says hello."},
                {"role": "user", "content": "thanks"}
            ],
            "tools": [{"type": "function", "function": {"name": "read_file", "description": "Read", "parameters": {"type": "object"}}}],
            "tool_choice": "auto", "parallel_tool_calls": true,
            "max_tokens": 512, "temperature": 0.7, "top_k": 20,
            "chat_template_kwargs": {"enable_thinking": true},
            "reasoning_effort": "low",
            "response_format": {"type": "json_schema", "json_schema": {"name": "verdict", "schema": {"type": "object"}, "strict": true}}
        });
        let r = request_from_chat(chat);
        assert_eq!(
            r["input"],
            json!([
                {"role": "system", "content": "be brief"},
                {"role": "user", "content": [{"type": "input_text", "text": "what is this?"}, {"type": "input_image", "image_url": "data:image/png;base64,AAAA", "detail": "auto"}]},
                {"type": "reasoning", "summary": [], "content": [{"type": "reasoning_text", "text": "look at the file"}]},
                {"type": "function_call", "call_id": "call_1", "name": "read_file", "arguments": "{\"path\":\"a.txt\"}"},
                {"type": "function_call_output", "call_id": "call_1", "output": "hello"},
                {"role": "assistant", "content": "It says hello."},
                {"role": "user", "content": "thanks"}
            ])
        );
        assert_eq!(
            r["tools"],
            json!([{"type": "function", "name": "read_file", "description": "Read", "parameters": {"type": "object"}}])
        );
        assert_eq!(
            r["text"],
            json!({"format": {"type": "json_schema", "name": "verdict", "schema": {"type": "object"}, "strict": true}})
        );
        assert_eq!(
            (&r["max_output_tokens"], &r["reasoning"], &r["store"]),
            (&json!(512), &json!({"effort": "low"}), &json!(false))
        );
        // sampling and template options are passed through as they are
        assert_eq!((&r["temperature"], &r["top_k"], &r["tool_choice"]), (&json!(0.7), &json!(20), &json!("auto")));
        assert_eq!(r["chat_template_kwargs"], json!({"enable_thinking": true}));
        for gone in ["messages", "max_tokens", "response_format", "reasoning_effort", "stream_options"] {
            assert!(r.get(gone).is_none(), "{gone}");
        }
    }

    fn sse(kind: &str, mut payload: Value) -> String {
        payload["type"] = json!(kind);
        payload.to_string()
    }

    /// Run events through the translator and the assembler, as the client does.
    fn run(events: &[String], tools: &[ToolSpec]) -> (crate::types::ChatResponse, Vec<ChatEvent>, bool) {
        let mut t = StreamTranslator::default();
        let mut a = Assembler::new(true, !tools.is_empty());
        let mut seen = Vec::new();
        for e in events {
            for c in t.translate(e).unwrap() {
                seen.extend(a.push(&c));
            }
        }
        let done = a.saw_done;
        let (resp, tail) = a.finish(tools);
        seen.extend(tail);
        (resp, seen, done)
    }

    fn usage(input: u64, output: u64) -> Value {
        json!({"input_tokens": input, "output_tokens": output, "total_tokens": input + output,
               "input_tokens_details": {"cached_tokens": 7}, "output_tokens_details": {"reasoning_tokens": 3}})
    }

    #[test]
    fn text_and_reasoning_stream() {
        let events = [
            sse("response.created", json!({"response": {"status": "in_progress", "output": []}})),
            sse("response.output_item.added", json!({"output_index": 0, "item": {"type": "reasoning", "id": "rs_1"}})),
            sse("response.reasoning_text.delta", json!({"item_id": "rs_1", "delta": "think "})),
            sse("response.reasoning_text.delta", json!({"item_id": "rs_1", "delta": "hard"})),
            sse("response.output_item.added", json!({"output_index": 1, "item": {"type": "message", "id": "msg_1"}})),
            sse("response.output_text.delta", json!({"item_id": "msg_1", "delta": "Hello"})),
            sse("response.output_text.delta", json!({"item_id": "msg_1", "delta": " there"})),
            sse("response.output_text.done", json!({"item_id": "msg_1", "text": "Hello there"})),
            sse(
                "response.completed",
                json!({"response": {"status": "completed", "model": "m", "usage": usage(100, 12)}}),
            ),
        ];
        let (r, seen, done) = run(&events, &[]);
        assert!(done, "the terminal event ends the stream (there is no [DONE])");
        assert_eq!((r.content.as_str(), r.reasoning.as_str()), ("Hello there", "think hard"));
        assert_eq!(r.finish_reason, Some(FinishReason::Stop));
        let u = r.usage.unwrap();
        assert_eq!((u.input_tokens, u.output_tokens, u.cached_input_tokens, u.reasoning_tokens), (100, 12, 7, 3));
        assert!(seen.iter().any(|e| matches!(e, ChatEvent::ContentDelta(s) if s == "Hello")));
    }

    #[test]
    fn function_calls_stream() {
        let events = [
            sse(
                "response.output_item.added",
                json!({"output_index": 0, "item": {"type": "function_call", "id": "fc_1", "call_id": "call_a", "name": "read_file", "arguments": ""}}),
            ),
            sse("response.function_call_arguments.delta", json!({"item_id": "fc_1", "delta": "{\"path\":"})),
            sse("response.function_call_arguments.delta", json!({"item_id": "fc_1", "delta": "\"a.txt\"}"})),
            sse(
                "response.function_call_arguments.done",
                json!({"item_id": "fc_1", "arguments": "{\"path\":\"a.txt\"}", "name": "read_file"}),
            ),
            sse(
                "response.output_item.done",
                json!({"output_index": 0, "item": {"type": "function_call", "id": "fc_1", "call_id": "call_a", "name": "read_file", "arguments": "{\"path\":\"a.txt\"}"}}),
            ),
            // a second call whose arguments only arrive with the finished item
            sse(
                "response.output_item.added",
                json!({"output_index": 1, "item": {"type": "function_call", "id": "fc_2", "call_id": "call_b", "name": "list_dir", "arguments": ""}}),
            ),
            sse(
                "response.output_item.done",
                json!({"output_index": 1, "item": {"type": "function_call", "id": "fc_2", "call_id": "call_b", "name": "list_dir", "arguments": "{}"}}),
            ),
            sse("response.completed", json!({"response": {"status": "completed", "usage": usage(50, 9)}})),
        ];
        let (r, _, _) = run(&events, &[]);
        assert_eq!(r.finish_reason, Some(FinishReason::ToolCalls));
        let calls: Vec<_> =
            r.tool_calls.iter().map(|c| (c.id.as_str(), c.name.as_str(), c.arguments.as_str())).collect();
        assert_eq!(calls, [("call_a", "read_file", "{\"path\":\"a.txt\"}"), ("call_b", "list_dir", "{}")]);
    }

    #[test]
    fn truncation_errors_and_servers_without_deltas() {
        // cut off by max_output_tokens
        let events = [
            sse("response.output_text.delta", json!({"delta": "partial"})),
            sse(
                "response.incomplete",
                json!({"response": {"status": "incomplete", "incomplete_details": {"reason": "max_output_tokens"}, "usage": usage(10, 5)}}),
            ),
        ];
        assert_eq!(run(&events, &[]).0.finish_reason, Some(FinishReason::Length));

        // an error in the middle of a stream fails the attempt
        let mut t = StreamTranslator::default();
        let err = t.translate(
            &json!({"error": {"message": "engine died", "type": "InternalServerError", "code": 500}}).to_string(),
        );
        assert_eq!(err.unwrap_err(), "engine died");
        assert!(t.translate(&sse("response.failed", json!({"response": {"error": {"message": "boom"}}}))).is_err());

        // no deltas at all: the final response's output is used
        let events = [sse(
            "response.completed",
            json!({"response": {"status": "completed", "usage": usage(10, 5), "output": [
                {"type": "reasoning", "id": "rs_1", "content": [{"type": "reasoning_text", "text": "why"}]},
                {"type": "message", "id": "msg_1", "content": [{"type": "output_text", "text": "answer"}]},
                {"type": "function_call", "id": "fc_1", "call_id": "call_z", "name": "list_dir", "arguments": "{}"}
            ]}}),
        )];
        let (r, _, done) = run(&events, &[]);
        assert!(done);
        assert_eq!((r.content.as_str(), r.reasoning.as_str(), r.tool_calls.len()), ("answer", "why", 1));
        assert_eq!(r.tool_calls[0].id, "call_z");

        // unknown events and keep-alives are ignored
        assert!(t.translate(&sse("response.content_part.added", json!({}))).unwrap().is_empty());
        assert!(t.translate("not json").unwrap().is_empty());
    }
}
