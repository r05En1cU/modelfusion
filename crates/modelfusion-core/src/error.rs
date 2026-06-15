use reqwest::StatusCode;
use thiserror::Error;

pub type Result<T> = std::result::Result<T, ModelFusionError>;

#[derive(Debug, Error)]
pub enum ModelFusionError {
    #[error("agent `{agent_id}` references unknown provider `{provider_id}`")]
    AgentProviderNotFound {
        agent_id: String,
        provider_id: String,
    },

    #[error("all agents failed: {0}")]
    AllAgentsFailed(String),

    #[error("model api error from `{provider_id}` ({status}): {body}")]
    Api {
        provider_id: String,
        status: StatusCode,
        body: String,
    },

    #[error("provider `{0}` returned an empty response")]
    EmptyResponse(String),

    #[error("invalid config: {0}")]
    InvalidConfig(String),

    #[error("provider `{0}` was not found")]
    ProviderNotFound(String),

    #[error("http request failed: {0}")]
    Http(#[from] reqwest::Error),

    #[error("io failed: {0}")]
    Io(#[from] std::io::Error),

    #[error("toml parse failed: {0}")]
    Toml(#[from] toml::de::Error),

    #[error("json conversion failed: {0}")]
    Json(#[from] serde_json::Error),
}
