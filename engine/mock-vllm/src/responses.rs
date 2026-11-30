//! The mock's Responses API (`POST /v1/responses`): the same scripted replies as
//! `/v1/chat/completions`, rendered as the event stream vLLM emits for ordinary models
//! (`event: <type>` + `data: <json>` frames, ending with `response.completed` and no `[DONE]`).

use serde_json::{json, Value};

use crate::{chunk_str, completion_tokens, MockReply, RecordedRequest};

/// The request as a chat-completions body, so rules, recorded requests and the mock tokenizer
/// work the same for both APIs. The request as it was sent is kept under `responses`.
pub(crate) fn chat_view(raw: &Value) -> Value {
    let mut messages: Vec<Value> = Vec::new();
    if let Some(s) = raw["instructions"].as_str() {
        messages.push(json!({ "role": "system", "content": s }));
    }
    let mut reasoning: Option<String> = None;
    match &raw["input"] {
        Value::String(s) => messages.push(json!({ "role": "user", "content": s })),
        Value::Array(items) => {
            for item in items {
                match item["type"].as_str() {
                    Some("reasoning") => {
                        let text: Vec<&str> = item["content"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|p| p["text"].as_str())
                            .collect();
                        reasoning = Some(text.join(""));
                    }
                    Some("function_call") => {
                        let call = json!({ "id": item["call_id"], "type": "function",
                                           "function": { "name": item["name"], "arguments": item["arguments"] } });
                        match messages.last_mut().filter(|m| m["role"] == "assistant") {
                            Some(last) => match last["tool_calls"].as_array_mut() {
                                Some(calls) => calls.push(call),
                                None => last["tool_calls"] = json!([call]),
                            },
                            None => {
                                let mut m = json!({ "role": "assistant", "content": null, "tool_calls": [call] });
                                if let Some(r) = reasoning.take() {
                                    m["reasoning_content"] = json!(r);
                                }
                                messages.push(m);
                            }
                        }
                    }
                    Some("function_call_output") => messages
                        .push(json!({ "role": "tool", "tool_call_id": item["call_id"], "content": item["output"] })),
                    _ => {
                        let content = match &item["content"] {
                            Value::Array(parts) => Value::Array(
                                parts
                                    .iter()
                                    .map(|p| match p["type"].as_str() {
                                        Some("input_image") => {
                                            json!({ "type": "image_url", "image_url": { "url": p["image_url"] } })
                                        }
                                        _ => json!({ "type": "text", "text": p["text"] }),
                                    })
                                    .collect(),
                            ),
                            other => other.clone(),
                        };
                        let mut m = json!({ "role": item["role"], "content": content });
                        if item["role"] == "assistant" {
                            if let Some(r) = reasoning.take() {
                                m["reasoning_content"] = json!(r);
                            }
                        }
                        messages.push(m);
                    }
                }
            }
        }
        _ => {}
    }
    let mut body = raw.clone();
    let obj = body.as_object_mut().expect("a JSON object");
    obj.remove("input");
    obj.remove("instructions");
    obj.insert("messages".into(), Value::Array(messages));
    if let Some(tools) = raw["tools"].as_array() {
        let nested: Vec<Value> = tools
            .iter()
            .map(|t| json!({ "type": "function", "function": { "name": t["name"], "description": t["description"], "parameters": t["parameters"] } }))
            .collect();
        obj.insert("tools".into(), Value::Array(nested));
    }
    if let Some(mt) = obj.remove("max_output_tokens") {
        obj.insert("max_tokens".into(), mt);
    }
    if let Some(format) = raw["text"].get("format").filter(|f| f["type"] == "json_schema") {
        obj.insert(
            "response_format".into(),
            json!({ "type": "json_schema", "json_schema": { "name": format["name"], "schema": format["schema"] } }),
        );
    }
    obj.insert("wire_api".into(), json!("responses"));
    obj.insert("responses".into(), raw.clone());
    body
}

fn short() -> String {
    uuid::Uuid::new_v4().simple().to_string()[..16].to_string()
}

struct Render {
    frames: Vec<String>,
    seq: u64,
    items: Vec<Value>,
    completion: String,
    chunk: usize,
}

impl Render {
    fn event(&mut self, kind: &str, mut payload: Value) {
        payload["type"] = json!(kind);
        payload["sequence_number"] = json!(self.seq);
        self.seq += 1;
        self.frames.push(format!("event: {kind}\ndata: {payload}\n\n"));
    }

