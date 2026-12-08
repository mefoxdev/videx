//! A client of any OpenAI-compatible chat completions API (OpenAI,
//! OpenRouter, DeepSeek, Qwen, Mistral, a local llama.cpp / Ollama / LM Studio
//! server) with function calling and streaming.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Message {
    pub role: String,
    /// A string, or an array of parts (text, image_url).
    #[serde(default)]
    pub content: Value,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ToolCall>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tool_call_id: String,
    /// The model's thinking (DeepSeek, Qwen). It is kept and sent back:
    /// DeepSeek refuses a conversation with tools whose thinking is missing.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reasoning_content: String,
}

impl Message {
    pub fn text(role: &str, text: impl Into<String>) -> Message {
        Message {
            role: role.into(),
            content: Value::String(text.into()),
            ..Default::default()
        }
    }

    /// The content as text (parts joined, images left out).
    pub fn content_text(&self) -> String {
        match &self.content {
            Value::String(s) => s.clone(),
            Value::Array(parts) => parts.iter().filter_map(|p| p["text"].as_str()).collect(),
            _ => String::new(),
        }
    }

    pub fn image_count(&self) -> usize {
        match &self.content {
            Value::Array(parts) => parts.iter().filter(|p| p["type"] == "image_url").count(),
            _ => 0,
        }
    }
}

pub fn image_part(png: &[u8]) -> Value {
    use base64::Engine;
    let b64 = base64::engine::general_purpose::STANDARD.encode(png);
    json!({"type": "image_url", "image_url": {"url": format!("data:image/png;base64,{b64}")}})
}

