//! Multi-provider LLM HTTP adapters (Local Ollama, Google Gemini,
//! OpenAI-compatible, Anthropic Claude) using the system `curl` binary so
//! ConsLab adds zero external HTTP/TLS crate dependencies.

use std::io::Write;
use std::process::Stdio;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

/// Supported LLM backends for the In-App AI Copilot.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AiProvider {
    #[default]
    Ollama,
    Gemini,
    OpenAiCompatible,
    Anthropic,
}

impl AiProvider {
    pub const ALL: [AiProvider; 4] = [
        AiProvider::Ollama,
        AiProvider::Gemini,
        AiProvider::OpenAiCompatible,
        AiProvider::Anthropic,
    ];

    pub fn label(self) -> &'static str {
        match self {
            AiProvider::Ollama => "Ollama (Local / Free)",
            AiProvider::Gemini => "Google Gemini",
            AiProvider::OpenAiCompatible => "OpenAI / Compatible",
            AiProvider::Anthropic => "Anthropic Claude",
        }
    }

    pub fn default_model(self) -> &'static str {
        match self {
            AiProvider::Ollama => "qwen2.5:7b",
            AiProvider::Gemini => "gemini-2.5-flash",
            AiProvider::OpenAiCompatible => "gpt-4o-mini",
            AiProvider::Anthropic => "claude-sonnet-4-20250514",
        }
    }

    pub fn default_endpoint(self) -> &'static str {
        match self {
            AiProvider::Ollama => "http://127.0.0.1:11434",
            AiProvider::Gemini => "https://generativelanguage.googleapis.com",
            AiProvider::OpenAiCompatible => "https://api.openai.com/v1",
            AiProvider::Anthropic => "https://api.anthropic.com",
        }
    }

    pub fn requires_key(self) -> bool {
        self != AiProvider::Ollama
    }
}

/// Optional PNG frame attached to a user message for multimodal vision.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ChatImage {
    pub mime_type: String,
    pub base64_data: String,
}

/// One tool call requested by an LLM.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ToolCallRequest {
    pub id: String,
    pub name: String,
    pub args: Map<String, Value>,
    /// Preserves Gemini thoughtSignature if returned alongside functionCall.
    pub thought_signature: Option<String>,
}

/// Result of executing one [`ToolCallRequest`] in the staged sandbox.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ToolResultMsg {
    pub call_id: String,
    pub name: String,
    pub output_json: String,
    pub is_error: bool,
    pub image: Option<ChatImage>,
}

/// Role inside a conversation transcript sent to an LLM.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum TurnMessage {
    User {
        text: String,
        images: Vec<ChatImage>,
    },
    Assistant {
        text: String,
        tool_calls: Vec<ToolCallRequest>,
    },
    ToolResults(Vec<ToolResultMsg>),
}

/// Parsed response from a single LLM turn.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LlmTurnOutput {
    pub assistant_text: String,
    pub tool_calls: Vec<ToolCallRequest>,
}

/// Runs one LLM turn synchronously via `curl` (must be called on a background thread).
pub(crate) fn run_turn(
    provider: AiProvider,
    endpoint: &str,
    model: &str,
    api_key: &str,
    system_prompt: &str,
    messages: &[TurnMessage],
    tool_defs: &[Value],
) -> Result<LlmTurnOutput, String> {
    let base = endpoint.trim().trim_end_matches('/');
    let base = if base.is_empty() {
        provider.default_endpoint()
    } else {
        base
    };
    let model = if model.trim().is_empty() {
        provider.default_model()
    } else {
        model.trim()
    };

    if provider.requires_key() && api_key.trim().is_empty() {
        return Err(format!(
            "{} requires an API key. Open Copilot Settings to enter one or switch to local Ollama.",
            provider.label()
        ));
    }

    let (url, headers, body) = match provider {
        AiProvider::Ollama => (
            format!("{base}/api/chat"),
            vec![("Content-Type".to_string(), "application/json".to_string())],
            build_ollama_body(model, system_prompt, messages, tool_defs),
        ),
        AiProvider::Gemini => (
            format!("{base}/v1beta/models/{model}:generateContent"),
            vec![
                ("Content-Type".to_string(), "application/json".to_string()),
                ("x-goog-api-key".to_string(), api_key.trim().to_string()),
            ],
            build_gemini_body(system_prompt, messages, tool_defs),
        ),
        AiProvider::OpenAiCompatible => {
            let mut h = vec![("Content-Type".to_string(), "application/json".to_string())];
            if !api_key.trim().is_empty() {
                h.push((
                    "Authorization".to_string(),
                    format!("Bearer {}", api_key.trim()),
                ));
            }
            (
                format!("{base}/chat/completions"),
                h,
                build_openai_body(model, system_prompt, messages, tool_defs),
            )
        }
        AiProvider::Anthropic => (
            format!("{base}/v1/messages"),
            vec![
                ("Content-Type".to_string(), "application/json".to_string()),
                ("x-api-key".to_string(), api_key.trim().to_string()),
                ("anthropic-version".to_string(), "2023-06-01".to_string()),
            ],
            build_anthropic_body(model, system_prompt, messages, tool_defs),
        ),
    };

    let raw = curl_post_json(&url, &headers, &body)?;
    parse_response(provider, &raw)
}

