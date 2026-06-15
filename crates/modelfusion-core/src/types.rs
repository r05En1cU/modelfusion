use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct FusionConfig {
    #[serde(default)]
    pub secrets: SecretsConfig,
    #[serde(default)]
    pub providers: Vec<ProviderConfig>,
    #[serde(default)]
    pub agents: Vec<AgentConfig>,
    #[serde(default)]
    pub fusion: FusionOptions,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct SecretsConfig {
    pub keys_file: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ProviderConfig {
    pub id: String,
    pub kind: ProviderKind,
    pub model: String,
    pub base_url: Option<String>,
    pub api_key_ref: Option<String>,
    pub api_key_env: Option<String>,
    pub api_key_file: Option<String>,
    pub api_key: Option<String>,
    pub timeout_secs: Option<u64>,
    pub temperature: Option<f32>,
    pub max_tokens: Option<u32>,
    pub extra_body: Option<Value>,
    #[serde(default)]
    pub capabilities: Vec<ModelCapability>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ModelCapability {
    Thinking,
    MultimodalInput,
    Vision,
    ToolUse,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ApiKeyRegistry {
    #[serde(default)]
    pub keys: Vec<ApiKeyConfig>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ApiKeyConfig {
    pub id: String,
    pub provider: Option<String>,
    #[serde(alias = "env")]
    pub api_key_env: Option<String>,
    #[serde(alias = "file")]
    pub api_key_file: Option<String>,
    #[serde(alias = "value")]
    pub api_key: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum ProviderKind {
    #[serde(rename = "openai-compatible", alias = "open-ai-compatible")]
    OpenAiCompatible,
    #[serde(rename = "anthropic-compatible")]
    AnthropicCompatible,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct AgentConfig {
    pub id: String,
    pub provider: String,
    pub role: Option<String>,
    pub system_prompt: Option<String>,
    pub weight: Option<f32>,
    pub temperature: Option<f32>,
    pub max_tokens: Option<u32>,
    pub extra_body: Option<Value>,
}

impl AgentConfig {
    pub fn weight(&self) -> f32 {
        self.weight.unwrap_or(1.0)
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct FusionOptions {
    #[serde(default)]
    pub strategy: FusionStrategy,
    pub synthesizer_agent: Option<String>,
    /// Judge agent for the `deliberation` strategy. When omitted the judge
    /// falls back to `synthesizer_agent`.
    pub judge_agent: Option<String>,
    /// Multimodal agent used to transcribe images for text-only panel models
    /// (Stage 0). When omitted, the first multimodal-capable agent is used.
    pub transcriber_agent: Option<String>,
    /// Tools the synthesizer may call during deliberation.
    #[serde(default)]
    pub tools: FusionToolOptions,
}

impl Default for FusionOptions {
    fn default() -> Self {
        Self {
            strategy: FusionStrategy::HighestWeight,
            synthesizer_agent: None,
            judge_agent: None,
            transcriber_agent: None,
            tools: FusionToolOptions::default(),
        }
    }
}

/// Synthesizer tool-calling options (phase A). Empty `enabled` = no tools, so
/// the synthesizer behaves exactly as before.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct FusionToolOptions {
    /// Tool names the synthesizer may call, e.g. `["ask_vision"]`.
    #[serde(default)]
    pub enabled: Vec<String>,
    /// Max tool-call rounds in a single synthesis before forcing a final answer.
    #[serde(default = "default_max_tool_turns")]
    pub max_tool_turns: u32,
    /// Provider id that `ask_vision` routes to. When omitted, the first
    /// multimodal-capable provider is used.
    pub vision_provider: Option<String>,
}

fn default_max_tool_turns() -> u32 {
    2
}

impl Default for FusionToolOptions {
    fn default() -> Self {
        Self {
            enabled: Vec::new(),
            max_tool_turns: default_max_tool_turns(),
            vision_provider: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum FusionStrategy {
    #[default]
    HighestWeight,
    Synthesis,
    Deliberation,
}

/// Structured deliberation produced by the judge stage.
///
/// Field names mirror the OpenRouter Fusion tool result schema so the two are
/// interchangeable. Every field defaults to an empty list, so a judge that
/// omits a section degrades gracefully instead of failing to parse.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct DeliberationAnalysis {
    #[serde(default)]
    pub consensus: Vec<String>,
    #[serde(default)]
    pub contradictions: Vec<Contradiction>,
    #[serde(default)]
    pub partial_coverage: Vec<PartialCoverage>,
    #[serde(default)]
    pub unique_insights: Vec<UniqueInsight>,
    #[serde(default)]
    pub blind_spots: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Contradiction {
    pub topic: String,
    #[serde(default)]
    pub stances: Vec<Stance>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Stance {
    /// Source identifier; ModelFusion uses the `agent_id`.
    pub model: String,
    pub stance: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct PartialCoverage {
    #[serde(default)]
    pub models: Vec<String>,
    pub point: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct UniqueInsight {
    pub model: String,
    pub insight: String,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub enum FusionOutputFormat {
    #[default]
    #[serde(rename = "native")]
    Native,
    #[serde(
        rename = "chatcompletion",
        alias = "chat-completion",
        alias = "chat_completion",
        alias = "openai",
        alias = "open-ai"
    )]
    ChatCompletion,
    #[serde(rename = "message", alias = "anthropic")]
    Message,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CompletionRequest {
    pub messages: Vec<ChatMessage>,
    pub model: Option<String>,
    pub temperature: Option<f32>,
    pub max_tokens: Option<u32>,
    pub extra_body: Option<Value>,
    /// Tools exposed to the model for this call.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<Vec<ToolSpec>>,
    /// Optional tool_choice passthrough (e.g. "auto", "none", or a forced tool).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_choice: Option<Value>,
}

impl CompletionRequest {
    pub fn user(prompt: impl Into<String>) -> Self {
        Self {
            messages: vec![ChatMessage::user(prompt)],
            model: None,
            temperature: None,
            max_tokens: None,
            extra_body: None,
            tools: None,
            tool_choice: None,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ChatMessage {
    pub role: MessageRole,
    pub content: MessageContent,
    /// Tool calls requested by an assistant message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<Vec<ToolCall>>,
    /// For a `tool` role message: the id of the tool call it answers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
}

impl ChatMessage {
    fn text_message(role: MessageRole, content: impl Into<String>) -> Self {
        Self {
            role,
            content: MessageContent::Text(content.into()),
            tool_calls: None,
            tool_call_id: None,
        }
    }

    pub fn system(content: impl Into<String>) -> Self {
        Self::text_message(MessageRole::System, content)
    }

    pub fn user(content: impl Into<String>) -> Self {
        Self::text_message(MessageRole::User, content)
    }

    pub fn assistant(content: impl Into<String>) -> Self {
        Self::text_message(MessageRole::Assistant, content)
    }

    /// A user message carrying text plus one or more images.
    pub fn user_with_images(text: impl Into<String>, images: Vec<ImageUrl>) -> Self {
        let mut parts = vec![ContentPart::Text { text: text.into() }];
        parts.extend(
            images
                .into_iter()
                .map(|image_url| ContentPart::ImageUrl { image_url }),
        );
        Self {
            role: MessageRole::User,
            content: MessageContent::Parts(parts),
            tool_calls: None,
            tool_call_id: None,
        }
    }

    /// An assistant message that requested one or more tool calls.
    pub fn assistant_with_tool_calls(content: impl Into<String>, tool_calls: Vec<ToolCall>) -> Self {
        Self {
            role: MessageRole::Assistant,
            content: MessageContent::Text(content.into()),
            tool_calls: Some(tool_calls),
            tool_call_id: None,
        }
    }

    /// The result of executing one tool call, fed back to the model.
    pub fn tool_result(tool_call_id: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            role: MessageRole::Tool,
            content: MessageContent::Text(content.into()),
            tool_calls: None,
            tool_call_id: Some(tool_call_id.into()),
        }
    }

    pub fn has_images(&self) -> bool {
        self.content.has_images()
    }

    /// Concatenated text of the message (image parts are dropped).
    pub fn text(&self) -> String {
        self.content.text()
    }
}

/// A tool call requested by a model. `arguments` is the raw JSON string the
/// model produced (kept verbatim so it can be echoed back unchanged).
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: String,
}

/// A tool exposed to a model (function-calling schema).
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    /// JSON Schema for the tool's parameters.
    pub parameters: Value,
}

/// Message content: plain text (the common, backward-compatible case) or a
/// sequence of typed parts that can mix text and images.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(untagged)]
pub enum MessageContent {
    Text(String),
    Parts(Vec<ContentPart>),
}

impl MessageContent {
    pub fn text(&self) -> String {
        match self {
            MessageContent::Text(text) => text.clone(),
            MessageContent::Parts(parts) => parts
                .iter()
                .filter_map(|part| match part {
                    ContentPart::Text { text } => Some(text.as_str()),
                    ContentPart::ImageUrl { .. } => None,
                })
                .collect::<Vec<_>>()
                .join("\n"),
        }
    }

    pub fn images(&self) -> Vec<&ImageUrl> {
        match self {
            MessageContent::Text(_) => Vec::new(),
            MessageContent::Parts(parts) => parts
                .iter()
                .filter_map(|part| match part {
                    ContentPart::ImageUrl { image_url } => Some(image_url),
                    ContentPart::Text { .. } => None,
                })
                .collect(),
        }
    }

    pub fn has_images(&self) -> bool {
        !self.images().is_empty()
    }
}

impl From<String> for MessageContent {
    fn from(value: String) -> Self {
        MessageContent::Text(value)
    }
}

impl From<&str> for MessageContent {
    fn from(value: &str) -> Self {
        MessageContent::Text(value.to_string())
    }
}

/// One part of a multimodal message. Serializes to the OpenAI content-part
/// shape (`{ "type": "text", ... }` / `{ "type": "image_url", ... }`).
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentPart {
    Text { text: String },
    ImageUrl { image_url: ImageUrl },
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ImageUrl {
    /// `http(s)://...` or a `data:<mime>;base64,<data>` URL.
    pub url: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum MessageRole {
    System,
    User,
    Assistant,
    Tool,
}

impl MessageRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::User => "user",
            Self::Assistant => "assistant",
            Self::Tool => "tool",
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CompletionResponse {
    pub provider_id: String,
    pub model: String,
    pub content: String,
    pub thinking: Option<String>,
    #[serde(default)]
    pub tool_calls: Vec<ToolCall>,
    pub raw: Value,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CandidateAnswer {
    pub agent_id: String,
    pub role: Option<String>,
    pub provider_id: String,
    pub model: String,
    pub content: String,
    pub thinking: Option<String>,
    pub weight: f32,
    pub latency_ms: u64,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct AgentError {
    pub agent_id: String,
    pub message: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct FusionDecision {
    pub task: String,
    pub strategy: FusionStrategy,
    pub final_answer: String,
    pub confidence: f32,
    pub candidates: Vec<CandidateAnswer>,
    pub synthesis: Option<CandidateAnswer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub analysis: Option<DeliberationAnalysis>,
    pub errors: Vec<AgentError>,
    /// Trace of internal tools the synthesizer invoked (empty unless tools are
    /// enabled and actually called). Native output only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_invocations: Vec<ToolInvocation>,
}

/// One internal tool call made by the synthesizer, recorded for observability.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ToolInvocation {
    pub tool: String,
    pub arguments: String,
    pub ok: bool,
    /// Result text on success, or the error message on failure (truncated).
    pub output: String,
}

impl FusionDecision {
    pub fn to_output_value(&self, format: FusionOutputFormat) -> Value {
        match format {
            FusionOutputFormat::Native => json!(self),
            FusionOutputFormat::ChatCompletion => self.to_chat_completion_value(),
            FusionOutputFormat::Message => self.to_message_value(),
        }
    }

    fn to_chat_completion_value(&self) -> Value {
        json!({
            "id": response_id("chatcmpl", "-"),
            "object": "chat.completion",
            "created": unix_seconds(),
            "model": self.output_model(),
            "choices": [
                {
                    "index": 0,
                    "message": {
                        "role": "assistant",
                        "content": &self.final_answer,
                        "refusal": null,
                    },
                    "logprobs": null,
                    "finish_reason": "stop",
                }
            ],
            "usage": {
                "prompt_tokens": 0,
                "completion_tokens": 0,
                "total_tokens": 0,
                "prompt_tokens_details": null,
                "completion_tokens_details": null,
            }
        })
    }

    fn to_message_value(&self) -> Value {
        json!({
            "id": response_id("msg", "_"),
            "type": "message",
            "role": "assistant",
            "model": self.output_model(),
            "content": [
                {
                    "type": "text",
                    "text": &self.final_answer,
                }
            ],
            "stop_reason": "end_turn",
            "stop_sequence": null,
            "usage": {
                "input_tokens": 0,
                "output_tokens": 0,
            }
        })
    }

    fn output_model(&self) -> String {
        self.synthesis
            .as_ref()
            .or_else(|| self.candidates.first())
            .map(|candidate| candidate.model.clone())
            .unwrap_or_else(|| "modelfusion".to_string())
    }
}

fn response_id(prefix: &str, delimiter: &str) -> String {
    format!("{prefix}{delimiter}{}", unix_millis())
}

fn unix_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or_default()
}

fn unix_millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_basic_fusion_config() {
        let config: FusionConfig = toml::from_str(
            r#"
            [[providers]]
            id = "local"
            kind = "openai-compatible"
            base_url = "http://localhost:11434/v1"
            model = "llama3.1:8b"
            extra_body = { reasoning_effort = "high", thinking = { type = "enabled" } }
            capabilities = ["thinking"]

            [[agents]]
            id = "worker"
            provider = "local"
            weight = 0.8

            [fusion]
            strategy = "highest-weight"
            "#,
        )
        .unwrap();

        assert_eq!(config.providers[0].kind, ProviderKind::OpenAiCompatible);
        assert_eq!(
            config.providers[0]
                .extra_body
                .as_ref()
                .unwrap()
                .pointer("/thinking/type")
                .and_then(Value::as_str),
            Some("enabled")
        );
        assert!((config.agents[0].weight() - 0.8).abs() < f32::EPSILON);
        assert_eq!(config.fusion.strategy, FusionStrategy::HighestWeight);
    }

    #[test]
    fn renders_openai_and_anthropic_fusion_outputs() {
        let decision = FusionDecision {
            task: "test task".to_string(),
            strategy: FusionStrategy::HighestWeight,
            final_answer: "final answer".to_string(),
            confidence: 1.0,
            candidates: vec![CandidateAnswer {
                agent_id: "agent-a".to_string(),
                role: Some("worker".to_string()),
                provider_id: "local".to_string(),
                model: "llama3.1:8b".to_string(),
                content: "candidate answer".to_string(),
                thinking: Some("candidate thinking".to_string()),
                weight: 1.0,
                latency_ms: 10,
            }],
            synthesis: None,
            analysis: None,
            errors: Vec::new(),
            tool_invocations: Vec::new(),
        };

        let openai = decision.to_output_value(FusionOutputFormat::ChatCompletion);
        assert_eq!(openai["object"], "chat.completion");
        assert_eq!(openai["choices"][0]["message"]["role"], "assistant");
        assert_eq!(openai["choices"][0]["message"]["content"], "final answer");
        assert!(openai.get("modelfusion").is_none());

        let anthropic = decision.to_output_value(FusionOutputFormat::Message);
        assert_eq!(anthropic["type"], "message");
        assert_eq!(anthropic["role"], "assistant");
        assert_eq!(anthropic["content"][0]["type"], "text");
        assert_eq!(anthropic["content"][0]["text"], "final answer");
        assert!(anthropic.get("modelfusion").is_none());
    }

    #[test]
    fn parses_fusion_output_format_aliases() {
        assert_eq!(
            serde_json::from_str::<FusionOutputFormat>("\"chatcompletion\"").unwrap(),
            FusionOutputFormat::ChatCompletion
        );
        assert_eq!(
            serde_json::from_str::<FusionOutputFormat>("\"openai\"").unwrap(),
            FusionOutputFormat::ChatCompletion
        );
        assert_eq!(
            serde_json::from_str::<FusionOutputFormat>("\"message\"").unwrap(),
            FusionOutputFormat::Message
        );
        assert_eq!(
            serde_json::from_str::<FusionOutputFormat>("\"anthropic\"").unwrap(),
            FusionOutputFormat::Message
        );
    }

    #[test]
    fn parses_deliberation_config() {
        let config: FusionConfig = toml::from_str(
            r#"
            [[providers]]
            id = "local"
            kind = "openai-compatible"
            base_url = "http://localhost:11434/v1"
            model = "qwen2.5:7b"

            [[agents]]
            id = "panel-a"
            provider = "local"

            [[agents]]
            id = "judge"
            provider = "local"

            [[agents]]
            id = "synth"
            provider = "local"

            [fusion]
            strategy = "deliberation"
            judge_agent = "judge"
            synthesizer_agent = "synth"
            "#,
        )
        .unwrap();

        assert_eq!(config.fusion.strategy, FusionStrategy::Deliberation);
        assert_eq!(config.fusion.judge_agent.as_deref(), Some("judge"));
        assert_eq!(config.fusion.synthesizer_agent.as_deref(), Some("synth"));
    }

    #[test]
    fn fusion_tools_defaults() {
        let options = FusionToolOptions::default();
        assert!(options.enabled.is_empty());
        assert_eq!(options.max_tool_turns, 2);
        assert!(options.vision_provider.is_none());
    }

    #[test]
    fn parses_fusion_tools_config() {
        let config: FusionConfig = toml::from_str(
            r#"
            [[providers]]
            id = "p"
            kind = "openai-compatible"
            model = "m"

            [[agents]]
            id = "synth"
            provider = "p"

            [fusion]
            strategy = "deliberation"
            synthesizer_agent = "synth"

            [fusion.tools]
            enabled = ["ask_vision"]
            max_tool_turns = 3
            vision_provider = "p"
            "#,
        )
        .unwrap();

        assert_eq!(config.fusion.tools.enabled, vec!["ask_vision"]);
        assert_eq!(config.fusion.tools.max_tool_turns, 3);
        assert_eq!(config.fusion.tools.vision_provider.as_deref(), Some("p"));
    }

    #[test]
    fn parses_full_deliberation_analysis() {
        let analysis: DeliberationAnalysis = serde_json::from_str(
            r#"{
                "consensus": ["use rust for the core"],
                "contradictions": [
                    { "topic": "sidecar", "stances": [
                        { "model": "panel-a", "stance": "keep python" },
                        { "model": "panel-b", "stance": "drop python" }
                    ]}
                ],
                "partial_coverage": [
                    { "models": ["panel-a"], "point": "audit logging" }
                ],
                "unique_insights": [
                    { "model": "panel-b", "insight": "use jsonl protocol" }
                ],
                "blind_spots": ["no concurrency limits"]
            }"#,
        )
        .unwrap();

        assert_eq!(analysis.consensus.len(), 1);
        assert_eq!(analysis.contradictions[0].topic, "sidecar");
        assert_eq!(analysis.contradictions[0].stances.len(), 2);
        assert_eq!(analysis.contradictions[0].stances[0].model, "panel-a");
        assert_eq!(analysis.partial_coverage[0].models, vec!["panel-a"]);
        assert_eq!(analysis.unique_insights[0].model, "panel-b");
        assert_eq!(analysis.blind_spots.len(), 1);
    }

    #[test]
    fn partial_deliberation_analysis_defaults_missing_sections() {
        // A small model may only return some sections; missing ones default empty.
        let analysis: DeliberationAnalysis =
            serde_json::from_str(r#"{ "consensus": ["a", "b"] }"#).unwrap();

        assert_eq!(analysis.consensus.len(), 2);
        assert!(analysis.contradictions.is_empty());
        assert!(analysis.partial_coverage.is_empty());
        assert!(analysis.unique_insights.is_empty());
        assert!(analysis.blind_spots.is_empty());
    }

    #[test]
    fn native_output_includes_analysis_but_standard_formats_do_not() {
        let decision = FusionDecision {
            task: "task".to_string(),
            strategy: FusionStrategy::Deliberation,
            final_answer: "final".to_string(),
            confidence: 1.0,
            candidates: vec![CandidateAnswer {
                agent_id: "panel-a".to_string(),
                role: None,
                provider_id: "local".to_string(),
                model: "qwen2.5:7b".to_string(),
                content: "candidate".to_string(),
                thinking: None,
                weight: 1.0,
                latency_ms: 5,
            }],
            synthesis: None,
            analysis: Some(DeliberationAnalysis {
                consensus: vec!["shared point".to_string()],
                ..Default::default()
            }),
            errors: Vec::new(),
            tool_invocations: Vec::new(),
        };

        let native = decision.to_output_value(FusionOutputFormat::Native);
        assert_eq!(native["analysis"]["consensus"][0], "shared point");

        let openai = decision.to_output_value(FusionOutputFormat::ChatCompletion);
        assert!(openai.get("analysis").is_none());

        let anthropic = decision.to_output_value(FusionOutputFormat::Message);
        assert!(anthropic.get("analysis").is_none());
    }

    #[test]
    fn text_message_serializes_as_plain_string() {
        let message = ChatMessage::user("hello");
        let value = serde_json::to_value(&message).unwrap();
        assert_eq!(value["role"], "user");
        assert_eq!(value["content"], "hello");
    }

    #[test]
    fn image_message_serializes_to_openai_content_parts() {
        let message = ChatMessage::user_with_images(
            "describe",
            vec![ImageUrl {
                url: "data:image/png;base64,AAAA".to_string(),
            }],
        );
        assert!(message.has_images());

        let value = serde_json::to_value(&message).unwrap();
        let parts = value["content"].as_array().unwrap();
        assert_eq!(parts[0]["type"], "text");
        assert_eq!(parts[0]["text"], "describe");
        assert_eq!(parts[1]["type"], "image_url");
        assert_eq!(parts[1]["image_url"]["url"], "data:image/png;base64,AAAA");
    }

    #[test]
    fn message_content_text_helper_drops_images() {
        let message = ChatMessage::user_with_images(
            "the prompt",
            vec![ImageUrl {
                url: "http://x/y.png".to_string(),
            }],
        );
        assert_eq!(message.text(), "the prompt");
        assert_eq!(message.content.images().len(), 1);
    }

    #[test]
    fn string_content_round_trips_for_backward_compat() {
        // Old payloads with a bare string content still deserialize.
        let message: ChatMessage =
            serde_json::from_str(r#"{ "role": "user", "content": "legacy" }"#).unwrap();
        assert!(!message.has_images());
        assert_eq!(message.text(), "legacy");
    }
}
