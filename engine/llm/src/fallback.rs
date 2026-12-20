//! Client-side fallback tool-call parsing, used when the server returned tool
//! calls inside `content` instead of `tool_calls` (wrong or missing
//! `--tool-call-parser`). Supports Hermes `<tool_call>` JSON, Qwen3-Coder XML,
//! GLM-4.5 `<arg_key>` XML, Llama-3 JSON, Mistral `[TOOL_CALLS]`, DeepSeek
//! special tokens and DSML (V4), Kimi-K2 sections, Inkling content blocks,
//! Gemma 4 / FunctionGemma calls, MiniMax M2 and M3 XML, Olmo 3 and ZAYA
//! wrappers, `<function=...>` tags and pythonic calls.

use serde_json::{Map, Value};

use crate::repair::parse_lenient;
use crate::types::{ToolCall, ToolSpec};

#[derive(Debug, Clone, PartialEq, Default)]
pub struct FallbackResult {
    pub calls: Vec<ToolCall>,
    /// Content with the tool-call markup removed.
    pub content: String,
    /// Which format matched.
    pub format: Option<&'static str>,
}

pub(crate) const MARKERS: &[&str] = &[
    "<tool_call>",
    "<tool_call ",
    "<function=",
    "<function_call>",
    "<function_calls>",
    "[TOOL_CALLS]",
    "<｜tool▁calls▁begin｜>",
    "<｜tool▁call▁begin｜>",
    "<｜DSML｜",
    "<|tool_calls_section_begin|>",
    "<|tool_call_begin|>",
    "<|python_tag|>",
    "<|message_model|>",
    "<|content_invoke_tool_json|>",
    "<|tool_call>",
    "<start_function_call>",
    "]<]minimax[>[",
    "<atem:function_calls>",
    "<minimax:tool_call>",
    "<invoke name=",
    "<zyphra_tool_call>",
];

/// [`marker_start`] for a model with a declared `tool_call_format`.
///
/// Some formats have no marker to wait for: a pythonic call is a bare `[f(x=1)]`, and a
/// Llama-3 call (or an Inkling call whose special tokens the server dropped) a bare JSON
/// object. For a model that declares one of them, a reply that opens like a call is held back
/// until it can be parsed, so raw call text is never streamed as prose.
pub fn marker_start_as(content: &str, preferred: Option<&str>) -> Option<usize> {
    stream_marker(content, preferred, true).map(|(offset, _)| offset)
}

/// Byte offset of a tool marker or a trailing possible marker prefix.
pub fn marker_start(content: &str) -> Option<usize> {
    marker_start_as(content, None)
}

/// Inspect just the uncommitted suffix. Only consider bare calls at the start
/// of the reply. The flag is true once the marker can no longer be ordinary text.
pub(crate) fn stream_marker(s: &str, preferred: Option<&str>, at_start: bool) -> Option<(usize, bool)> {
    if at_start {
        let t = s.trim_start();
        let lead = s.len() - t.len();
        if !t.is_empty() {
            match preferred.map(str::trim) {
                Some("pythonic") if t.starts_with('[') => return Some((lead, true)),
                Some("llama3_json" | "inkling") if t.starts_with('{') => return Some((lead, true)),
                _ => {}
            }
            for opener in ["{\"name\"", "{ \"name\"", "```json\n{\"name\""] {
                if t.starts_with(opener) {
                    return Some((lead, true));
                }
                if opener.starts_with(t) {
                    return Some((lead, false));
                }
            }
        }
    }
    for (offset, _) in s.match_indices(['<', '[', ']']) {
        let tail = &s[offset..];
        for marker in MARKERS {
            if tail.starts_with(marker) {
                return Some((offset, true));
            }
            if marker.starts_with(tail) {
                return Some((offset, false));
            }
        }
    }
    None
}
/// Every format, in the order they are tried. The names are the values a model's
/// `tool_call_format` may take.
const PARSERS: &[(&str, ParserFn)] = &[
    // formats with markers of their own first: nothing else can be mistaken for them
    ("inkling", parse_inkling),
    ("muse_glimmer", parse_muse),
    ("gemma4", parse_gemma),
    ("deepseek_v4", parse_dsml),
    ("minimax_m3", parse_minimax_m3),
    ("minimax_m2", parse_minimax_m2),
    ("olmo3", parse_olmo),
    // three formats share `<tool_call>`
    ("qwen3_coder", parse_qwen_xml),
    ("glm45", parse_glm),
    ("hermes", parse_hermes),
    ("function_tag", parse_function_tag),
    ("mistral", parse_mistral),
    ("deepseek", parse_deepseek),
    ("kimi_k2", parse_kimi),
    // Qwen3-Coder XML inside `<zyphra_tool_call>` (also read by `qwen3_coder` above)
    ("zaya", parse_qwen_xml),
    ("llama3_json", parse_llama_json),
    ("pythonic", parse_pythonic),
];

/// The formats in the order they are tried for a model that declares `preferred`: its own
/// first, then the rest. `auto`, or a name that is not a format, leaves the usual order.
fn parse_order(preferred: Option<&str>) -> impl Iterator<Item = &'static (&'static str, ParserFn)> {
    let preferred =
        preferred.map(str::trim).and_then(|p| PARSERS.iter().map(|(name, _)| *name).find(|name| *name == p));
    let first = PARSERS.iter().filter(move |(name, _)| Some(*name) == preferred);
    let rest = PARSERS.iter().filter(move |(name, _)| Some(*name) != preferred);
    first.chain(rest)
}

/// Try every known format. `tools` restricts accepted names (and guides type
/// coercion of XML parameters); an empty slice accepts any name.
pub fn parse(content: &str, tools: &[ToolSpec]) -> FallbackResult {
    parse_as(content, tools, None)
}

/// Like [`parse`], reading the content in the model's own format first.
///
/// `preferred` is the model's `tool_call_format`. Formats overlap (three of them wrap calls in
/// `<tool_call>`), so when the model's format is known it decides how such markup is read. The
/// other formats still follow, for a model whose format was configured wrongly.
pub fn parse_as(content: &str, tools: &[ToolSpec], preferred: Option<&str>) -> FallbackResult {
    for (name, f) in parse_order(preferred) {
        if let Some((raw, rest)) = f(content) {
            let calls = finalize(raw, tools);
            if !calls.is_empty() {
                return FallbackResult { calls, content: rest.trim().to_string(), format: Some(name) };
            }
        }
    }
    FallbackResult { calls: vec![], content: content.to_string(), format: None }
}

type ParserFn = fn(&str) -> Option<(Vec<RawCall>, String)>;

#[derive(Debug, Clone)]
struct RawCall {
    name: String,
    args: RawArgs,
}