/// Fetches installed model names from a local Ollama server (`/api/tags`).
pub(crate) fn fetch_ollama_models(endpoint: &str) -> Result<Vec<String>, String> {
    let base = endpoint.trim().trim_end_matches('/');
    let base = if base.is_empty() {
        AiProvider::Ollama.default_endpoint()
    } else {
        base
    };
    let url = format!("{base}/api/tags");
    let out = crate::updates::curl()
        .args(["-sS", "--max-time", "5", &url])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("could not run curl: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(format!("Ollama not reachable at {base}: {}", err.trim()));
    }
    let val: Value = serde_json::from_slice(&out.stdout)
        .map_err(|e| format!("invalid Ollama tags JSON: {e}"))?;
    let models = val["models"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|m| m["name"].as_str().map(str::to_string))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    Ok(models)
}

fn curl_post_json(
    url: &str,
    headers: &[(String, String)],
    body: &Value,
) -> Result<String, String> {
    let payload = serde_json::to_vec(body).map_err(|e| format!("JSON encode failed: {e}"))?;
    let mut cmd = crate::updates::curl();
    cmd.args(["-sS", "--max-time", "90", "-X", "POST", url]);
    for (k, v) in headers {
        cmd.arg("-H").arg(format!("{k}: {v}"));
    }
    cmd.args(["--data-binary", "@-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd.spawn().map_err(|e| format!("curl could not start: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(&payload)
            .map_err(|e| format!("failed to pipe request body: {e}"))?;
    }
    let out = child
        .wait_with_output()
        .map_err(|e| format!("curl wait failed: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(format!(
            "HTTP request failed (curl {}): {}",
            out.status.code().unwrap_or(-1),
            stderr.trim()
        ));
    }
    if stdout.trim().is_empty() {
        return Err("empty response from AI provider".into());
    }
    Ok(stdout)
}

pub(crate) fn build_openai_body(
    model: &str,
    system_prompt: &str,
    messages: &[TurnMessage],
    tool_defs: &[Value],
) -> Value {
    let mut msgs = vec![json!({"role": "system", "content": system_prompt})];
    for m in messages {
        match m {
            TurnMessage::User { text, images } => {
                if images.is_empty() {
                    msgs.push(json!({"role": "user", "content": text}));
                } else {
                    let mut content = vec![json!({"type": "text", "text": text})];
                    for img in images {
                        content.push(json!({
                            "type": "image_url",
                            "image_url": {"url": format!("data:{};base64,{}", img.mime_type, img.base64_data)}
                        }));
                    }
                    msgs.push(json!({"role": "user", "content": content}));
                }
            }
            TurnMessage::Assistant { text, tool_calls } => {
                let mut msg = json!({"role": "assistant"});
                if !text.is_empty() {
                    msg["content"] = Value::String(text.clone());
                } else {
                    msg["content"] = Value::Null;
                }
                if !tool_calls.is_empty() {
                    msg["tool_calls"] = Value::Array(
                        tool_calls
                            .iter()
                            .map(|tc| {
                                json!({
                                    "id": tc.id,
                                    "type": "function",
                                    "function": {
                                        "name": tc.name,
                                        "arguments": Value::Object(tc.args.clone()).to_string(),
                                    }
                                })
                            })
                            .collect(),
                    );
                }
                msgs.push(msg);
            }
            TurnMessage::ToolResults(results) => {
                for r in results {
                    msgs.push(json!({
                        "role": "tool",
                        "tool_call_id": r.call_id,
                        "content": r.output_json,
                    }));
                }
            }
        }
    }
    let tools: Vec<Value> = tool_defs
        .iter()
        .map(|t| {
            json!({
                "type": "function",
                "function": {
                    "name": t["name"],
                    "description": t["description"],
                    "parameters": t["inputSchema"],
                }
            })
        })
        .collect();
    let mut body = json!({
        "model": model,
        "messages": msgs,
    });
    if !tools.is_empty() {
        body["tools"] = Value::Array(tools);
    }
    body
}

