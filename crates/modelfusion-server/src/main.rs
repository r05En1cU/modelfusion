use std::{net::SocketAddr, path::PathBuf, sync::Arc};

use anyhow::Result;
use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use clap::Parser;
use modelfusion_core::{
    load_config, ChatMessage, CompletionRequest, FusionEngine, FusionOutputFormat, ModelFusionError,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tracing::info;

#[derive(Parser)]
#[command(name = "modelfusion-server")]
#[command(about = "Local HTTP API for ModelFusion")]
struct Args {
    #[arg(short, long, default_value = "examples/local-openai-compatible.toml")]
    config: PathBuf,
    #[arg(long, default_value = "127.0.0.1:8787")]
    bind: SocketAddr,
}

#[derive(Clone)]
struct AppState {
    engine: Arc<FusionEngine>,
}

#[derive(Deserialize)]
struct RunRequest {
    prompt: String,
    format: Option<FusionOutputFormat>,
}

#[derive(Deserialize)]
struct OpenAiChatCompletionRequest {
    messages: Vec<ChatMessage>,
}

#[derive(Deserialize)]
struct AnthropicMessagesRequest {
    system: Option<AnthropicText>,
    messages: Vec<AnthropicMessage>,
}

#[derive(Deserialize)]
struct AnthropicMessage {
    role: String,
    content: AnthropicText,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum AnthropicText {
    Text(String),
    Blocks(Vec<AnthropicContentBlock>),
}

#[derive(Deserialize)]
struct AnthropicContentBlock {
    #[serde(rename = "type")]
    kind: String,
    text: Option<String>,
}

#[derive(Serialize)]
struct HealthResponse {
    status: &'static str,
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();

    let args = Args::parse();
    let config = load_config(args.config)?;
    let state = AppState {
        engine: Arc::new(FusionEngine::new(config)?),
    };

    let app = Router::new()
        .route("/health", get(health))
        .route("/v1/fusion/run", post(run_fusion))
        .route("/v1/chat/completions", post(openai_chat_completions))
        .route("/v1/messages", post(anthropic_messages))
        .route("/v1/providers/:provider_id/chat", post(provider_chat))
        .with_state(state);

    let listener = TcpListener::bind(args.bind).await?;
    info!("listening on http://{}", args.bind);
    axum::serve(listener, app).await?;

    Ok(())
}

async fn health() -> Json<HealthResponse> {
    Json(HealthResponse { status: "ok" })
}

async fn run_fusion(
    State(state): State<AppState>,
    Json(payload): Json<RunRequest>,
) -> ApiResult<Json<Value>> {
    let format = payload.format.unwrap_or_default();
    let decision = state.engine.run(payload.prompt).await?;
    Ok(Json(decision.to_output_value(format)))
}

async fn openai_chat_completions(
    State(state): State<AppState>,
    Json(payload): Json<OpenAiChatCompletionRequest>,
) -> ApiResult<Json<Value>> {
    let decision = state
        .engine
        .run(chat_messages_to_prompt(&payload.messages))
        .await?;
    Ok(Json(
        decision.to_output_value(FusionOutputFormat::ChatCompletion),
    ))
}

async fn anthropic_messages(
    State(state): State<AppState>,
    Json(payload): Json<AnthropicMessagesRequest>,
) -> ApiResult<Json<Value>> {
    let decision = state.engine.run(payload.into_prompt()).await?;
    Ok(Json(decision.to_output_value(FusionOutputFormat::Message)))
}

async fn provider_chat(
    State(state): State<AppState>,
    Path(provider_id): Path<String>,
    Json(payload): Json<CompletionRequest>,
) -> ApiResult<Json<modelfusion_core::CompletionResponse>> {
    let response = state.engine.chat(&provider_id, payload).await?;
    Ok(Json(response))
}

impl AnthropicMessagesRequest {
    fn into_prompt(self) -> String {
        let mut lines = Vec::new();
        if let Some(system) = self.system {
            let system = system.into_text();
            if !system.trim().is_empty() {
                lines.push(format!("system: {system}"));
            }
        }

        lines.extend(self.messages.into_iter().filter_map(|message| {
            let content = message.content.into_text();
            if content.trim().is_empty() {
                None
            } else {
                Some(format!("{}: {}", message.role, content))
            }
        }));

        lines.join("\n\n")
    }
}

impl AnthropicText {
    fn into_text(self) -> String {
        match self {
            Self::Text(text) => text,
            Self::Blocks(blocks) => blocks
                .into_iter()
                .filter(|block| block.kind == "text")
                .filter_map(|block| block.text)
                .collect::<Vec<_>>()
                .join("\n"),
        }
    }
}

fn chat_messages_to_prompt(messages: &[ChatMessage]) -> String {
    messages
        .iter()
        .map(|message| format!("{}: {}", message.role.as_str(), message.text()))
        .collect::<Vec<_>>()
        .join("\n\n")
}

type ApiResult<T> = std::result::Result<T, ApiError>;

struct ApiError(ModelFusionError);

impl From<ModelFusionError> for ApiError {
    fn from(error: ModelFusionError) -> Self {
        Self(error)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = match &self.0 {
            ModelFusionError::Api { status, .. } => *status,
            ModelFusionError::ProviderNotFound(_)
            | ModelFusionError::AgentProviderNotFound { .. } => StatusCode::NOT_FOUND,
            ModelFusionError::InvalidConfig(_) => StatusCode::BAD_REQUEST,
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        };

        (
            status,
            Json(json!({
                "error": self.0.to_string(),
            })),
        )
            .into_response()
    }
}