#[derive(Debug, Clone)]
enum RawArgs {
    Json(String),
    /// Untyped string params (XML formats); coerced using the schema.
    Params(Vec<(String, String)>),
    Value(Value),
}

fn finalize(raw: Vec<RawCall>, tools: &[ToolSpec]) -> Vec<ToolCall> {
    let mut out = Vec::new();
    for (i, rc) in raw.into_iter().enumerate() {
        let name = rc.name.trim().trim_start_matches("functions.").to_string();
        let tool = if tools.is_empty() {
            None
        } else {
            match tools
                .iter()
                .find(|t| t.name == name)
                .or_else(|| tools.iter().find(|t| t.name.eq_ignore_ascii_case(&name)))
            {
                Some(t) => Some(t),
                None => continue, // unknown tool name: not a real call
            }
        };
        let name = tool.map(|t| t.name.clone()).unwrap_or(name);
        if name.is_empty() {
            continue;
        }
        let args = match rc.args {
            RawArgs::Json(s) => match parse_lenient(&s) {
                Ok((v, _)) => v.to_string(),
                Err(_) => s,
            },
            RawArgs::Value(v) => v.to_string(),
            RawArgs::Params(ps) => {
                let mut m = Map::new();
                for (k, v) in ps {
                    let ty = tool
                        .and_then(|t| t.parameters.get("properties"))
                        .and_then(|p| p.get(&k))
                        .and_then(|s| s.get("type"))
                        .and_then(|t| t.as_str());
                    m.insert(k, coerce_param(&v, ty));
                }
                Value::Object(m).to_string()
            }
        };
        out.push(ToolCall { id: format!("call_fb_{}_{}", short_id(), i), name, arguments: args });
    }
    out
}

fn short_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()[..8].to_string()
}

fn coerce_param(raw: &str, ty: Option<&str>) -> Value {
    // XML values often carry one leading/trailing newline
    let v = raw.strip_prefix('\n').unwrap_or(raw);
    let v = v.strip_suffix('\n').unwrap_or(v);
    match ty {
        Some("string") => Value::String(v.to_string()),
        Some("integer") | Some("number") | Some("boolean") | Some("array") | Some("object") => {
            serde_json::from_str(v.trim())
                .or_else(|_| parse_lenient(v.trim()).map(|x| x.0))
                .unwrap_or_else(|_| Value::String(v.to_string()))
        }
        _ => {
            let t = v.trim();
            if t.starts_with('{')
                || t.starts_with('[')
                || t == "true"
                || t == "false"
                || t == "null"
                || t.parse::<f64>().is_ok()
            {
                serde_json::from_str(t).unwrap_or_else(|_| Value::String(v.to_string()))
            } else {
                Value::String(v.to_string())
            }
        }
    }
}

/// Extract blocks between `open` and `close`; an unclosed final block runs to the end.
fn blocks<'a>(s: &'a str, open: &str, close: &str) -> (Vec<&'a str>, String) {
    let mut out = Vec::new();
    let mut rest = String::new();
    let mut cur = s;
    while let Some(i) = cur.find(open) {
        rest.push_str(&cur[..i]);
        let after = &cur[i + open.len()..];
        match after.find(close) {
            Some(j) => {
                out.push(&after[..j]);
                cur = &after[j + close.len()..];
            }
            None => {
                out.push(after);
                cur = "";
            }
        }
    }
    rest.push_str(cur);
    (out, rest)
}

fn parse_hermes(s: &str) -> Option<(Vec<RawCall>, String)> {
    if !s.contains("<tool_call>") {
        return None;
    }
    let (bs, rest) = blocks(s, "<tool_call>", "</tool_call>");
    let mut calls = Vec::new();
    for b in bs {
        let t = b.trim();
        if t.contains("<function=") || t.contains("<arg_key>") {
            return None; // other XML dialects
        }
        if let Ok((v, _)) = parse_lenient(t) {
            if let Some(c) = json_call(&v) {
                calls.push(c);
            }
        }
    }
    Some((calls, rest))
}

/// `{"name": .., "arguments"|"parameters"|"args": ..}`
fn json_call(v: &Value) -> Option<RawCall> {
    let obj = v.as_object()?;
    let name = obj.get("name").or_else(|| obj.get("function")).or_else(|| obj.get("tool"))?.as_str()?.to_string();
    let args = obj
        .get("arguments")
        .or_else(|| obj.get("parameters"))
        .or_else(|| obj.get("args"))
        .or_else(|| obj.get("input"))
        .cloned()
        .unwrap_or(Value::Object(Map::new()));
    let args = match args {
        Value::String(s) => RawArgs::Json(s),
        other => RawArgs::Value(other),
    };
    Some(RawCall { name, args })
}

fn parse_qwen_xml(s: &str) -> Option<(Vec<RawCall>, String)> {
    if !s.contains("<function=") {
        return None;
    }
    // Calls may or may not be wrapped in <tool_call> (ZAYA: <zyphra_tool_call>).
    let inner_src = s
        .replace("<tool_call>", "")
        .replace("</tool_call>", "")
        .replace("<zyphra_tool_call>", "")
        .replace("</zyphra_tool_call>", "");
    let (bs, rest) = blocks(&inner_src, "<function=", "</function>");
    let mut calls = Vec::new();
    for b in bs {
        let (name, body) = match b.find('>') {
            Some(i) => (&b[..i], &b[i + 1..]),
            None => continue,
        };
        // JSON body: <function=name>{...}</function>
        let bt = body.trim();
        if bt.starts_with('{') && !bt.contains("<parameter=") {
            calls.push(RawCall { name: name.to_string(), args: RawArgs::Json(bt.to_string()) });
            continue;
        }
        let mut params = Vec::new();
        let (ps, _) = blocks(body, "<parameter=", "</parameter>");
        for p in ps {
            if let Some(i) = p.find('>') {
                params.push((p[..i].trim().to_string(), p[i + 1..].to_string()));
            }
        }
        calls.push(RawCall { name: name.trim().to_string(), args: RawArgs::Params(params) });
    }
    Some((calls, rest))
}

fn parse_function_tag(s: &str) -> Option<(Vec<RawCall>, String)> {
    if !s.contains("<function_call>") {
        return None;
    }
    let (bs, rest) = blocks(s, "<function_call>", "</function_call>");
    let calls = bs.iter().filter_map(|b| parse_lenient(b.trim()).ok().and_then(|(v, _)| json_call(&v))).collect();
    Some((calls, rest))
}