    /// A text or reasoning item: added, part added, deltas, done, part done, item done.
    fn text_item(&mut self, text: &str, reasoning: bool) {
        let index = self.items.len();
        let (id, part_kind, delta_kind) = if reasoning {
            (format!("rs_{}", short()), "reasoning_text", "response.reasoning_text")
        } else {
            (format!("msg_{}", short()), "output_text", "response.output_text")
        };
        let part = |t: &str| {
            if reasoning {
                json!({ "type": part_kind, "text": t })
            } else {
                json!({ "type": part_kind, "text": t, "annotations": [], "logprobs": [] })
            }
        };
        let item = |content: Value, status: &str| {
            if reasoning {
                json!({ "type": "reasoning", "id": id, "summary": [], "content": content, "status": status })
            } else {
                json!({ "type": "message", "id": id, "role": "assistant", "content": content, "status": status })
            }
        };
        self.event(
            "response.output_item.added",
            json!({ "output_index": index, "item": item(json!([]), "in_progress") }),
        );
        self.event(
            "response.content_part.added",
            json!({ "item_id": id, "output_index": index, "content_index": 0, "part": part("") }),
        );
        for c in chunk_str(text, self.chunk) {
            self.event(
                &format!("{delta_kind}.delta"),
                json!({ "item_id": id, "output_index": index, "content_index": 0, "delta": c, "logprobs": [] }),
            );
        }
        self.event(
            &format!("{delta_kind}.done"),
            json!({ "item_id": id, "output_index": index, "content_index": 0, "text": text, "logprobs": [] }),
        );
        self.event(
            "response.content_part.done",
            json!({ "item_id": id, "output_index": index, "content_index": 0, "part": part(text) }),
        );
        let done = item(json!([part(text)]), "completed");
        self.event("response.output_item.done", json!({ "output_index": index, "item": done }));
        self.items.push(done);
        self.completion.push_str(text);
    }

    fn call_item(&mut self, name: &str, args: &str) {
        let index = self.items.len();
        let (id, call_id) = (format!("fc_{}", short()), format!("call_{}", short()));
        let item = |arguments: &str, status: &str| {
            json!({ "type": "function_call", "id": id, "call_id": call_id, "name": name, "namespace": null,
                    "arguments": arguments, "status": status })
        };
        self.event("response.output_item.added", json!({ "output_index": index, "item": item("", "in_progress") }));
        for c in chunk_str(args, self.chunk.max(4) * 2) {
            self.event(
                "response.function_call_arguments.delta",
                json!({ "item_id": id, "output_index": index, "delta": c }),
            );
        }
        self.event(
            "response.function_call_arguments.done",
            json!({ "item_id": id, "output_index": index, "arguments": args, "name": name }),
        );
        let done = item(args, "completed");
        self.event("response.output_item.done", json!({ "output_index": index, "item": done }));
        self.items.push(done);
        self.completion.push_str(name);
        self.completion.push_str(args);
    }

    fn reply(&mut self, reply: &MockReply) {
        match reply {
            MockReply::Text { text } | MockReply::ContentToolCall { content: text } => self.text_item(text, false),
            MockReply::Json { value } => self.text_item(&value.to_string(), false),
            MockReply::Reasoning { reasoning, text } => {
                self.text_item(reasoning, true);
                self.text_item(text, false);
            }
            MockReply::ThinkInContent { reasoning, text } => {
                self.text_item(&format!("<think>{reasoning}</think>\n\n{text}"), false)
            }
            MockReply::ToolCalls { calls, text } => {
                if let Some(t) = text {
                    self.text_item(t, false);
                }
                for call in calls {
                    let args = call.raw_arguments.clone().unwrap_or_else(|| call.arguments.to_string());
                    self.call_item(&call.name, &args);
                }
            }
            MockReply::Disconnect { partial, .. } => self.reply(partial),
            MockReply::RawSse { .. } | MockReply::Stall { .. } | MockReply::Error { .. } => {}
        }
    }
}

fn response_object(id: &str, req: &RecordedRequest, status: &str, output: Vec<Value>, usage: Value) -> Value {
    json!({
        "id": id, "object": "response", "created_at": 1759600000, "status": status,
        "model": req.body.get("model").cloned().unwrap_or(json!("mock")),
        "output": output, "usage": usage, "incomplete_details": null, "error": null,
    })
}

fn usage(req: &RecordedRequest, completion: &str) -> Value {
    let out = completion_tokens(completion);
    json!({
        "input_tokens": req.prompt_tokens, "output_tokens": out, "total_tokens": req.prompt_tokens + out,
        "input_tokens_details": { "cached_tokens": 0 }, "output_tokens_details": { "reasoning_tokens": 0 },
    })
}

/// The reply as SSE frames, each one complete (`event:` line, `data:` line, blank line).
pub(crate) fn frames_for(reply: &MockReply, chunk: usize, req: &RecordedRequest) -> Vec<String> {
    if let MockReply::RawSse { events } = reply {
        return events.iter().map(|e| format!("data: {e}\n\n")).collect();
    }
    let id = format!("resp_{}", short());
    let mut r = Render { frames: Vec::new(), seq: 0, items: Vec::new(), completion: String::new(), chunk };
    let skeleton = response_object(&id, req, "in_progress", vec![], Value::Null);
    r.event("response.created", json!({ "response": skeleton }));
    r.event("response.in_progress", json!({ "response": skeleton }));
    r.reply(reply);
    let usage = usage(req, &r.completion);
    let done = response_object(&id, req, "completed", r.items.clone(), usage);
    r.event("response.completed", json!({ "response": done }));
    r.frames
}

/// The reply as one (non-streaming) response object.
pub(crate) fn body_for(reply: &MockReply, chunk: usize, req: &RecordedRequest) -> Value {
    let mut r = Render { frames: Vec::new(), seq: 0, items: Vec::new(), completion: String::new(), chunk };
    r.reply(reply);
    response_object(&format!("resp_{}", short()), req, "completed", r.items.clone(), usage(req, &r.completion))
}
