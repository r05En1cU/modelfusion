mod anthropic;
mod openai;

use std::{env, fs, time::Duration};

use reqwest::Client;
use serde_json::Value;

use crate::{CompletionRequest, CompletionResponse, ProviderConfig, ProviderKind, Result};

#[derive(Clone)]
pub struct ProviderClient {
    config: ProviderConfig,
    http: Client,
    api_key: Option<String>,
}

pub(crate) fn merge_extra_body(mut payload: Value, extra_body: Option<&Value>) -> Value {
    let Some(extra_body) = extra_body.and_then(Value::as_object) else {
        return payload;
    };
    let Some(payload) = payload.as_object_mut() else {
        return payload;
    };

    for (key, value) in extra_body {
        payload.insert(key.clone(), value.clone());
    }

    Value::Object(payload.clone())
}

impl ProviderClient {
    pub fn new(config: ProviderConfig) -> Result<Self> {
        let timeout = Duration::from_secs(config.timeout_secs.unwrap_or(120));
        let http = Client::builder().timeout(timeout).build()?;
        let api_key = resolve_api_key(&config)?;

        Ok(Self {
            config,
            http,
            api_key,
        })
    }

    pub fn id(&self) -> &str {
        &self.config.id
    }

    pub fn model(&self) -> &str {
        &self.config.model
    }

    pub async fn complete(&self, request: CompletionRequest) -> Result<CompletionResponse> {
        match self.config.kind {
            ProviderKind::OpenAiCompatible => {
                openai::complete(&self.http, &self.config, self.api_key.as_deref(), request).await
            }
            ProviderKind::AnthropicCompatible => {
                anthropic::complete(&self.http, &self.config, self.api_key.as_deref(), request)
                    .await
            }
        }
    }
}

fn resolve_api_key(config: &ProviderConfig) -> Result<Option<String>> {
    if let Some(api_key) = normalize_secret(config.api_key.as_deref()) {
        return Ok(Some(api_key));
    }

    if let Some(api_key_file) = config.api_key_file.as_deref() {
        let api_key = fs::read_to_string(api_key_file)?;
        return Ok(normalize_secret(Some(&api_key)));
    }

    if let Some(api_key_env) = config.api_key_env.as_deref() {
        if let Ok(api_key) = env::var(api_key_env) {
            if let Some(api_key) = normalize_secret(Some(&api_key)) {
                return Ok(Some(api_key));
            }
        }
    }

    Ok(match config.kind {
        ProviderKind::OpenAiCompatible => env::var("OPENAI_API_KEY")
            .ok()
            .and_then(|key| normalize_secret(Some(&key))),
        ProviderKind::AnthropicCompatible => env::var("ANTHROPIC_API_KEY")
            .ok()
            .and_then(|key| normalize_secret(Some(&key))),
    })
}

fn normalize_secret(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
}

fn base_url(config: &ProviderConfig) -> &'static str {
    match config.kind {
        ProviderKind::OpenAiCompatible => "https://api.openai.com/v1",
        ProviderKind::AnthropicCompatible => "https://api.anthropic.com",
    }
}

fn endpoint(config: &ProviderConfig, path: &str) -> String {
    let base = config
        .base_url
        .as_deref()
        .unwrap_or_else(|| base_url(config))
        .trim_end_matches('/');
    format!("{base}{path}")
}