fn parse_glm(s: &str) -> Option<(Vec<RawCall>, String)> {
    if !s.contains("<arg_key>") && !(s.contains("<tool_call>") && !s.contains('{')) {
        return None;
    }
    let (bs, rest) = blocks(s, "<tool_call>", "</tool_call>");
    let mut calls = Vec::new();
    for b in bs {
        let name_end = b.find("<arg_key>").unwrap_or(b.len());
        let name = b[..name_end].trim().to_string();
        if name.is_empty() {
            continue;
        }
        let keys = blocks(&b[name_end..], "<arg_key>", "</arg_key>").0;
        let vals = blocks(&b[name_end..], "<arg_value>", "</arg_value>").0;
        let params = keys.iter().zip(vals.iter()).map(|(k, v)| (k.trim().to_string(), v.to_string())).collect();
        calls.push(RawCall { name, args: RawArgs::Params(params) });
    }
    Some((calls, rest))
}

fn parse_mistral(s: &str) -> Option<(Vec<RawCall>, String)> {
    let i = s.find("[TOOL_CALLS]")?;
    let before = s[..i].to_string();
    let after = s[i + "[TOOL_CALLS]".len()..].trim_start();
    let mut calls = Vec::new();
    if after.starts_with('[') || after.starts_with('{') {
        if let Ok((v, _)) = parse_lenient(after) {
            match v {
                Value::Array(items) => calls.extend(items.iter().filter_map(json_call)),
                obj @ Value::Object(_) => calls.extend(json_call(&obj)),
                _ => {}
            }
        }
    } else {
        // v11+: name[ARGS]{json}[TOOL_CALLS]name2[ARGS]{...}
        for part in after.split("[TOOL_CALLS]") {
            if let Some((name, args)) = part.split_once("[ARGS]") {
                calls.push(RawCall { name: name.trim().to_string(), args: RawArgs::Json(args.trim().to_string()) });
            }
        }
    }
    Some((calls, before))
}

fn parse_deepseek(s: &str) -> Option<(Vec<RawCall>, String)> {
    const BEGIN: &str = "<｜tool▁call▁begin｜>";
    const END: &str = "<｜tool▁call▁end｜>";
    const SEP: &str = "<｜tool▁sep｜>";
    if !s.contains(BEGIN) {
        return None;
    }
    let cleaned = s.replace("<｜tool▁calls▁begin｜>", "").replace("<｜tool▁calls▁end｜>", "");
    let (bs, rest) = blocks(&cleaned, BEGIN, END);
    let mut calls = Vec::new();
    for b in bs {
        let Some((head, tail)) = b.split_once(SEP) else { continue };
        let head = head.trim();
        let (name, args) = if head == "function" {
            // V3: function<sep>name\n```json\n{...}\n```
            let (n, a) = tail.split_once('\n').unwrap_or((tail, "{}"));
            (
                n.trim().to_string(),
                a.trim()
                    .trim_start_matches("```json")
                    .trim_start_matches("```")
                    .trim_end_matches("```")
                    .trim()
                    .to_string(),
            )
        } else {
            // V3.1: name<sep>{...}
            (head.to_string(), tail.trim().to_string())
        };
        calls.push(RawCall { name, args: RawArgs::Json(args) });
    }
    Some((calls, rest))
}

fn parse_kimi(s: &str) -> Option<(Vec<RawCall>, String)> {
    const BEGIN: &str = "<|tool_call_begin|>";
    const END: &str = "<|tool_call_end|>";
    const ARG: &str = "<|tool_call_argument_begin|>";
    if !s.contains(BEGIN) {
        return None;
    }
    let cleaned = s.replace("<|tool_calls_section_begin|>", "").replace("<|tool_calls_section_end|>", "");
    let (bs, rest) = blocks(&cleaned, BEGIN, END);
    let mut calls = Vec::new();
    for b in bs {
        let Some((id, args)) = b.split_once(ARG) else { continue };
        // "functions.get_weather:0"
        let name = id.trim().trim_start_matches("functions.");
        let name = name.rsplit_once(':').map(|(n, _)| n).unwrap_or(name);
        calls.push(RawCall { name: name.to_string(), args: RawArgs::Json(args.trim().to_string()) });
    }
    Some((calls, rest))
}

/// Inkling (Thinking Machines) writes typed content blocks:
/// `<|message_model|><|content_KIND|>body<|end_message|>`. A tool call is a block of kind
/// `invoke_tool_json` holding `{"name": .., "args": {..}}`; the tool name may instead sit
/// between the role and the kind marker, with the object as the arguments.
/// `<|content_model_end_sampling|>` can close the last block. Text blocks are kept as content;
/// thinking blocks are left out of it.
fn parse_inkling(s: &str) -> Option<(Vec<RawCall>, String)> {
    const CALL: &str = "invoke_tool_json";
    if !s.contains("<|content_invoke_tool_json|>") {
        return None;
    }
    let s = s.replace("<|content_model_end_sampling|>", "<|end_message|>");
    let mut calls = Vec::new();
    let mut text = String::new();
    for (i, segment) in s.split("<|message_model|>").enumerate() {
        if i == 0 {
            // before the first block: plain text
            text.push_str(segment);
            continue;
        }
        let (block, after) = segment.split_once("<|end_message|>").unwrap_or((segment, ""));
        // `header<|content_KIND|>body`
        let parts = block.find("<|content_").and_then(|k| {
            let kind_end = k + block[k..].find("|>")?;
            Some((&block[..k], &block[k + "<|content_".len()..kind_end], &block[kind_end + 2..]))
        });
        match parts {
            Some((header, CALL, body)) => {
                let (header, body) = (header.trim(), body.trim());
                match parse_lenient(body) {
                    Ok((v, _)) if header.is_empty() => calls.extend(json_call(&v)),
                    Ok((v, _)) => {
                        // the name came before the marker: the object is the arguments, or wraps them
                        let args = ["args", "arguments", "parameters"].iter().find_map(|k| v.get(*k)).cloned();
                        let args = match args.unwrap_or(v) {
                            Value::String(s) => RawArgs::Json(s),
                            other => RawArgs::Value(other),
                        };
                        calls.push(RawCall { name: header.to_string(), args });
                    }
                    Err(_) if !header.is_empty() => {
                        calls.push(RawCall { name: header.to_string(), args: RawArgs::Json(body.to_string()) })
                    }
                    Err(_) => {}
                }
            }
            Some((_, "thinking", _)) => {}
            Some((_, _, body)) => text.push_str(body),
            None => text.push_str(block),
        }
        text.push_str(after);
    }
    Some((calls, text))
}