pub(crate) fn build_ollama_body(
    model: &str,
    system_prompt: &str,
    messages: &[TurnMessage],
    tool_defs: &[Value],
) -> Value {
    let mut msgs = vec![json!({"role": "system", "content": system_prompt})];
    for m in messages {
        match m {
            TurnMessage::User { text, images } => {
                let mut msg = json!({"role": "user", "content": text});
                if !images.is_empty() {
                    msg["images"] = Value::Array(
                        images
                            .iter()
                            .map(|i| Value::String(i.base64_data.clone()))
                            .collect(),
                    );
                }
                msgs.push(msg);
            }
            TurnMessage::Assistant { text, tool_calls } => {
                let mut msg = json!({"role": "assistant", "content": text});
                if !tool_calls.is_empty() {
                    msg["tool_calls"] = Value::Array(
                        tool_calls
                            .iter()
                            .map(|tc| {
                                json!({
                                    "function": {
                                        "name": tc.name,
                                        "arguments": Value::Object(tc.args.clone()),
                                    }
                                })
                            })
                            .collect(),
                    );
                }
                msgs.push(msg);
            }
            TurnMessage::ToolResults(results) => {
                for r in results {
                    let mut msg = json!({
                        "role": "tool",
                        "content": r.output_json,
                    });
                    if let Some(img) = &r.image {
                        msg["images"] = json!([img.base64_data]);
                    }
                    msgs.push(msg);
                }
            }
        }
    }
    let tools: Vec<Value> = tool_defs
        .iter()
        .map(|t| {
            json!({
                "type": "function",
                "function": {
                    "name": t["name"],
                    "description": t["description"],
                    "parameters": t["inputSchema"],
                }
            })
        })
        .collect();
    let mut body = json!({
        "model": model,
        "stream": false,
        "messages": msgs,
    });
    if !tools.is_empty() {
        body["tools"] = Value::Array(tools);
    }
    body
}

pub(crate) fn build_gemini_body(
    system_prompt: &str,
    messages: &[TurnMessage],
    tool_defs: &[Value],
) -> Value {
    let mut contents = Vec::new();
    for m in messages {
        match m {
            TurnMessage::User { text, images } => {
                let mut parts = vec![json!({"text": text})];
                for img in images {
                    parts.push(json!({
                        "inline_data": {
                            "mime_type": img.mime_type,
                            "data": img.base64_data,
                        }
                    }));
                }
                contents.push(json!({"role": "user", "parts": parts}));
            }
            TurnMessage::Assistant { text, tool_calls } => {
                let mut parts = Vec::new();
                if !text.is_empty() {
                    parts.push(json!({"text": text}));
                }
                for tc in tool_calls {
                    let mut p = json!({
                        "functionCall": {
                            "name": tc.name,
                            "args": Value::Object(tc.args.clone()),
                        }
                    });
                    if let Some(sig) = &tc.thought_signature {
                        p["thoughtSignature"] = Value::String(sig.clone());
                    }
                    parts.push(p);
                }
                contents.push(json!({"role": "model", "parts": parts}));
            }
            TurnMessage::ToolResults(results) => {
                let mut parts = Vec::new();
                for r in results {
                    let parsed_resp: Value = serde_json::from_str(&r.output_json)
                        .unwrap_or_else(|_| json!({"result": r.output_json}));
                    let response_obj = if parsed_resp.is_object() {
                        parsed_resp
                    } else {
                        json!({"result": parsed_resp})
                    };
                    parts.push(json!({
                        "functionResponse": {
                            "name": r.name,
                            "response": response_obj,
                        }
                    }));
                    if let Some(img) = &r.image {
                        parts.push(json!({
                            "inline_data": {
                                "mime_type": img.mime_type,
                                "data": img.base64_data,
                            }
                        }));
                    }
                }
                contents.push(json!({"role": "user", "parts": parts}));
            }
        }
    }
    let decls: Vec<Value> = tool_defs
        .iter()
        .map(|t| {
            json!({
                "name": t["name"],
                "description": t["description"],
                "parametersJsonSchema": t["inputSchema"],
            })
        })
        .collect();
    let mut body = json!({
        "system_instruction": {"parts": [{"text": system_prompt}]},
        "contents": contents,
    });
    if !decls.is_empty() {
        body["tools"] = json!([{"functionDeclarations": decls}]);
    }
    body
}

