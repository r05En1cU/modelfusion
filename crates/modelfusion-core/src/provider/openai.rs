use reqwest::Client;
use serde_json::{json, Value};

use crate::{
    provider::{endpoint, merge_extra_body},
    ChatMessage, CompletionRequest, CompletionResponse, MessageRole, ModelFusionError,
    ProviderConfig, Result, ToolCall, ToolSpec,
};

pub async fn complete(
    http: &Client,
    config: &ProviderConfig,
    api_key: Option<&str>,
    request: CompletionRequest,
) -> Result<CompletionResponse> {
    let model = request.model.as_deref().unwrap_or(&config.model);

    let mut payload = json!({
        "model": model,
        "messages": request.messages.iter().map(openai_message).collect::<Vec<_>>(),
        "stream": false,
    });
    if let Some(temperature) = request.temperature.or(config.temperature) {
        payload["temperature"] = json!(temperature);
    }
    if let Some(max_tokens) = request.max_tokens.or(config.max_tokens) {
        payload["max_tokens"] = json!(max_tokens);
    }
    if let Some(tools) = request.tools.as_ref() {
        payload["tools"] = json!(tools.iter().map(openai_tool_spec).collect::<Vec<_>>());
    }
    if let Some(tool_choice) = request.tool_choice.as_ref() {
        payload["tool_choice"] = tool_choice.clone();
    }
    payload = merge_extra_body(payload, config.extra_body.as_ref());
    payload = merge_extra_body(payload, request.extra_body.as_ref());

    let mut builder = http
        .post(endpoint(config, "/chat/completions"))
        .json(&payload);
    if let Some(api_key) = api_key {
        builder = builder.bearer_auth(api_key);
    }

    let response = builder.send().await?;
    let status = response.status();
    if !status.is_success() {
        return Err(ModelFusionError::Api {
            provider_id: config.id.clone(),
            status,
            body: response.text().await.unwrap_or_default(),
        });
    }

    let raw: Value = response.json().await?;
    let message = raw.pointer("/choices/0/message");
    let tool_calls = message.map(parse_tool_calls).unwrap_or_default();
    let raw_content = message
        .and_then(|message| message.get("content"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();

    // Some OpenAI-compatible models (e.g. MiniMax-M3) inline their reasoning as
    // a <think>...</think> block in the content; others return a separate
    // `reasoning_content` field. Pull the thinking out so `content` is clean.
    let (content, inline_thinking) = split_think_tags(&raw_content);
    if content.is_empty() && tool_calls.is_empty() {
        return Err(ModelFusionError::EmptyResponse(config.id.clone()));
    }
    let thinking = message.and_then(reasoning_content).or(inline_thinking);

    Ok(CompletionResponse {
        provider_id: config.id.clone(),
        model: model.to_string(),
        content,
        thinking,
        tool_calls,
        raw,
    })
}

/// Map an internal `ChatMessage` to an OpenAI chat message object.
fn openai_message(message: &ChatMessage) -> Value {
    let mut value = serde_json::Map::new();
    value.insert("role".to_string(), json!(message.role.as_str()));

    match message.role {
        MessageRole::Tool => {
            value.insert("content".to_string(), json!(message.text()));
            if let Some(tool_call_id) = message.tool_call_id.as_ref() {
                value.insert("tool_call_id".to_string(), json!(tool_call_id));
            }
        }
        _ => {
            // Text content serializes to a string; multimodal content to an array.
            value.insert(
                "content".to_string(),
                serde_json::to_value(&message.content).unwrap_or(Value::Null),
            );
            if let Some(tool_calls) = message.tool_calls.as_ref() {
                value.insert(
                    "tool_calls".to_string(),
                    json!(tool_calls.iter().map(openai_tool_call).collect::<Vec<_>>()),
                );
            }
        }
    }

    Value::Object(value)
}

fn openai_tool_call(call: &ToolCall) -> Value {
    json!({
        "id": call.id,
        "type": "function",
        "function": { "name": call.name, "arguments": call.arguments },
    })
}

fn openai_tool_spec(spec: &ToolSpec) -> Value {
    json!({
        "type": "function",
        "function": {
            "name": spec.name,
            "description": spec.description,
            "parameters": spec.parameters,
        },
    })
}

fn parse_tool_calls(message: &Value) -> Vec<ToolCall> {
    message
        .get("tool_calls")
        .and_then(Value::as_array)
        .map(|calls| {
            calls
                .iter()
                .filter_map(|call| {
                    let id = call.get("id").and_then(Value::as_str)?.to_string();
                    let function = call.get("function")?;
                    let name = function.get("name").and_then(Value::as_str)?.to_string();
                    let arguments = function
                        .get("arguments")
                        .and_then(Value::as_str)
                        .unwrap_or("{}")
                        .to_string();
                    Some(ToolCall { id, name, arguments })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn reasoning_content(message: &Value) -> Option<String> {
    message
        .get("reasoning_content")
        .or_else(|| message.get("reasoning"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|reasoning| !reasoning.is_empty())
        .map(str::to_string)
}

/// Split inline `<think>...</think>` blocks out of model content, returning the
/// cleaned content and the collected thinking (if any).
fn split_think_tags(content: &str) -> (String, Option<String>) {
    const OPEN: &str = "<think>";
    const CLOSE: &str = "</think>";

    if !content.contains(OPEN) {
        return (content.to_string(), None);
    }

    let mut thinking = String::new();
    let mut cleaned = String::new();
    let mut rest = content;

    while let Some(start) = rest.find(OPEN) {
        cleaned.push_str(&rest[..start]);
        let after_open = &rest[start + OPEN.len()..];
        match after_open.find(CLOSE) {
            Some(end) => {
                push_segment(&mut thinking, after_open[..end].trim());
                rest = &after_open[end + CLOSE.len()..];
            }
            None => {
                // Unclosed tag: treat the remainder as thinking.
                push_segment(&mut thinking, after_open.trim());
                rest = "";
                break;
            }
        }
    }
    cleaned.push_str(rest);

    let cleaned = cleaned.trim().to_string();
    let thinking = {
        let trimmed = thinking.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    };
    (cleaned, thinking)
}

fn push_segment(buffer: &mut String, segment: &str) {
    if segment.is_empty() {
        return;
    }
    if !buffer.is_empty() {
        buffer.push('\n');
    }
    buffer.push_str(segment);
}

#[cfg(test)]
mod tests {
    use super::{openai_message, parse_tool_calls, split_think_tags};
    use crate::{ChatMessage, ToolCall};
    use serde_json::json;

    #[test]
    fn strips_leading_think_block() {
        let (content, thinking) =
            split_think_tags("<think>reasoning here</think>\n\nThe answer.");
        assert_eq!(content, "The answer.");
        assert_eq!(thinking.as_deref(), Some("reasoning here"));
    }

    #[test]
    fn passes_through_content_without_think() {
        let (content, thinking) = split_think_tags("just an answer");
        assert_eq!(content, "just an answer");
        assert!(thinking.is_none());
    }

    #[test]
    fn unclosed_think_tag_becomes_thinking() {
        let (content, thinking) = split_think_tags("<think>cut off mid thought");
        assert_eq!(content, "");
        assert_eq!(thinking.as_deref(), Some("cut off mid thought"));
    }

    #[test]
    fn tool_result_message_maps_to_tool_role() {
        let message = ChatMessage::tool_result("call_1", "the result");
        let value = openai_message(&message);
        assert_eq!(value["role"], "tool");
        assert_eq!(value["tool_call_id"], "call_1");
        assert_eq!(value["content"], "the result");
    }

    #[test]
    fn assistant_tool_calls_map_to_openai_shape() {
        let message = ChatMessage::assistant_with_tool_calls(
            "",
            vec![ToolCall {
                id: "call_1".to_string(),
                name: "ask_vision".to_string(),
                arguments: "{\"question\":\"x?\"}".to_string(),
            }],
        );
        let value = openai_message(&message);
        let call = &value["tool_calls"][0];
        assert_eq!(call["id"], "call_1");
        assert_eq!(call["type"], "function");
        assert_eq!(call["function"]["name"], "ask_vision");
        assert_eq!(call["function"]["arguments"], "{\"question\":\"x?\"}");
    }

    #[test]
    fn parses_tool_calls_from_response_message() {
        let message = json!({
            "role": "assistant",
            "content": null,
            "tool_calls": [
                {
                    "id": "call_42",
                    "type": "function",
                    "function": { "name": "ask_vision", "arguments": "{\"question\":\"y?\"}" }
                }
            ]
        });
        let calls = parse_tool_calls(&message);
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].id, "call_42");
        assert_eq!(calls[0].name, "ask_vision");
        assert_eq!(calls[0].arguments, "{\"question\":\"y?\"}");
    }
}