/// Gemma 4 and FunctionGemma: `call:NAME{key:value,...}`. Gemma 4 wraps a call in
/// `<|tool_call>` … `<tool_call|>` and quotes strings with `<|"|>`; FunctionGemma uses
/// `<start_function_call>` … `<end_function_call>` and `<escape>`.
fn parse_gemma(s: &str) -> Option<(Vec<RawCall>, String)> {
    let (open, close, quote) = if s.contains("<|tool_call>") {
        ("<|tool_call>", "<tool_call|>", "<|\"|>")
    } else if s.contains("<start_function_call>") {
        ("<start_function_call>", "<end_function_call>", "<escape>")
    } else {
        return None;
    };
    let (bs, rest) = blocks(s, open, close);
    let mut calls = Vec::new();
    for b in bs {
        let t = b.trim();
        let t = t.strip_prefix("call:").unwrap_or(t);
        let Some(brace) = t.find('{') else { continue };
        let mut args = GemmaArgs { s: &t[brace..], i: 0, quote };
        if let Some(v) = args.value() {
            calls.push(RawCall { name: t[..brace].trim().to_string(), args: RawArgs::Value(v) });
        }
    }
    Some((calls, rest))
}

/// The argument object of a Gemma call: JSON-like, with bare keys and strings between `quote`
/// tokens instead of double quotes.
struct GemmaArgs<'a> {
    s: &'a str,
    i: usize,
    quote: &'a str,
}

impl<'a> GemmaArgs<'a> {
    fn rest(&self) -> &'a str {
        &self.s[self.i..]
    }
    fn ws(&mut self) {
        let r = self.rest();
        self.i += r.len() - r.trim_start().len();
    }
    fn eat(&mut self, c: char) -> bool {
        self.ws();
        let found = self.rest().starts_with(c);
        if found {
            self.i += c.len_utf8();
        }
        found
    }
    fn quoted(&mut self) -> Option<String> {
        let body = self.rest().strip_prefix(self.quote)?;
        let end = body.find(self.quote)?;
        let text = body[..end].to_string();
        self.i += self.quote.len() * 2 + end;
        Some(text)
    }
    fn value(&mut self) -> Option<Value> {
        self.ws();
        if self.rest().starts_with(self.quote) {
            return self.quoted().map(Value::String);
        }
        if self.eat('{') {
            let mut m = Map::new();
            loop {
                if self.eat('}') {
                    break;
                }
                let key = if self.rest().starts_with(self.quote) {
                    self.quoted()?
                } else {
                    let r = self.rest();
                    let end = r.find(':')?;
                    self.i += end;
                    r[..end].trim().to_string()
                };
                if !self.eat(':') {
                    return None;
                }
                let v = self.value()?;
                m.insert(key, v);
                if !self.eat(',') && !self.rest().trim_start().starts_with('}') {
                    return None;
                }
            }
            return Some(Value::Object(m));
        }
        if self.eat('[') {
            let mut items = Vec::new();
            loop {
                if self.eat(']') {
                    break;
                }
                items.push(self.value()?);
                if !self.eat(',') && !self.rest().trim_start().starts_with(']') {
                    return None;
                }
            }
            return Some(Value::Array(items));
        }
        // a bare scalar runs to the next separator
        let r = self.rest();
        let end = r.find([',', '}', ']']).unwrap_or(r.len());
        let raw = r[..end].trim();
        self.i += end;
        Some(match raw {
            "true" => Value::Bool(true),
            "false" => Value::Bool(false),
            "null" | "None" => Value::Null,
            _ => match raw.parse::<i64>() {
                Ok(n) => Value::from(n),
                Err(_) => raw.parse::<f64>().map(Value::from).unwrap_or_else(|_| Value::String(raw.to_string())),
            },
        })
    }
}

/// `<invoke name="f"><parameter name="k">v</parameter></invoke>` calls, with `tag` in front of
/// every tag name. DeepSeek V4 (DSML) uses `｜DSML｜` and says which parameters are strings
/// (`string="true"`), inside a `tool_calls` (V3.2: `function_calls`) wrapper; MiniMax-M2 uses
/// plain tags inside `<minimax:tool_call>`.
fn parse_invoke(s: &str, tag: &str) -> Option<(Vec<RawCall>, String)> {
    let open = format!("<{tag}invoke name=\"");
    if !s.contains(&open) {
        return None;
    }
    let (bs, mut rest) = blocks(s, &open, &format!("</{tag}invoke>"));
    let param_open = format!("<{tag}parameter name=\"");
    let param_close = format!("</{tag}parameter>");
    let mut calls = Vec::new();
    for b in bs {
        // `NAME">body`
        let Some((name, after)) = b.split_once('"') else { continue };
        let body = after.split_once('>').map(|x| x.1).unwrap_or("");
        let mut typed = Map::new();
        let mut untyped = Vec::new();
        for param in blocks(body, &param_open, &param_close).0 {
            // `KEY" attrs>value`
            let Some((key, after)) = param.split_once('"') else { continue };
            let Some((attrs, value)) = after.split_once('>') else { continue };
            if attrs.contains("string=\"true\"") {
                typed.insert(key.to_string(), Value::String(value.to_string()));
            } else if attrs.contains("string=\"false\"") {
                let v = parse_lenient(value.trim()).map(|x| x.0).unwrap_or_else(|_| Value::String(value.to_string()));
                typed.insert(key.to_string(), v);
            } else {
                untyped.push((key.to_string(), value.to_string()));
            }
        }
        let args = if untyped.is_empty() {
            RawArgs::Value(Value::Object(typed))
        } else {
            // no type marks: the tool's schema decides (as for the other XML formats)
            untyped.extend(typed.into_iter().map(|(k, v)| match v {
                Value::String(s) => (k, s),
                other => (k, other.to_string()),
            }));
            RawArgs::Params(untyped)
        };
        calls.push(RawCall { name: name.trim().to_string(), args });
    }
    for wrapper in ["tool_calls", "function_calls"] {
        rest = rest.replace(&format!("<{tag}{wrapper}>"), "").replace(&format!("</{tag}{wrapper}>"), "");
    }
    if tag.is_empty() {
        rest = rest.replace("<minimax:tool_call>", "").replace("</minimax:tool_call>", "");
    }
    Some((calls, rest))
}

fn parse_muse(s: &str) -> Option<(Vec<RawCall>, String)> {
    let (prefix, body) = s.split_once("<atem:function_calls>")?;
    let (inner, suffix) = body.split_once("</atem:function_calls>")?;
    let (calls, rest) = parse_invoke(inner, "atem:")?;
    if !rest.trim().is_empty() || calls.is_empty() {
        return None;
    }
    let prefix = prefix.split("<|start|>assistant to=").next().unwrap_or(prefix);
    Some((calls, format!("{prefix}{}", suffix.trim().trim_start_matches("<|eom|>").trim_start_matches("<|eot|>"))))
}

fn parse_dsml(s: &str) -> Option<(Vec<RawCall>, String)> {
    parse_invoke(s, "｜DSML｜")
}

fn parse_minimax_m2(s: &str) -> Option<(Vec<RawCall>, String)> {
    parse_invoke(s, "")
}

