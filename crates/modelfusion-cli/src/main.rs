use std::path::{Path, PathBuf};

use anyhow::{anyhow, Result};
use base64::Engine;
use clap::{Parser, Subcommand};
use modelfusion_core::{
    load_config, ChatMessage, CompletionRequest, FusionEngine, FusionOutputFormat, ImageUrl,
    ProviderConfig, ProviderKind,
};

#[derive(Parser)]
#[command(name = "modelfusion")]
#[command(about = "Lightweight local host for multi-agent LLM fusion")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Call one OpenAI/Anthropic-compatible provider directly.
    Chat {
        #[arg(long, default_value = "openai-compatible")]
        kind: String,
        #[arg(long)]
        base_url: Option<String>,
        #[arg(long)]
        model: String,
        #[arg(long)]
        prompt: String,
        #[arg(long)]
        system: Option<String>,
        /// Image file to attach (repeatable). PNG/JPEG/GIF/WebP.
        #[arg(long = "image")]
        images: Vec<PathBuf>,
        #[arg(long)]
        api_key_env: Option<String>,
        #[arg(long)]
        api_key: Option<String>,
        #[arg(long)]
        temperature: Option<f32>,
        #[arg(long)]
        max_tokens: Option<u32>,
        #[arg(long)]
        json: bool,
    },

    /// Run a configured multi-agent fusion session.
    Run {
        #[arg(short, long, default_value = "examples/local-openai-compatible.toml")]
        config: PathBuf,
        #[arg(long)]
        prompt: String,
        /// Image file to attach (repeatable). Triggers Stage 0 multimodal routing.
        #[arg(long = "image")]
        images: Vec<PathBuf>,
        #[arg(long, default_value = "native")]
        format: String,
        #[arg(long)]
        json: bool,
        /// Append the full native decision (with timestamp) as one JSONL line to this file.
        #[arg(long)]
        log: Option<PathBuf>,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();

    match Cli::parse().command {
        Command::Chat {
            kind,
            base_url,
            model,
            prompt,
            system,
            images,
            api_key_env,
            api_key,
            temperature,
            max_tokens,
            json,
        } => {
            let config = modelfusion_core::FusionConfig {
                secrets: Default::default(),
                providers: vec![ProviderConfig {
                    id: "cli".to_string(),
                    kind: parse_provider_kind(&kind)?,
                    model,
                    base_url,
                    api_key_ref: None,
                    api_key_env,
                    api_key_file: None,
                    api_key,
                    timeout_secs: Some(120),
                    temperature,
                    max_tokens,
                    extra_body: None,
                    capabilities: Vec::new(),
                }],
                agents: Vec::new(),
                fusion: Default::default(),
            };
            let engine = FusionEngine::new(config)?;
            let image_urls = load_images(&images)?;
            let mut messages = Vec::new();
            if let Some(system) = system {
                messages.push(ChatMessage::system(system));
            }
            if image_urls.is_empty() {
                messages.push(ChatMessage::user(prompt));
            } else {
                messages.push(ChatMessage::user_with_images(prompt, image_urls));
            }

            let response = engine
                .chat(
                    "cli",
                    CompletionRequest {
                        messages,
                        model: None,
                        temperature,
                        max_tokens,
                        extra_body: None,
                        tools: None,
                        tool_choice: None,
                    },
                )
                .await?;

            if json {
                println!("{}", serde_json::to_string_pretty(&response)?);
            } else {
                println!("{}", response.content);
            }
        }
        Command::Run {
            config,
            prompt,
            images,
            format,
            json,
            log,
        } => {
            let fusion_config = load_config(&config)?;
            let engine = FusionEngine::new(fusion_config)?;
            let image_urls = load_images(&images)?;
            let decision = if image_urls.is_empty() {
                engine.run(prompt).await?
            } else {
                engine.run_with_images(prompt, image_urls).await?
            };

            if let Some(log_path) = log.as_ref() {
                append_run_log(log_path, &config, &decision)?;
            }

            let format = parse_output_format(&format)?;

            if json || format != FusionOutputFormat::Native {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&decision.to_output_value(format))?
                );
            } else {
                println!("{}", decision.final_answer);
            }
        }
    }

    Ok(())
}

fn parse_output_format(value: &str) -> Result<FusionOutputFormat> {
    match value {
        "native" => Ok(FusionOutputFormat::Native),
        "chatcompletion" | "chat-completion" | "chat_completion" | "openai" | "open-ai" => {
            Ok(FusionOutputFormat::ChatCompletion)
        }
        "message" | "anthropic" => Ok(FusionOutputFormat::Message),
        other => Err(anyhow!(
            "unknown output format `{other}`, expected native, chatcompletion, or message"
        )),
    }
}

fn parse_provider_kind(value: &str) -> Result<ProviderKind> {
    match value {
        "openai-compatible" | "openai" => Ok(ProviderKind::OpenAiCompatible),
        "anthropic-compatible" | "anthropic" => Ok(ProviderKind::AnthropicCompatible),
        other => Err(anyhow!(
            "unknown provider kind `{other}`, expected openai-compatible or anthropic-compatible"
        )),
    }
}

fn append_run_log(
    path: &Path,
    config_path: &Path,
    decision: &modelfusion_core::FusionDecision,
) -> Result<()> {
    use std::io::Write;
    let entry = serde_json::json!({
        "ts_unix": std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_secs())
            .unwrap_or(0),
        "config": config_path.display().to_string(),
        "decision": decision.to_output_value(FusionOutputFormat::Native),
    });
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|error| anyhow!("failed to open log file `{}`: {error}", path.display()))?;
    writeln!(file, "{}", serde_json::to_string(&entry)?)?;
    Ok(())
}

fn load_images(paths: &[PathBuf]) -> Result<Vec<ImageUrl>> {
    paths
        .iter()
        .map(|path| {
            Ok(ImageUrl {
                url: image_to_data_url(path)?,
            })
        })
        .collect()
}

fn image_to_data_url(path: &Path) -> Result<String> {
    let bytes = std::fs::read(path)
        .map_err(|error| anyhow!("failed to read image `{}`: {error}", path.display()))?;
    let mime = match path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        _ => "image/png",
    };
    let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
    Ok(format!("data:{mime};base64,{encoded}"))
}