pub(crate) fn build_anthropic_body(
    model: &str,
    system_prompt: &str,
    messages: &[TurnMessage],
    tool_defs: &[Value],
) -> Value {
    let mut msgs = Vec::new();
    for m in messages {
        match m {
            TurnMessage::User { text, images } => {
                let mut content = vec![json!({"type": "text", "text": text})];
                for img in images {
                    content.push(json!({
                        "type": "image",
                        "source": {
                            "type": "base64",
                            "media_type": img.mime_type,
                            "data": img.base64_data,
                        }
                    }));
                }
                msgs.push(json!({"role": "user", "content": content}));
            }
            TurnMessage::Assistant { text, tool_calls } => {
                let mut content = Vec::new();
                if !text.is_empty() {
                    content.push(json!({"type": "text", "text": text}));
                }
                for tc in tool_calls {
                    content.push(json!({
                        "type": "tool_use",
                        "id": tc.id,
                        "name": tc.name,
                        "input": Value::Object(tc.args.clone()),
                    }));
                }
                msgs.push(json!({"role": "assistant", "content": content}));
            }
            TurnMessage::ToolResults(results) => {
                let content: Vec<Value> = results
                    .iter()
                    .map(|r| {
                        let mut block_content = vec![json!({"type": "text", "text": r.output_json})];
                        if let Some(img) = &r.image {
                            block_content.push(json!({
                                "type": "image",
                                "source": {
                                    "type": "base64",
                                    "media_type": img.mime_type,
                                    "data": img.base64_data,
                                }
                            }));
                        }
                        json!({
                            "type": "tool_result",
                            "tool_use_id": r.call_id,
                            "is_error": r.is_error,
                            "content": block_content,
                        })
                    })
                    .collect();
                msgs.push(json!({"role": "user", "content": content}));
            }
        }
    }
    let tools: Vec<Value> = tool_defs
        .iter()
        .map(|t| {
            json!({
                "name": t["name"],
                "description": t["description"],
                "input_schema": t["inputSchema"],
            })
        })
        .collect();
    let mut body = json!({
        "model": model,
        "max_tokens": 4096,
        "system": system_prompt,
        "messages": msgs,
    });
    if !tools.is_empty() {
        body["tools"] = Value::Array(tools);
    }
    body
}

pub(crate) fn parse_response(provider: AiProvider, raw: &str) -> Result<LlmTurnOutput, String> {
    let val: Value = serde_json::from_str(raw)
        .map_err(|e| format!("invalid JSON from {}: {e}", provider.label()))?;

    if let Some(err) = val.get("error")
        && !err.is_null()
    {
        let msg = err
            .get("message")
            .and_then(Value::as_str)
            .or_else(|| err.as_str())
            .map(str::to_string)
            .unwrap_or_else(|| err.to_string());
        return Err(format!("{} error: {msg}", provider.label()));
    }

    match provider {
        AiProvider::Ollama => parse_ollama_response(&val),
        AiProvider::Gemini => parse_gemini_response(&val),
        AiProvider::OpenAiCompatible => parse_openai_response(&val),
        AiProvider::Anthropic => parse_anthropic_response(&val),
    }
}

fn value_to_arg_map(v: &Value) -> Map<String, Value> {
    match v {
        Value::Object(m) => m.clone(),
        Value::String(s) => serde_json::from_str::<Map<String, Value>>(s).unwrap_or_default(),
        _ => Map::new(),
    }
}

fn parse_ollama_response(val: &Value) -> Result<LlmTurnOutput, String> {
    let msg = &val["message"];
    if msg.is_null() {
        return Err("Ollama response missing `message`".into());
    }
    let assistant_text = msg["content"].as_str().unwrap_or_default().to_string();
    let mut tool_calls = Vec::new();
    if let Some(arr) = msg["tool_calls"].as_array() {
        for (idx, tc) in arr.iter().enumerate() {
            let f = &tc["function"];
            if let Some(name) = f["name"].as_str() {
                tool_calls.push(ToolCallRequest {
                    id: format!("ollama_{idx}"),
                    name: name.to_string(),
                    args: value_to_arg_map(&f["arguments"]),
                    thought_signature: None,
                });
            }
        }
    }
    Ok(LlmTurnOutput {
        assistant_text,
        tool_calls,
    })
}

fn parse_gemini_response(val: &Value) -> Result<LlmTurnOutput, String> {
    let parts = val["candidates"][0]["content"]["parts"]
        .as_array()
        .ok_or_else(|| "Gemini response missing candidates[0].content.parts".to_string())?;
    let mut texts = Vec::new();
    let mut tool_calls = Vec::new();
    for (idx, p) in parts.iter().enumerate() {
        if let Some(t) = p["text"].as_str()
            && !p["thought"].as_bool().unwrap_or(false)
        {
            texts.push(t);
        }
        if let Some(fc) = p.get("functionCall")
            && let Some(name) = fc["name"].as_str()
        {
            tool_calls.push(ToolCallRequest {
                id: format!("gemini_{idx}"),
                name: name.to_string(),
                args: value_to_arg_map(&fc["args"]),
                thought_signature: p["thoughtSignature"].as_str().map(str::to_string),
            });
        }
    }
    Ok(LlmTurnOutput {
        assistant_text: texts.join("\n"),
        tool_calls,
    })
}