/// MiniMax-M3: every tag carries the prefix `]<]minimax[>[`, and a call's parameters are
/// child elements named after the parameter:
/// `P<tool_call>P<invoke name="f">P<city>SF P</city>P</invoke>P</tool_call>`.
fn parse_minimax_m3(s: &str) -> Option<(Vec<RawCall>, String)> {
    const P: &str = "]<]minimax[>[";
    let open = format!("{P}<invoke name=\"");
    if !s.contains(&open) {
        return None;
    }
    let (bs, rest) = blocks(s, &open, &format!("{P}</invoke>"));
    let child = format!("{P}<");
    let mut calls = Vec::new();
    for b in bs {
        let Some((name, after)) = b.split_once('"') else { continue };
        let mut body = after.split_once('>').map(|x| x.1).unwrap_or("");
        let mut params = Vec::new();
        while let Some(i) = body.find(&child) {
            let tag_start = i + child.len();
            let Some(tag_len) = body[tag_start..].find('>') else { break };
            let key = &body[tag_start..tag_start + tag_len];
            let value_start = tag_start + tag_len + 1;
            if key.starts_with('/') {
                body = &body[value_start..];
                continue;
            }
            let end_tag = format!("{P}</{key}>");
            let (value, next) = match body[value_start..].find(&end_tag) {
                Some(j) => (&body[value_start..value_start + j], value_start + j + end_tag.len()),
                None => (&body[value_start..], body.len()),
            };
            params.push((key.trim().to_string(), value.to_string()));
            body = &body[next..];
        }
        calls.push(RawCall { name: name.trim().to_string(), args: RawArgs::Params(params) });
    }
    let rest = rest.replace(&format!("{P}<tool_call>"), "").replace(&format!("{P}</tool_call>"), "");
    Some((calls, rest))
}

/// Olmo 3: pythonic calls, one per line, inside `<function_calls>` … `</function_calls>`.
fn parse_olmo(s: &str) -> Option<(Vec<RawCall>, String)> {
    if !s.contains("<function_calls>") {
        return None;
    }
    let (bs, rest) = blocks(s, "<function_calls>", "</function_calls>");
    let mut calls = Vec::new();
    for b in bs {
        if b.contains("<invoke") {
            return None; // the XML dialect (`parse_invoke`)
        }
        // one call per line: make it the list the pythonic parser reads
        let list = format!("[{}]", b.trim().replace(")\r\n", "),\n").replace(")\n", "),\n"));
        calls.extend(parse_pythonic(&list)?.0);
    }
    Some((calls, rest))
}

fn parse_llama_json(s: &str) -> Option<(Vec<RawCall>, String)> {
    let mut t = s.trim();
    t = t.strip_prefix("<|python_tag|>").unwrap_or(t).trim();
    if let Some(r) = t.strip_prefix("```json") {
        t = r.trim().trim_end_matches("```").trim();
    } else if let Some(r) = t.strip_prefix("```") {
        t = r.trim().trim_end_matches("```").trim();
    }
    if !t.starts_with('{') && !t.starts_with('[') {
        return None;
    }
    // Possibly several calls separated by ';'
    let mut calls = Vec::new();
    if let Ok((v, _)) = parse_lenient(t) {
        match v {
            Value::Array(items) => calls.extend(items.iter().filter_map(json_call)),
            obj @ Value::Object(_) => calls.extend(json_call(&obj)),
            _ => {}
        }
    } else {
        for part in t.split(';') {
            if let Ok((v, _)) = parse_lenient(part.trim()) {
                calls.extend(json_call(&v));
            }
        }
    }
    if calls.is_empty() {
        return None;
    }
    Some((calls, String::new()))
}

fn parse_pythonic(s: &str) -> Option<(Vec<RawCall>, String)> {
    let t = s.trim();
    let t = t.strip_prefix("<|python_start|>").unwrap_or(t);
    let t = t.strip_suffix("<|python_end|>").unwrap_or(t).trim();
    if !(t.starts_with('[') && t.ends_with(']')) {
        return None;
    }
    let mut p = PyParser { s: t.as_bytes(), i: 1 };
    let mut calls = Vec::new();
    loop {
        p.ws();
        if p.peek() == Some(b']') {
            break;
        }
        let name = p.ident()?;
        p.ws();
        if p.next()? != b'(' {
            return None;
        }
        let mut args = Map::new();
        loop {
            p.ws();
            if p.peek() == Some(b')') {
                p.i += 1;
                break;
            }
            let key = p.ident()?;
            p.ws();
            if p.next()? != b'=' {
                return None;
            }
            let val = p.value()?;
            args.insert(key, val);
            p.ws();
            match p.next()? {
                b',' => continue,
                b')' => break,
                _ => return None,
            }
        }
        calls.push(RawCall { name, args: RawArgs::Value(Value::Object(args)) });
        p.ws();
        match p.peek() {
            Some(b',') => p.i += 1,
            Some(b']') => break,
            _ => return None,
        }
    }
    Some((calls, String::new()))
}

struct PyParser<'a> {
    s: &'a [u8],
    i: usize,
}