pub fn text_part(text: &str) -> Value {
    json!({"type": "text", "text": text})
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct ToolCall {
    #[serde(default)]
    pub id: String,
    #[serde(default, rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub function: FunctionCall,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct FunctionCall {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub arguments: String,
}

/// A function the model may call.
pub fn tool(name: &str, description: &str, parameters: &Value) -> Value {
    json!({"type": "function", "function": {"name": name, "description": description, "parameters": parameters}})
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
pub struct Usage {
    #[serde(default)]
    pub prompt_tokens: u64,
    #[serde(default)]
    pub completion_tokens: u64,
}

#[derive(Default)]
pub struct Request<'a> {
    pub messages: &'a [Message],
    pub tools: &'a [Value],
    pub max_tokens: u32,
    pub temperature: Option<f64>,
    /// Extra fields of the body, over the client's own.
    pub extra: Map<String, Value>,
}

#[derive(Debug, Default)]
pub struct Response {
    pub message: Message,
    pub finish_reason: String,
    pub usage: Usage,
}

#[derive(Clone, Default)]
pub struct Client {
    pub base_url: String,
    pub api_key: String,
    pub model: String,
    pub headers: BTreeMap<String, String>,
    pub extra: Map<String, Value>,
}

/// Bounds one answer.
pub const MAX_RESPONSE_BYTES: u64 = 32 << 20;

pub const CANCELLED: &str = "stopped";

/// Receives the answer as it streams: (piece, is it the model's thinking).
pub type OnDelta<'a> = dyn FnMut(&str, bool) + 'a;

impl Client {
    /// Runs one request. With `on_text` the answer is streamed and arrives
    /// piece by piece. `cancel` stops it between pieces.
    pub fn complete(
        &self,
        req: Request,
        on_text: Option<&mut OnDelta<'_>>,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Response, String> {
        if self.base_url.is_empty() || self.model.is_empty() {
            return Err("the AI is not set up: base URL and model are needed".into());
        }
        let mut body = self.extra.clone();
        for (k, v) in req.extra {
            body.insert(k, v);
        }
        body.insert("model".into(), json!(self.model));
        body.insert(
            "messages".into(),
            serde_json::to_value(req.messages).unwrap(),
        );
        if !req.tools.is_empty() {
            body.insert("tools".into(), Value::Array(req.tools.to_vec()));
        }
        if req.max_tokens > 0 {
            body.insert("max_tokens".into(), json!(req.max_tokens));
        }
        if let Some(t) = req.temperature {
            body.insert("temperature".into(), json!(t));
        }
        let stream = on_text.is_some();
        if stream {
            body.insert("stream".into(), json!(true));
            body.insert("stream_options".into(), json!({"include_usage": true}));
        }
        let data = serde_json::to_vec(&body).map_err(|e| e.to_string())?;
        let url = format!("{}/chat/completions", self.base_url.trim_end_matches('/'));
        let agent = http_agent(Duration::from_secs(600));

        let mut attempt = 0;
        let mut resp = loop {
            let mut r = agent.post(&url).header("Content-Type", "application/json");
            if !self.api_key.is_empty() {
                r = r.header("Authorization", &format!("Bearer {}", self.api_key));
            }
            for (k, v) in &self.headers {
                r = r.header(k, v);
            }
            let resp = r
                .send(&data[..])
                .map_err(|e| format!("the AI service could not be reached: {e}"))?;
            let code = resp.status().as_u16();
            // busy or overloaded: wait and try again, a few times
            if (code == 429 || code >= 500) && attempt < 3 {
                sleep_cancellable(Duration::from_secs(2 << attempt), cancel)?;
                attempt += 1;
                continue;
            }
            break resp;
        };
        let status = resp.status();
        let content_type = resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        let reader = resp.body_mut().as_reader().take(MAX_RESPONSE_BYTES);
        if status.as_u16() != 200 {
            let mut msg = String::new();
            let _ = reader.take(4096).read_to_string(&mut msg);
            return Err(format!(
                "the AI service answered {status}: {}",
                api_error(&msg)
            ));
        }
        if !stream || !content_type.starts_with("text/event-stream") {
            let r: Value = serde_json::from_reader(reader)
                .map_err(|e| format!("the AI service sent a bad answer: {e}"))?;
            let choice = r["choices"].get(0).ok_or("the AI service sent no answer")?;
            let message: Message = serde_json::from_value(choice["message"].clone())
                .map_err(|e| format!("the AI service sent a bad answer: {e}"))?;
            let out = Response {
                message,
                finish_reason: choice["finish_reason"].as_str().unwrap_or("").into(),
                usage: serde_json::from_value(r["usage"].clone()).unwrap_or_default(),
            };
            if let Some(f) = on_text {
                if !out.message.reasoning_content.is_empty() {
                    f(&out.message.reasoning_content, true);
                }
                f(&out.message.content_text(), false);
            }
            return Ok(out);
        }
        read_stream(reader, on_text.unwrap(), cancel)
    }
}

pub fn http_agent(timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .http_status_as_error(false)
        .build()
        .into()
}

fn sleep_cancellable(d: Duration, cancel: &Arc<AtomicBool>) -> Result<(), String> {
    let end = std::time::Instant::now() + d;
    while std::time::Instant::now() < end {
        if cancel.load(Ordering::Relaxed) {
            return Err(CANCELLED.into());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

/// The message of an error body.
fn api_error(body: &str) -> String {
    serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v["error"]["message"].as_str().map(String::from))
        .unwrap_or_else(|| body.trim().to_string())
}

fn read_stream(
    r: impl Read,
    on_text: &mut OnDelta<'_>,
    cancel: &Arc<AtomicBool>,
) -> Result<Response, String> {
    let mut out = Response {
        message: Message {
            role: "assistant".into(),
            ..Default::default()
        },
        ..Default::default()
    };
    let mut text = String::new();
    let mut calls: Vec<ToolCall> = Vec::new();
    for line in BufReader::new(r).lines() {
        if cancel.load(Ordering::Relaxed) {
            return Err(CANCELLED.into());
        }
        let line = line.map_err(|e| format!("the AI answer broke off: {e}"))?;
        let Some(payload) = line.strip_prefix("data:") else {
            continue;
        };
        let payload = payload.trim();
        if payload == "[DONE]" {
            break;
        }
        let Ok(ev) = serde_json::from_str::<Value>(payload) else {
            continue;
        };
        if let Some(m) = ev["error"]["message"].as_str() {
            return Err(format!("the AI service: {m}"));
        }
        if let Ok(u) = serde_json::from_value::<Usage>(ev["usage"].clone())
            && !ev["usage"].is_null()
        {
            out.usage = u;
        }
        for ch in ev["choices"].as_array().into_iter().flatten() {
            let d = &ch["delta"];
            if let Some(s) = d["reasoning_content"].as_str() {
                out.message.reasoning_content.push_str(s);
                if !s.is_empty() {
                    on_text(s, true);
                }
            }
            if let Some(s) = d["content"].as_str()
                && !s.is_empty()
            {
                text.push_str(s);
                on_text(s, false);
            }
            for tc in d["tool_calls"].as_array().into_iter().flatten() {
                let i = tc["index"].as_u64().unwrap_or(0) as usize;
                if i > 128 {
                    continue;
                }
                while calls.len() <= i {
                    calls.push(ToolCall {
                        kind: "function".into(),
                        ..Default::default()
                    });
                }
                let c = &mut calls[i];
                if let Some(id) = tc["id"].as_str().filter(|s| !s.is_empty()) {
                    c.id = id.into();
                }
                if let Some(n) = tc["function"]["name"].as_str() {
                    c.function.name.push_str(n);
                }
                if let Some(a) = tc["function"]["arguments"].as_str() {
                    c.function.arguments.push_str(a);
                }
            }
            if let Some(f) = ch["finish_reason"].as_str() {
                out.finish_reason = f.into();
            }
        }
    }
    out.message.content = Value::String(text);
    for (i, c) in calls.iter_mut().enumerate() {
        if c.id.is_empty() {
            c.id = format!("call_{i}");
        }
    }
    out.message.tool_calls = calls;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stream_joins_text_thinking_and_calls() {
        let body = concat!(
            "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"hm\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"Hel\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"lo\",\"tool_calls\":[{\"index\":0,\"id\":\"c1\",\"function\":{\"name\":\"read_\",\"arguments\":\"{\\\"pa\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"name\":\"file\",\"arguments\":\"th\\\":1}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":5}}\n\n",
            "data: [DONE]\n\n"
        );
        let mut seen = String::new();
        let r = read_stream(
            body.as_bytes(),
            &mut |s, thinking| {
                if !thinking {
                    seen.push_str(s)
                }
            },
            &Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
        assert_eq!(seen, "Hello");
        assert_eq!(r.message.content_text(), "Hello");
        assert_eq!(r.message.reasoning_content, "hm");
        assert_eq!(r.message.tool_calls[0].function.name, "read_file");
        assert_eq!(r.message.tool_calls[0].function.arguments, "{\"path\":1}");
        assert_eq!(r.usage.prompt_tokens, 10);
        assert_eq!(r.finish_reason, "tool_calls");
    }

    #[test]
    fn message_json_matches_the_go_agent() {
        let m = Message::text("tool", "ok");
        let mut m = m;
        m.tool_call_id = "c1".into();
        assert_eq!(
            serde_json::to_string(&m).unwrap(),
            r#"{"role":"tool","content":"ok","tool_call_id":"c1"}"#
        );
    }
}

// ---------------------------------------------------------------------------
// DeepSeek's own tool-call markup ("DSML") sometimes leaks into the text
// instead of arriving as tool_calls. It is cut out of the text, and its calls
// are read so the agent can still run them.

const DSML: &str = "DSML";

/// Where leaked markup starts: the '<' just before a "DSML" marker.
fn dsml_start(text: &str) -> Option<usize> {
    let i = text.find(DSML)?;
    let head = &text[..i];
    head.rfind('<').filter(|&lt| i - lt <= 8)
}

/// The text without leaked tool-call markup.
pub fn strip_dsml(text: &str) -> String {
    match dsml_start(text) {
        Some(s) => text[..s].trim_end().to_string(),
        None => text.to_string(),
    }
}

pub fn has_dsml(text: &str) -> bool {
    dsml_start(text).is_some()
}

fn attr<'a>(tag: &'a str, name: &str) -> Vec<&'a str> {
    let key = format!("{name}=\"");
    let mut out = vec![];
    let mut rest = tag;
    while let Some(i) = rest.find(&key) {
        rest = &rest[i + key.len()..];
        if let Some(j) = rest.find('"') {
            out.push(&rest[..j]);
            rest = &rest[j..];
        }
    }
    out
}