fn parse_openai_response(val: &Value) -> Result<LlmTurnOutput, String> {
    let msg = &val["choices"][0]["message"];
    if msg.is_null() {
        return Err("OpenAI response missing choices[0].message".into());
    }
    let assistant_text = msg["content"].as_str().unwrap_or_default().to_string();
    let mut tool_calls = Vec::new();
    if let Some(arr) = msg["tool_calls"].as_array() {
        for (idx, tc) in arr.iter().enumerate() {
            let f = &tc["function"];
            if let Some(name) = f["name"].as_str() {
                tool_calls.push(ToolCallRequest {
                    id: tc["id"]
                        .as_str()
                        .map(str::to_string)
                        .unwrap_or_else(|| format!("oa_{idx}")),
                    name: name.to_string(),
                    args: value_to_arg_map(&f["arguments"]),
                    thought_signature: None,
                });
            }
        }
    }
    Ok(LlmTurnOutput {
        assistant_text,
        tool_calls,
    })
}

fn parse_anthropic_response(val: &Value) -> Result<LlmTurnOutput, String> {
    let blocks = val["content"]
        .as_array()
        .ok_or_else(|| "Anthropic response missing `content` array".to_string())?;
    let mut texts = Vec::new();
    let mut tool_calls = Vec::new();
    for (idx, b) in blocks.iter().enumerate() {
        match b["type"].as_str() {
            Some("text") => {
                if let Some(t) = b["text"].as_str() {
                    texts.push(t);
                }
            }
            Some("tool_use") => {
                if let Some(name) = b["name"].as_str() {
                    tool_calls.push(ToolCallRequest {
                        id: b["id"]
                            .as_str()
                            .map(str::to_string)
                            .unwrap_or_else(|| format!("ant_{idx}")),
                        name: name.to_string(),
                        args: value_to_arg_map(&b["input"]),
                        thought_signature: None,
                    });
                }
            }
            _ => {}
        }
    }
    Ok(LlmTurnOutput {
        assistant_text: texts.join("\n"),
        tool_calls,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tool_calls_for_all_four_providers() {
        let ollama = r#"{"message":{"role":"assistant","content":"","tool_calls":[{"function":{"name":"split_event","arguments":{"event":1,"at":2.5}}}]}}"#;
        let o = parse_response(AiProvider::Ollama, ollama).unwrap();
        assert_eq!(o.tool_calls[0].name, "split_event");
        assert_eq!(o.tool_calls[0].args["at"], 2.5);

        let gemini = r#"{"candidates":[{"content":{"parts":[{"functionCall":{"name":"analyze_clip_audio","args":{"event":4}},"thoughtSignature":"sig123"}]}}]}"#;
        let g = parse_response(AiProvider::Gemini, gemini).unwrap();
        assert_eq!(g.tool_calls[0].name, "analyze_clip_audio");
        assert_eq!(g.tool_calls[0].thought_signature.as_deref(), Some("sig123"));

        let openai = r#"{"choices":[{"message":{"content":"Checking","tool_calls":[{"id":"call_1","function":{"name":"list_events","arguments":"{\"track\":0}"}}]}}]}"#;
        let oa = parse_response(AiProvider::OpenAiCompatible, openai).unwrap();
        assert_eq!(oa.assistant_text, "Checking");
        assert_eq!(oa.tool_calls[0].args["track"], 0);

        let claude = r#"{"content":[{"type":"text","text":"Splitting now"},{"type":"tool_use","id":"toolu_1","name":"delete_events","input":{"events":[2],"ripple":true}}]}"#;
        let cl = parse_response(AiProvider::Anthropic, claude).unwrap();
        assert_eq!(cl.assistant_text, "Splitting now");
        assert_eq!(cl.tool_calls[0].args["ripple"], true);
    }

    #[test]
    fn surfaces_provider_error_objects_and_bad_json_safely() {
        let err_json = r#"{"error":{"message":"Quota exceeded"}}"#;
        let e = parse_response(AiProvider::Gemini, err_json).unwrap_err();
        assert!(e.contains("Quota exceeded"));
        assert!(parse_response(AiProvider::Ollama, "{not-json").is_err());
    }
}