impl PyParser<'_> {
    fn peek(&self) -> Option<u8> {
        self.s.get(self.i).copied()
    }
    fn next(&mut self) -> Option<u8> {
        let c = self.peek()?;
        self.i += 1;
        Some(c)
    }
    fn ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\n' | b'\t' | b'\r')) {
            self.i += 1;
        }
    }
    fn ident(&mut self) -> Option<String> {
        let start = self.i;
        while matches!(self.peek(), Some(c) if c.is_ascii_alphanumeric() || c == b'_' || c == b'.') {
            self.i += 1;
        }
        if self.i == start {
            return None;
        }
        Some(String::from_utf8_lossy(&self.s[start..self.i]).to_string())
    }
    fn value(&mut self) -> Option<Value> {
        self.ws();
        match self.peek()? {
            b'"' | b'\'' => {
                let q = self.next()?;
                let mut out = Vec::new();
                loop {
                    let c = self.next()?;
                    if c == b'\\' {
                        let n = self.next()?;
                        out.push(match n {
                            b'n' => b'\n',
                            b't' => b'\t',
                            b'r' => b'\r',
                            other => other,
                        });
                    } else if c == q {
                        break;
                    } else {
                        out.push(c);
                    }
                }
                Some(Value::String(String::from_utf8_lossy(&out).to_string()))
            }
            b'[' => {
                self.i += 1;
                let mut items = Vec::new();
                loop {
                    self.ws();
                    if self.peek()? == b']' {
                        self.i += 1;
                        break;
                    }
                    items.push(self.value()?);
                    self.ws();
                    match self.next()? {
                        b',' => continue,
                        b']' => break,
                        _ => return None,
                    }
                }
                Some(Value::Array(items))
            }
            b'{' => {
                self.i += 1;
                let mut m = Map::new();
                loop {
                    self.ws();
                    if self.peek()? == b'}' {
                        self.i += 1;
                        break;
                    }
                    let k = match self.value()? {
                        Value::String(s) => s,
                        other => other.to_string(),
                    };
                    self.ws();
                    if self.next()? != b':' {
                        return None;
                    }
                    let v = self.value()?;
                    m.insert(k, v);
                    self.ws();
                    match self.next()? {
                        b',' => continue,
                        b'}' => break,
                        _ => return None,
                    }
                }
                Some(Value::Object(m))
            }
            _ => {
                let start = self.i;
                while matches!(self.peek(), Some(c) if c.is_ascii_alphanumeric() || c == b'.' || c == b'-' || c == b'+' || c == b'_')
                {
                    self.i += 1;
                }
                let tok = String::from_utf8_lossy(&self.s[start..self.i]).to_string();
                match tok.as_str() {
                    "True" | "true" => Some(Value::Bool(true)),
                    "False" | "false" => Some(Value::Bool(false)),
                    "None" | "null" => Some(Value::Null),
                    _ => {
                        if let Ok(i) = tok.parse::<i64>() {
                            Some(Value::from(i))
                        } else if let Ok(f) = tok.parse::<f64>() {
                            Some(Value::from(f))
                        } else {
                            None
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tools() -> Vec<ToolSpec> {
        vec![
            ToolSpec {
                name: "get_weather".into(),
                description: String::new(),
                parameters: json!({"type":"object","properties":{"city":{"type":"string"},"days":{"type":"integer"}}}),
            },
            ToolSpec {
                name: "write_file".into(),
                description: String::new(),
                parameters: json!({"type":"object","properties":{"path":{"type":"string"},"content":{"type":"string"}}}),
            },
        ]
    }

    fn args(c: &ToolCall) -> Value {
        serde_json::from_str(&c.arguments).unwrap()
    }

    #[test]
    fn hermes() {
        let r = parse("Let me check.\n<tool_call>\n{\"name\": \"get_weather\", \"arguments\": {\"city\": \"Paris\"}}\n</tool_call>", &tools());
        assert_eq!(r.format, Some("hermes"));
        assert_eq!(r.calls[0].name, "get_weather");
        assert_eq!(args(&r.calls[0]), json!({"city":"Paris"}));
        assert_eq!(r.content, "Let me check.");
    }

    #[test]
    fn hermes_two_calls_unclosed() {
        let r = parse(
            "<tool_call>{\"name\":\"get_weather\",\"arguments\":{\"city\":\"A\"}}</tool_call><tool_call>{\"name\":\"get_weather\",\"arguments\":{\"city\":\"B\"",
            &tools(),
        );
        assert_eq!(r.calls.len(), 2);
        assert_eq!(args(&r.calls[1]), json!({"city":"B"}));
    }

    #[test]
    fn qwen3_coder_xml_types() {
        let r = parse(
            "<tool_call>\n<function=get_weather>\n<parameter=city>\nNew York\n</parameter>\n<parameter=days>\n3\n</parameter>\n</function>\n</tool_call>",
            &tools(),
        );
        assert_eq!(r.format, Some("qwen3_coder"));
        assert_eq!(args(&r.calls[0]), json!({"city":"New York","days":3}));
    }

    #[test]
    fn qwen_xml_keeps_string_content_verbatim() {
        let r = parse(
            "<tool_call><function=write_file><parameter=path>a.json</parameter><parameter=content>\n{\"x\": 1}\n</parameter></function></tool_call>",
            &tools(),
        );
        assert_eq!(args(&r.calls[0])["content"], json!("{\"x\": 1}"));
    }

    #[test]
    fn glm() {
        let r = parse("<tool_call>get_weather\n<arg_key>city</arg_key>\n<arg_value>Paris</arg_value>\n<arg_key>days</arg_key>\n<arg_value>2</arg_value>\n</tool_call>", &tools());
        assert_eq!(r.format, Some("glm45"));
        assert_eq!(args(&r.calls[0]), json!({"city":"Paris","days":2}));
    }

    #[test]
    fn llama3_json() {
        let r = parse("{\"name\": \"get_weather\", \"parameters\": {\"city\": \"Rome\"}}", &tools());
        assert_eq!(r.format, Some("llama3_json"));
        assert_eq!(args(&r.calls[0]), json!({"city":"Rome"}));
        let r = parse("<|python_tag|>{\"name\": \"get_weather\", \"parameters\": {\"city\": \"Oslo\"}}", &tools());
        assert_eq!(args(&r.calls[0]), json!({"city":"Oslo"}));
    }

    #[test]
    fn mistral_both_formats() {
        let r = parse("[TOOL_CALLS] [{\"name\": \"get_weather\", \"arguments\": {\"city\": \"Lyon\"}}]", &tools());
        assert_eq!(args(&r.calls[0]), json!({"city":"Lyon"}));
        let r = parse("[TOOL_CALLS]get_weather[ARGS]{\"city\": \"Nice\"}", &tools());
        assert_eq!(args(&r.calls[0]), json!({"city":"Nice"}));
    }

    #[test]
    fn deepseek_v3_and_v31() {
        let v3 = "<｜tool▁calls▁begin｜><｜tool▁call▁begin｜>function<｜tool▁sep｜>get_weather\n```json\n{\"city\": \"Kyiv\"}\n```<｜tool▁call▁end｜><｜tool▁calls▁end｜>";
        let r = parse(v3, &tools());
        assert_eq!(r.format, Some("deepseek"));
        assert_eq!(args(&r.calls[0]), json!({"city":"Kyiv"}));
        let v31 = "<｜tool▁calls▁begin｜><｜tool▁call▁begin｜>get_weather<｜tool▁sep｜>{\"city\": \"Riga\"}<｜tool▁call▁end｜><｜tool▁calls▁end｜>";
        assert_eq!(args(&parse(v31, &tools()).calls[0]), json!({"city":"Riga"}));
    }

    #[test]
    fn kimi() {
        let s = "<|tool_calls_section_begin|><|tool_call_begin|>functions.get_weather:0<|tool_call_argument_begin|>{\"city\": \"Lima\"}<|tool_call_end|><|tool_calls_section_end|>";
        let r = parse(s, &tools());
        assert_eq!(r.format, Some("kimi_k2"));
        assert_eq!(args(&r.calls[0]), json!({"city":"Lima"}));
    }

    #[test]
    fn pythonic() {
        let r =
            parse("[get_weather(city=\"San Francisco\", days=2), write_file(path='a.txt', content='hi\\n')]", &tools());
        assert_eq!(r.format, Some("pythonic"));
        assert_eq!(r.calls.len(), 2);
        assert_eq!(args(&r.calls[0]), json!({"city":"San Francisco","days":2}));
        assert_eq!(args(&r.calls[1]), json!({"path":"a.txt","content":"hi\n"}));
    }

    #[test]
    fn unknown_tool_names_rejected() {
        let r = parse("<tool_call>{\"name\": \"rm_rf\", \"arguments\": {}}</tool_call>", &tools());
        assert!(r.calls.is_empty());
        let r = parse("Here is an example: [foo(a=1)]", &tools());
        assert!(r.calls.is_empty());
    }

    #[test]
    fn plain_text_untouched() {
        let r = parse("All done! The tests pass.", &tools());
        assert!(r.calls.is_empty());
        assert_eq!(r.content, "All done! The tests pass.");
    }

    /// Three formats wrap calls in `<tool_call>`, so the order they are tried in matters:
    /// the model's declared format goes first.
    #[test]
    fn declared_format_is_tried_first() {
        let order = |declared| parse_order(declared).map(|(name, _)| *name).collect::<Vec<_>>();
        let shared = |declared| {
            order(declared).into_iter().filter(|n| ["qwen3_coder", "glm45", "hermes"].contains(n)).collect::<Vec<_>>()
        };
        assert_eq!(shared(None), ["qwen3_coder", "glm45", "hermes"]);
        assert_eq!(shared(Some("hermes")), ["hermes", "qwen3_coder", "glm45"]);
        assert_eq!(order(Some(" pythonic "))[..2], ["pythonic", "inkling"]);
        assert_eq!(order(Some("zaya"))[0], "zaya");
        // not formats: the usual order, and nothing is lost
        assert_eq!(order(Some("auto")), order(None));
        assert_eq!(order(Some("nonsense")), order(None));
        assert_eq!(order(Some("deepseek")).len(), PARSERS.len());

        // whatever was declared, every format still reads its own markup
        let hermes =
            "<tool_call>\n{\"name\": \"write_file\", \"arguments\": {\"path\": \"a.txt\", \"content\": \"hi\"}}\n</tool_call>";
        for declared in [None, Some("hermes"), Some("glm45"), Some("qwen3_coder"), Some("auto")] {
            let r = parse_as(hermes, &tools(), declared);
            assert_eq!(r.calls.len(), 1, "{declared:?}");
            assert_eq!(r.calls[0].name, "write_file", "{declared:?}");
            assert_eq!(args(&r.calls[0]), json!({"path": "a.txt", "content": "hi"}), "{declared:?}");
        }
        assert_eq!(parse_as(hermes, &tools(), Some("hermes")).format, Some("hermes"));
    }

    #[test]
    fn inkling_content_blocks() {
        let one = "<|message_model|><|content_invoke_tool_json|>{\"name\":\"get_weather\",\"args\":{\"city\":\"SF\"}}<|end_message|>";
        let r = parse(one, &tools());
        assert_eq!(r.format, Some("inkling"));
        assert_eq!(r.calls.len(), 1);
        assert_eq!(r.calls[0].name, "get_weather");
        assert_eq!(args(&r.calls[0]), json!({"city": "SF"}));
        assert_eq!(r.content, "");

        // thinking, a text block and two calls; keys in either order; the other terminator
        let several = concat!(
            "<|message_model|><|content_thinking|>The user wants weather, then a file.<|end_message|>",
            "<|message_model|><|content_text|>Checking the weather first.<|end_message|>",
            "<|message_model|><|content_invoke_tool_json|>\n{\"args\":{\"city\":\"San Francisco\",\"days\":2},\"name\":\"get_weather\"}<|end_message|>",
            "<|message_model|><|content_invoke_tool_json|>{\"name\":\"write_file\",\"arguments\":{\"path\":\"a.txt\",\"content\":\"hi\"}}<|content_model_end_sampling|>",
        );
        let r = parse(several, &tools());
        assert_eq!(r.calls.len(), 2);
        assert_eq!(args(&r.calls[0]), json!({"city": "San Francisco", "days": 2}));
        assert_eq!(
            (r.calls[1].name.as_str(), args(&r.calls[1])),
            ("write_file", json!({"path": "a.txt", "content": "hi"}))
        );
        assert_eq!(r.content, "Checking the weather first.", "text kept, thinking and framing gone");

        // the tool name between the role and the kind marker; the object is the arguments
        let named = "<|message_model|>write_file<|content_invoke_tool_json|>{\"path\":\"a.txt\",\"content\":\"name\"}<|end_message|>";
        let r = parse(named, &tools());
        assert_eq!(
            (r.calls[0].name.as_str(), args(&r.calls[0])),
            ("write_file", json!({"path": "a.txt", "content": "name"}))
        );

        // without the special tokens the call is a bare object, read as before
        let bare = "{\"name\":\"get_weather\",\"args\":{\"city\":\"SF\"}}";
        let r = parse_as(bare, &tools(), Some("inkling"));
        assert_eq!((r.calls.len(), args(&r.calls[0])), (1, json!({"city": "SF"})));
        assert_eq!(marker_start_as("{\"args\":", Some("inkling")), Some(0));
    }

    #[test]
    fn gemma_calls() {
        let g4 = "Sure.<|tool_call>call:get_weather{city:<|\"|>San Francisco, CA<|\"|>,days:2}<tool_call|>";
        let r = parse(g4, &tools());
        assert_eq!(r.format, Some("gemma4"));
        assert_eq!(r.calls[0].name, "get_weather");
        assert_eq!(args(&r.calls[0]), json!({"city": "San Francisco, CA", "days": 2}));
        assert_eq!(r.content, "Sure.");
        // nested values and two calls
        let nested = "<|tool_call>call:write_file{path:<|\"|>a.json<|\"|>,content:<|\"|>{\"k\": [1, 2]}<|\"|>}<tool_call|><|tool_call>call:get_weather{city:<|\"|>Oslo<|\"|>,days:1}<tool_call|>";
        let r = parse(nested, &tools());
        assert_eq!(r.calls.len(), 2);
        assert_eq!(args(&r.calls[0]), json!({"path": "a.json", "content": "{\"k\": [1, 2]}"}));
        // FunctionGemma: the same call syntax with other tokens
        let fg = "<start_function_call>call:get_weather{city:<escape>London<escape>}<end_function_call>";
        let r = parse(fg, &tools());
        assert_eq!((r.calls.len(), args(&r.calls[0])), (1, json!({"city": "London"})));
        // objects, lists and scalars inside the arguments
        let mut p = GemmaArgs { s: "{a:[1,2.5,true],b:{c:null,d:<q>x,y<q>},e:word}", i: 0, quote: "<q>" };
        assert_eq!(p.value().unwrap(), json!({"a": [1, 2.5, true], "b": {"c": null, "d": "x,y"}, "e": "word"}));
    }

    #[test]
    fn muse_atem() {
        let raw = r#"<|start|>assistant to=get_weather<|message|><atem:function_calls><atem:invoke name="get_weather"><atem:parameter name="city">Oslo</atem:parameter><atem:parameter name="days">2</atem:parameter></atem:invoke></atem:function_calls><|eom|>"#;
        let result = parse_as(raw, &tools(), Some("muse_glimmer"));
        assert_eq!(result.calls.len(), 1);
        assert_eq!(result.format, Some("muse_glimmer"));
        assert!(result.content.is_empty());
        assert!(parse_as(raw.split("</atem:invoke>").next().unwrap(), &tools(), Some("muse_glimmer")).calls.is_empty());
    }

    #[test]
    fn deepseek_v4_dsml() {
        let c = "I'll check.\n\n<｜DSML｜tool_calls>\n<｜DSML｜invoke name=\"get_weather\">\n<｜DSML｜parameter name=\"city\" string=\"true\">杭州</｜DSML｜parameter>\n<｜DSML｜parameter name=\"days\" string=\"false\">2</｜DSML｜parameter>\n</｜DSML｜invoke>\n<｜DSML｜invoke name=\"write_file\">\n<｜DSML｜parameter name=\"path\" string=\"true\">a.txt</｜DSML｜parameter>\n<｜DSML｜parameter name=\"content\" string=\"true\">12</｜DSML｜parameter>\n</｜DSML｜invoke>\n</｜DSML｜tool_calls>";
        let r = parse(c, &tools());
        assert_eq!(r.format, Some("deepseek_v4"));
        assert_eq!(r.calls.len(), 2);
        assert_eq!(args(&r.calls[0]), json!({"city": "杭州", "days": 2}));
        assert_eq!(args(&r.calls[1]), json!({"path": "a.txt", "content": "12"}), "a marked string stays a string");
        assert_eq!(r.content, "I'll check.");
        // V3.2 wraps the same calls in `function_calls`
        let v32 = "<｜DSML｜function_calls>\n<｜DSML｜invoke name=\"get_weather\">\n<｜DSML｜parameter name=\"city\" string=\"true\">Paris</｜DSML｜parameter>\n</｜DSML｜invoke>\n</｜DSML｜function_calls>";
        let r = parse(v32, &tools());
        assert_eq!((r.calls.len(), r.content.as_str()), (1, ""));
    }

    #[test]
    fn minimax_calls() {
        let m3 = "]<]minimax[>[<tool_call>\n]<]minimax[>[<invoke name=\"get_weather\">\n]<]minimax[>[<city>SF]<]minimax[>[</city>\n]<]minimax[>[<days>2]<]minimax[>[</days>\n]<]minimax[>[</invoke>\n]<]minimax[>[</tool_call>";
        let r = parse(m3, &tools());
        assert_eq!(r.format, Some("minimax_m3"));
        assert_eq!((r.calls.len(), r.calls[0].name.as_str()), (1, "get_weather"));
        assert_eq!(args(&r.calls[0]), json!({"city": "SF", "days": 2}), "typed by the tool's schema");
        assert_eq!(r.content, "");
        // a value may hold angle brackets: only prefixed tags are markup
        let html = "]<]minimax[>[<tool_call>]<]minimax[>[<invoke name=\"write_file\">]<]minimax[>[<path>a.html]<]minimax[>[</path>]<]minimax[>[<content><p>hi</p>]<]minimax[>[</content>]<]minimax[>[</invoke>]<]minimax[>[</tool_call>";
        let r = parse(html, &tools());
        assert_eq!(args(&r.calls[0]), json!({"path": "a.html", "content": "<p>hi</p>"}));

        let m2 = "Writing it.\n<minimax:tool_call>\n<invoke name=\"write_file\">\n<parameter name=\"path\">a.txt</parameter>\n<parameter name=\"content\">hi</parameter>\n</invoke>\n</minimax:tool_call>";
        let r = parse(m2, &tools());
        assert_eq!(r.format, Some("minimax_m2"));
        assert_eq!(args(&r.calls[0]), json!({"path": "a.txt", "content": "hi"}));
        assert_eq!(r.content, "Writing it.");
    }

    #[test]
    fn olmo_and_zaya() {
        let olmo = "<function_calls>\nget_weather(city=\"SF\", days=2)\nwrite_file(path=\"a.txt\", content=\"hi\")\n</function_calls>";
        let r = parse(olmo, &tools());
        assert_eq!(r.format, Some("olmo3"));
        assert_eq!(r.calls.len(), 2);
        assert_eq!(args(&r.calls[0]), json!({"city": "SF", "days": 2}));
        assert_eq!(r.content, "");

        let zaya = "<zyphra_tool_call>\n<function=get_weather>\n<parameter=city>\nSF\n</parameter>\n<parameter=days>\n2\n</parameter>\n</function>\n</zyphra_tool_call>";
        let r = parse(zaya, &tools());
        assert_eq!(r.calls.len(), 1);
        assert_eq!(args(&r.calls[0]), json!({"city": "SF", "days": 2}));
        assert_eq!(r.content, "", "the wrapper is markup too");
        assert_eq!(parse_as(zaya, &tools(), Some("zaya")).format, Some("zaya"));
    }

    #[test]
    fn new_markers_are_held_back() {
        for (content, at) in [
            ("ok <|message_model|><|content_invoke_tool_json|>{", 3),
            ("ok <|tool_call>call:", 3),
            ("ok <start_function_call>call:", 3),
            ("ok <｜DSML｜tool_calls>", 3),
            ("ok ]<]minimax[>[<tool_call>", 3),
            ("ok <minimax:tool_call>", 3),
            ("ok <function_calls>", 3),
            ("ok <zyphra_tool_call>", 3),
            // a marker that has only begun to arrive
            ("ok <|content_inv", 3),
            ("ok ]<]mini", 3),
        ] {
            assert_eq!(marker_start(content), Some(at), "{content}");
        }
    }

    #[test]
    fn bare_calls_are_held_back_for_models_that_declare_them() {
        assert_eq!(marker_start_as("[write_file(path=", Some("pythonic")), Some(0));
        assert_eq!(marker_start_as("  {\"na", Some("llama3_json")), Some(2));
        // not for other models: a reply may well open with a bracket
        assert_eq!(marker_start_as("[write_file(path=", None), None);
        assert_eq!(marker_start_as("[1] see the docs", Some("hermes")), None);
        // markers behave as before
        assert_eq!(marker_start_as("hi <tool_call>{", Some("pythonic")), Some(3));
    }

    #[test]
    fn markers() {
        assert_eq!(marker_start("hi <tool_call>{"), Some(3));
        assert_eq!(marker_start("hi <tool_ca"), Some(3));
        assert_eq!(marker_start("{\"name\": \"x\"}"), Some(0));
        assert_eq!(marker_start("plain text"), None);
    }
}