/// The calls in leaked markup: (tool name, arguments as JSON text).
pub fn parse_dsml(text: &str) -> Vec<(String, String)> {
    let Some(start) = dsml_start(text) else {
        return vec![];
    };
    let body = &text[start..];
    let mut calls = vec![];
    for chunk in body.split("invoke ").skip(1) {
        let Some(end) = chunk.find('>') else { continue };
        let tag = &chunk[..end];
        // the model may repeat name=""; the last one is the tool
        let Some(name) = attr(tag, "name").last().map(|s| s.to_string()) else {
            continue;
        };
        let mut args = serde_json::Map::new();
        for p in chunk[end..].split("parameter ").skip(1) {
            let Some(pe) = p.find('>') else { continue };
            let ptag = &p[..pe];
            let Some(pname) = attr(ptag, "name").first().map(|s| s.to_string()) else {
                continue;
            };
            let raw = &p[pe + 1..];
            let raw = raw.find("</").map(|k| &raw[..k]).unwrap_or(raw).trim();
            let is_string = attr(ptag, "string")
                .first()
                .map(|s| *s == "true")
                .unwrap_or(false);
            let value = if is_string {
                Value::String(raw.to_string())
            } else {
                serde_json::from_str(raw).unwrap_or_else(|_| Value::String(raw.to_string()))
            };
            match (pname.as_str(), value) {
                ("parameters" | "arguments", Value::Object(m)) => args.extend(m),
                (_, v) => {
                    args.insert(pname, v);
                }
            }
        }
        calls.push((name, Value::Object(args).to_string()));
    }
    calls
}

#[cfg(test)]
mod dsml_tests {
    use super::*;

    const LEAK: &str = "Let me look.\n<｜DSML｜function_calls>\n<｜DSML｜invoke name=\"tool\" name=\"list_files\">\n<｜DSML｜parameter name=\"parameters\" string=\"false\">{\"path\": \".\"}</｜DSML｜parameter>\n<｜DSML｜parameter name=\"mode\" string=\"true\">short</｜DSML｜parameter>\n</｜DSML｜invoke>\n</｜DSML｜function_calls>";

    #[test]
    fn strips_and_parses_leaked_calls() {
        assert_eq!(strip_dsml(LEAK), "Let me look.");
        let calls = parse_dsml(LEAK);
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, "list_files");
        let args: Value = serde_json::from_str(&calls[0].1).unwrap();
        assert_eq!(args["path"], ".");
        assert_eq!(args["mode"], "short");
        assert_eq!(strip_dsml("no markup <b>here</b>"), "no markup <b>here</b>");
    }
}
