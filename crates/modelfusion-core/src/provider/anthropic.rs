use reqwest::Client;
use serde::Serialize;
use serde_json::{json, Value};

use crate::{
    provider::{endpoint, merge_extra_body},
    ChatMessage, CompletionRequest, CompletionResponse, ContentPart, MessageContent, MessageRole,
    ModelFusionError, ProviderConfig, Result, ToolCall, ToolSpec,
};

#[derive(Serialize)]
struct AnthropicRequest<'a> {
    model: &'a str,
    messages: Vec<AnthropicMessage>,
    max_tokens: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    system: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tools: Option<Vec<Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_choice: Option<Value>,
}

#[derive(Serialize)]
struct AnthropicMessage {
    role: &'static str,
    content: Vec<Value>,
}

pub async fn complete(
    http: &Client,
    config: &ProviderConfig,
    api_key: Option<&str>,
    request: CompletionRequest,
) -> Result<CompletionResponse> {
    let model = request.model.as_deref().unwrap_or(&config.model);
    let (system, messages) = split_anthropic_messages(&request);
    let tools = request
        .tools
        .as_ref()
        .map(|specs| specs.iter().map(anthropic_tool_spec).collect::<Vec<_>>());
    let tool_choice = request.tool_choice.as_ref().map(translate_tool_choice);

    let mut payload = serde_json::to_value(AnthropicRequest {
        model,
        messages,
        max_tokens: request.max_tokens.or(config.max_tokens).unwrap_or(1024),
        temperature: request.temperature.or(config.temperature),
        system,
        tools,
        tool_choice,
    })?;
    payload = merge_extra_body(payload, config.extra_body.as_ref());
    payload = merge_extra_body(payload, request.extra_body.as_ref());

    let mut builder = http
        .post(endpoint(config, "/v1/messages"))
        .header("anthropic-version", "2023-06-01")
        .json(&payload);
    if let Some(api_key) = api_key {
        builder = builder.header("x-api-key", api_key);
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
    let content_blocks = raw
        .get("content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
    let content = content_blocks
        .iter()
        .filter(|block| block.get("type").and_then(Value::as_str) == Some("text"))
        .filter_map(|block| block.get("text").and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string();
    let thinking = extract_thinking(&content_blocks);
    let tool_calls = parse_tool_use(&content_blocks);

    if content.is_empty() && tool_calls.is_empty() {
        return Err(ModelFusionError::EmptyResponse(config.id.clone()));
    }

    Ok(CompletionResponse {
        provider_id: config.id.clone(),
        model: model.to_string(),
        content,
        thinking,
        tool_calls,
        raw,
    })
}

fn split_anthropic_messages(
    request: &CompletionRequest,
) -> (Option<String>, Vec<AnthropicMessage>) {
    let mut system = Vec::new();
    let mut messages = Vec::new();
    let items = &request.messages;
    let mut index = 0;

    while index < items.len() {
        let message = &items[index];
        match message.role {
            // Anthropic's system prompt is plain text; images there are ignored.
            MessageRole::System => {
                system.push(message.text());
                index += 1;
            }
            MessageRole::User => {
                messages.push(AnthropicMessage {
                    role: "user",
                    content: anthropic_blocks(&message.content),
                });
                index += 1;
            }
            MessageRole::Assistant => {
                let mut content = anthropic_blocks(&message.content);
                if let Some(calls) = message.tool_calls.as_ref() {
                    content.extend(calls.iter().map(anthropic_tool_use_block));
                }
                messages.push(AnthropicMessage {
                    role: "assistant",
                    content,
                });
                index += 1;
            }
            // Anthropic carries tool results inside a user message, tool_result
            // blocks first. Merge consecutive tool messages into one user message.
            MessageRole::Tool => {
                let mut content = Vec::new();
                while index < items.len() && items[index].role == MessageRole::Tool {
                    content.push(anthropic_tool_result_block(&items[index]));
                    index += 1;
                }
                messages.push(AnthropicMessage {
                    role: "user",
                    content,
                });
            }
        }
    }

    (join_optional(system), messages)
}

fn anthropic_blocks(content: &MessageContent) -> Vec<Value> {
    match content {
        MessageContent::Text(text) => text_block(text).into_iter().collect(),
        MessageContent::Parts(parts) => parts
            .iter()
            .filter_map(|part| match part {
                ContentPart::Text { text } => text_block(text),
                ContentPart::ImageUrl { image_url } => Some(anthropic_image_block(&image_url.url)),
            })
            .collect(),
    }
}

/// A text block, or `None` for empty text (Anthropic rejects empty text blocks;
/// e.g. an assistant message that is only tool calls has empty text).
fn text_block(text: &str) -> Option<Value> {
    if text.trim().is_empty() {
        None
    } else {
        Some(json!({ "type": "text", "text": text }))
    }
}

fn anthropic_tool_use_block(call: &ToolCall) -> Value {
    // OpenAI-style arguments are a JSON string; Anthropic wants an input object.
    let input: Value = serde_json::from_str(&call.arguments).unwrap_or_else(|_| json!({}));
    json!({ "type": "tool_use", "id": call.id, "name": call.name, "input": input })
}

fn anthropic_tool_result_block(message: &ChatMessage) -> Value {
    json!({
        "type": "tool_result",
        "tool_use_id": message.tool_call_id.clone().unwrap_or_default(),
        "content": message.text(),
    })
}

fn anthropic_tool_spec(spec: &ToolSpec) -> Value {
    json!({
        "name": spec.name,
        "description": spec.description,
        "input_schema": spec.parameters,
    })
}

/// Translate an OpenAI-style `tool_choice` into Anthropic's form.
fn translate_tool_choice(choice: &Value) -> Value {
    match choice {
        Value::String(text) => match text.as_str() {
            "none" => json!({ "type": "none" }),
            "required" | "any" => json!({ "type": "any" }),
            _ => json!({ "type": "auto" }),
        },
        Value::Object(object) => {
            // OpenAI {type:"function", function:{name}} -> Anthropic {type:"tool", name}.
            let name = object
                .get("function")
                .and_then(|function| function.get("name"))
                .or_else(|| object.get("name"))
                .and_then(Value::as_str);
            match name {
                Some(name) => json!({ "type": "tool", "name": name }),
                None => json!({ "type": "auto" }),
            }
        }
        _ => json!({ "type": "auto" }),
    }
}

fn parse_tool_use(blocks: &[&Value]) -> Vec<ToolCall> {
    blocks
        .iter()
        .filter(|block| block.get("type").and_then(Value::as_str) == Some("tool_use"))
        .filter_map(|block| {
            let id = block.get("id").and_then(Value::as_str)?.to_string();
            let name = block.get("name").and_then(Value::as_str)?.to_string();
            let input = block.get("input").cloned().unwrap_or_else(|| json!({}));
            let arguments = serde_json::to_string(&input).unwrap_or_else(|_| "{}".to_string());
            Some(ToolCall { id, name, arguments })
        })
        .collect()
}

/// Map an image URL to an Anthropic image block. `data:` URLs become a base64
/// source; everything else is passed through as a url source.
fn anthropic_image_block(url: &str) -> Value {
    if let Some(rest) = url.strip_prefix("data:") {
        if let Some((meta, data)) = rest.split_once(',') {
            let media_type = meta.split(';').next().unwrap_or("image/png");
            return json!({
                "type": "image",
                "source": { "type": "base64", "media_type": media_type, "data": data }
            });
        }
    }

    json!({
        "type": "image",
        "source": { "type": "url", "url": url }
    })
}

fn extract_thinking(blocks: &[&Value]) -> Option<String> {
    let thinking = blocks
        .iter()
        .filter(|block| block.get("type").and_then(Value::as_str) == Some("thinking"))
        .filter_map(|block| {
            block
                .get("thinking")
                .or_else(|| block.get("text"))
                .and_then(Value::as_str)
        })
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string();

    if thinking.is_empty() {
        None
    } else {
        Some(thinking)
    }
}

fn join_optional(parts: Vec<String>) -> Option<String> {
    let joined = parts.join("\n\n").trim().to_string();
    if joined.is_empty() {
        None
    } else {
        Some(joined)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{
        anthropic_image_block, anthropic_tool_spec, extract_thinking, parse_tool_use,
        split_anthropic_messages, translate_tool_choice,
    };
    use crate::{ChatMessage, CompletionRequest, ToolCall, ToolSpec};

    fn request(messages: Vec<ChatMessage>) -> CompletionRequest {
        CompletionRequest {
            messages,
            model: None,
            temperature: None,
            max_tokens: None,
            extra_body: None,
            tools: None,
            tool_choice: None,
        }
    }

    #[test]
    fn data_url_becomes_base64_image_source() {
        let block = anthropic_image_block("data:image/png;base64,AAAB");
        assert_eq!(block["type"], "image");
        assert_eq!(block["source"]["type"], "base64");
        assert_eq!(block["source"]["media_type"], "image/png");
        assert_eq!(block["source"]["data"], "AAAB");
    }

    #[test]
    fn http_url_becomes_url_image_source() {
        let block = anthropic_image_block("https://example.com/y.png");
        assert_eq!(block["source"]["type"], "url");
        assert_eq!(block["source"]["url"], "https://example.com/y.png");
    }

    #[test]
    fn tool_spec_uses_input_schema() {
        let spec = ToolSpec {
            name: "ask_vision".to_string(),
            description: "ask".to_string(),
            parameters: json!({ "type": "object" }),
        };
        let value = anthropic_tool_spec(&spec);
        assert_eq!(value["name"], "ask_vision");
        assert_eq!(value["input_schema"]["type"], "object");
        assert!(value.get("parameters").is_none());
    }

    #[test]
    fn assistant_tool_calls_become_tool_use_blocks() {
        let messages = vec![ChatMessage::assistant_with_tool_calls(
            "",
            vec![ToolCall {
                id: "tu_1".to_string(),
                name: "ask_vision".to_string(),
                arguments: "{\"question\":\"x?\"}".to_string(),
            }],
        )];
        let (_, anthropic) = split_anthropic_messages(&request(messages));
        assert_eq!(anthropic.len(), 1);
        assert_eq!(anthropic[0].role, "assistant");
        // Empty text dropped; only the tool_use block remains.
        assert_eq!(anthropic[0].content.len(), 1);
        assert_eq!(anthropic[0].content[0]["type"], "tool_use");
        assert_eq!(anthropic[0].content[0]["id"], "tu_1");
        assert_eq!(anthropic[0].content[0]["input"]["question"], "x?");
    }

    #[test]
    fn consecutive_tool_results_merge_into_one_user_message() {
        let messages = vec![
            ChatMessage::tool_result("tu_1", "result one"),
            ChatMessage::tool_result("tu_2", "result two"),
        ];
        let (_, anthropic) = split_anthropic_messages(&request(messages));
        assert_eq!(anthropic.len(), 1);
        assert_eq!(anthropic[0].role, "user");
        assert_eq!(anthropic[0].content.len(), 2);
        assert_eq!(anthropic[0].content[0]["type"], "tool_result");
        assert_eq!(anthropic[0].content[0]["tool_use_id"], "tu_1");
        assert_eq!(anthropic[0].content[1]["tool_use_id"], "tu_2");
    }

    #[test]
    fn parses_tool_use_blocks_from_response() {
        let raw = json!([
            { "type": "text", "text": "let me check" },
            { "type": "tool_use", "id": "tu_9", "name": "ask_vision", "input": { "question": "y?" } }
        ]);
        let blocks = raw.as_array().unwrap().iter().collect::<Vec<_>>();
        let calls = parse_tool_use(&blocks);
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].id, "tu_9");
        assert_eq!(calls[0].name, "ask_vision");
        assert_eq!(calls[0].arguments, "{\"question\":\"y?\"}");
    }

    #[test]
    fn translates_tool_choice_forms() {
        assert_eq!(translate_tool_choice(&json!("none")), json!({ "type": "none" }));
        assert_eq!(translate_tool_choice(&json!("auto")), json!({ "type": "auto" }));
        assert_eq!(translate_tool_choice(&json!("required")), json!({ "type": "any" }));
        assert_eq!(
            translate_tool_choice(&json!({ "type": "function", "function": { "name": "ask_vision" } })),
            json!({ "type": "tool", "name": "ask_vision" })
        );
    }

    #[test]
    fn extracts_thinking_blocks_from_anthropic_response() {
        let raw = json!([
            {
                "type": "thinking",
                "thinking": "short reasoning trace"
            },
            {
                "type": "text",
                "text": "final answer"
            }
        ]);
        let blocks = raw.as_array().unwrap().iter().collect::<Vec<_>>();

        assert_eq!(
            extract_thinking(&blocks).as_deref(),
            Some("short reasoning trace")
        );
    }
}
