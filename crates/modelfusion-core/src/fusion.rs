use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

use futures::future::join_all;
use serde_json::{json, Value};

use crate::{
    provider::ProviderClient, AgentConfig, AgentError, CandidateAnswer, ChatMessage,
    CompletionRequest, CompletionResponse, DeliberationAnalysis, FusionConfig, FusionDecision,
    FusionOptions, FusionStrategy, ImageUrl, ModelCapability, ModelFusionError, ProviderConfig,
    Result, ToolInvocation, ToolSpec,
};

const SYNTH_TOOL_HINT: &str = "You have tools available, including `ask_vision`, which inspects the \
original input image(s) directly. The candidate answers and analysis above may be missing specific \
image details. If you lack any precise detail needed to answer (an exact value, a label, a legend \
entry, a data point), DO NOT say the information is unavailable — call `ask_vision` with a focused \
question to obtain it, then write the final answer.";

const TRANSCRIBE_INSTRUCTION: &str = "Transcribe the attached image(s) for a text-only model with \
maximum fidelity. Report, as applicable: every piece of legible text verbatim; for charts or \
graphs — the chart type, the axis titles and their ranges, each series name, and the numeric value \
at every data point (give a tight estimate when a value is not labeled), plus notable maxima, \
minima, and crossover points; for tables — the data row by row; for diagrams — the components and \
how they connect. Be precise with numbers. Do NOT interpret, summarize, or answer any question — \
only describe what is visibly present.";

const JUDGE_INSTRUCTIONS: &str = "You are a deliberation judge. You are given an original task and \
several candidate answers from different models. Do NOT answer the task yourself. Output ONLY a \
single JSON object, with no prose and no code fences, using exactly these keys:\n\
  consensus: string[] — points most or all candidates agree on\n\
  contradictions: [{ \"topic\": string, \"stances\": [{ \"model\": string, \"stance\": string }] }]\n\
  partial_coverage: [{ \"models\": string[], \"point\": string }] — points only some candidates raised\n\
  unique_insights: [{ \"model\": string, \"insight\": string }] — points raised by a single candidate\n\
  blind_spots: string[] — important points every candidate missed\n\
Use the given model identifiers verbatim for the \"model\"/\"models\" fields.";

#[derive(Clone)]
pub struct FusionEngine {
    config: FusionConfig,
    clients: HashMap<String, ProviderClient>,
}

impl FusionEngine {
    pub fn new(config: FusionConfig) -> Result<Self> {
        let mut clients = HashMap::new();
        for provider in config.providers.iter().cloned() {
            let id = provider.id.clone();
            clients.insert(id, ProviderClient::new(provider)?);
        }

        for agent in &config.agents {
            if !clients.contains_key(&agent.provider) {
                return Err(ModelFusionError::AgentProviderNotFound {
                    agent_id: agent.id.clone(),
                    provider_id: agent.provider.clone(),
                });
            }
        }

        validate_fusion_references(&config)?;

        Ok(Self { config, clients })
    }

    pub async fn chat(
        &self,
        provider_id: &str,
        request: CompletionRequest,
    ) -> Result<CompletionResponse> {
        let client = self
            .clients
            .get(provider_id)
            .ok_or_else(|| ModelFusionError::ProviderNotFound(provider_id.to_string()))?;
        client.complete(request).await
    }

    pub async fn run(&self, prompt: impl Into<String>) -> Result<FusionDecision> {
        self.run_with_images(prompt, Vec::new()).await
    }

    /// Run a fusion session with optional image inputs. When images are present
    /// and the panel contains text-only models, Stage 0 transcribes the images
    /// once with a multimodal agent and injects the transcript into the
    /// text-only models' prompts so the whole panel shares context.
    pub async fn run_with_images(
        &self,
        prompt: impl Into<String>,
        images: Vec<ImageUrl>,
    ) -> Result<FusionDecision> {
        let prompt = prompt.into();
        if self.config.agents.is_empty() {
            return Err(ModelFusionError::InvalidConfig(
                "at least one agent is required".to_string(),
            ));
        }

        let strategy = resolve_strategy(&self.config.fusion);
        let judge_id = judge_agent_id(&self.config.fusion);
        let synth_id = self.config.fusion.synthesizer_agent.clone();

        // For deliberation the judge and synthesizer must not also run as panel
        // candidates; for other strategies the panel is every configured agent
        // (preserving existing behavior).
        let panel = select_panel(
            &self.config.agents,
            strategy,
            judge_id.as_deref(),
            synth_id.as_deref(),
        );
        if panel.is_empty() {
            return Err(ModelFusionError::InvalidConfig(
                "deliberation strategy needs at least one panel agent besides the judge and synthesizer"
                    .to_string(),
            ));
        }

        let mut errors = Vec::new();
        let mut tool_invocations = Vec::new();

        // Stage 0: only when there are images AND at least one text-only panel
        // agent that would otherwise miss them.
        let needs_transcript = !images.is_empty()
            && panel
                .iter()
                .any(|agent| !self.agent_is_multimodal(&agent.provider));
        let transcript = if needs_transcript {
            match self.transcribe(&images).await {
                Ok(text) => Some(text),
                Err(error) => {
                    errors.push(AgentError {
                        agent_id: self
                            .transcriber_agent_id()
                            .unwrap_or_else(|| "transcriber".to_string()),
                        message: format_error_chain(&error),
                    });
                    None
                }
            }
        } else {
            None
        };

        let futures = panel.iter().cloned().map(|agent| {
            let agent_id = agent.id.clone();
            let client = self.clients.get(&agent.provider).cloned();
            let user_message = self.panel_user_message(&agent, &prompt, &images, transcript.as_deref());
            async move {
                let result = match client {
                    Some(client) => run_agent(agent, client, user_message).await,
                    None => Err(ModelFusionError::AgentProviderNotFound {
                        agent_id: agent.id,
                        provider_id: agent.provider,
                    }),
                };

                result.map_err(|error| AgentError {
                    agent_id,
                    message: format_error_chain(&error),
                })
            }
        });

        let results = join_all(futures).await;
        let mut candidates = Vec::new();

        for result in results {
            match result {
                Ok(candidate) => candidates.push(candidate),
                Err(error) => errors.push(error),
            }
        }

        if candidates.is_empty() {
            let joined = errors
                .iter()
                .map(|error| error.message.as_str())
                .collect::<Vec<_>>()
                .join("; ");
            return Err(ModelFusionError::AllAgentsFailed(joined));
        }

        let mut synthesis = None;
        let mut analysis = None;
        let final_answer = match strategy {
            FusionStrategy::Deliberation => {
                // Stage 2: judge produces structured analysis; failure degrades
                // to no analysis and is recorded in `errors`.
                analysis = match self.deliberate(&prompt, &candidates).await {
                    Ok(value) => Some(value),
                    Err(error) => {
                        errors.push(AgentError {
                            agent_id: judge_id.clone().unwrap_or_else(|| "judge".to_string()),
                            message: format_error_chain(&error),
                        });
                        None
                    }
                };

                // Stage 3: synthesizer writes the final answer (running a bounded
                // tool loop if tools are enabled); failure degrades to the
                // highest-weight candidate.
                match self
                    .run_synthesizer(
                        &prompt,
                        &candidates,
                        analysis.as_ref(),
                        &images,
                        &mut errors,
                        &mut tool_invocations,
                    )
                    .await
                {
                    Ok(answer) => {
                        let content = answer.content.clone();
                        synthesis = Some(answer);
                        content
                    }
                    Err(error) => {
                        errors.push(AgentError {
                            agent_id: synth_id
                                .clone()
                                .unwrap_or_else(|| "synthesizer".to_string()),
                            message: format_error_chain(&error),
                        });
                        best_candidate(&candidates)
                            .map(|candidate| candidate.content.clone())
                            .unwrap_or_default()
                    }
                }
            }
            FusionStrategy::Synthesis => {
                let synthesized = self.synthesize(&prompt, &candidates).await?;
                let content = synthesized.content.clone();
                synthesis = Some(synthesized);
                content
            }
            FusionStrategy::HighestWeight => best_candidate(&candidates)
                .map(|candidate| candidate.content.clone())
                .unwrap_or_default(),
        };

        Ok(FusionDecision {
            task: prompt,
            strategy,
            final_answer,
            confidence: confidence(&panel, &candidates),
            candidates,
            synthesis,
            analysis,
            errors,
            tool_invocations,
        })
    }

    fn agent_and_client(&self, agent_id: &str) -> Result<(AgentConfig, ProviderClient)> {
        let agent = self
            .config
            .agents
            .iter()
            .find(|agent| agent.id == agent_id)
            .ok_or_else(|| {
                ModelFusionError::InvalidConfig(format!("agent `{agent_id}` was not found"))
            })?
            .clone();
        let client = self
            .clients
            .get(&agent.provider)
            .cloned()
            .ok_or_else(|| ModelFusionError::ProviderNotFound(agent.provider.clone()))?;
        Ok((agent, client))
    }

    async fn synthesize(
        &self,
        prompt: &str,
        candidates: &[CandidateAnswer],
    ) -> Result<CandidateAnswer> {
        let synthesizer_id = self
            .config
            .fusion
            .synthesizer_agent
            .as_deref()
            .ok_or_else(|| {
                ModelFusionError::InvalidConfig(
                    "fusion.strategy = synthesis requires fusion.synthesizer_agent".to_string(),
                )
            })?;
        let (agent, client) = self.agent_and_client(synthesizer_id)?;
        run_agent(
            agent,
            client,
            ChatMessage::user(synthesis_prompt(prompt, candidates)),
        )
        .await
    }

    fn agent_is_multimodal(&self, provider_id: &str) -> bool {
        provider_is_multimodal(&self.config.providers, provider_id)
    }

    fn transcriber_agent_id(&self) -> Option<String> {
        if let Some(id) = self.config.fusion.transcriber_agent.clone() {
            return Some(id);
        }
        // Otherwise pick the first configured agent whose provider is multimodal.
        self.config
            .agents
            .iter()
            .find(|agent| self.agent_is_multimodal(&agent.provider))
            .map(|agent| agent.id.clone())
    }

    async fn transcribe(&self, images: &[ImageUrl]) -> Result<String> {
        // Prefer a configured/auto-selected multimodal agent (honors its system
        // prompt and params).
        if let Some(agent_id) = self.transcriber_agent_id() {
            let (agent, client) = self.agent_and_client(&agent_id)?;
            let message = ChatMessage::user_with_images(TRANSCRIBE_INSTRUCTION, images.to_vec());
            return Ok(run_agent(agent, client, message).await?.content);
        }

        // Fall back to a multimodal provider directly (no agent required): the
        // explicit vision_provider, else the first multimodal provider.
        let provider_id = self
            .config
            .fusion
            .tools
            .vision_provider
            .clone()
            .or_else(|| self.first_multimodal_provider_id())
            .ok_or_else(|| {
                ModelFusionError::InvalidConfig(
                    "image input requires a multimodal agent or provider (set \
                     fusion.transcriber_agent, fusion.tools.vision_provider, or mark a provider \
                     capabilities = [\"multimodal-input\"])"
                        .to_string(),
                )
            })?;
        let client = self
            .clients
            .get(&provider_id)
            .cloned()
            .ok_or_else(|| ModelFusionError::ProviderNotFound(provider_id.clone()))?;
        let request = CompletionRequest {
            messages: vec![ChatMessage::user_with_images(
                TRANSCRIBE_INSTRUCTION,
                images.to_vec(),
            )],
            model: None,
            temperature: None,
            max_tokens: None,
            extra_body: None,
            tools: None,
            tool_choice: None,
        };
        Ok(client.complete(request).await?.content)
    }

    /// Build the user message for one panel agent: multimodal agents get the
    /// raw images; text-only agents get the prompt plus the transcript (if any).
    fn panel_user_message(
        &self,
        agent: &AgentConfig,
        prompt: &str,
        images: &[ImageUrl],
        transcript: Option<&str>,
    ) -> ChatMessage {
        if images.is_empty() {
            return ChatMessage::user(prompt.to_string());
        }
        if self.agent_is_multimodal(&agent.provider) {
            return ChatMessage::user_with_images(prompt.to_string(), images.to_vec());
        }
        match transcript {
            Some(text) => {
                ChatMessage::user(format!("{prompt}\n\n[Image transcription]\n{text}"))
            }
            None => ChatMessage::user(prompt.to_string()),
        }
    }

    async fn deliberate(
        &self,
        prompt: &str,
        candidates: &[CandidateAnswer],
    ) -> Result<DeliberationAnalysis> {
        let judge_id = judge_agent_id(&self.config.fusion).ok_or_else(|| {
            ModelFusionError::InvalidConfig(
                "deliberation strategy requires fusion.judge_agent or fusion.synthesizer_agent"
                    .to_string(),
            )
        })?;
        let (agent, client) = self.agent_and_client(&judge_id)?;
        let response = run_agent(
            agent,
            client,
            ChatMessage::user(judge_prompt(prompt, candidates)),
        )
        .await?;
        let json = extract_json(&response.content).ok_or_else(|| {
            ModelFusionError::InvalidConfig(format!(
                "judge `{judge_id}` did not return a JSON object"
            ))
        })?;
        let analysis = serde_json::from_str::<DeliberationAnalysis>(json)?;
        Ok(analysis)
    }

    /// Run the synthesizer. With tools enabled and images present, this drives a
    /// bounded tool loop (the synth can call `ask_vision` to fill gaps); cap
    /// diagnostics are pushed to `notes`. Otherwise it is a one-shot call.
    async fn run_synthesizer(
        &self,
        prompt: &str,
        candidates: &[CandidateAnswer],
        analysis: Option<&DeliberationAnalysis>,
        images: &[ImageUrl],
        notes: &mut Vec<AgentError>,
        trace: &mut Vec<ToolInvocation>,
    ) -> Result<CandidateAnswer> {
        let synthesizer_id = self
            .config
            .fusion
            .synthesizer_agent
            .as_deref()
            .ok_or_else(|| {
                ModelFusionError::InvalidConfig(
                    "deliberation strategy requires fusion.synthesizer_agent".to_string(),
                )
            })?;
        let (agent, client) = self.agent_and_client(synthesizer_id)?;
        let base_prompt = synthesis_with_analysis_prompt(prompt, candidates, analysis);
        let tools = self.synth_tool_specs();

        // No tools configured, or nothing visual to inspect: legacy one-shot.
        if tools.is_empty() || images.is_empty() {
            return run_agent(agent, client, ChatMessage::user(base_prompt)).await;
        }

        let started_at = Instant::now();
        let mut messages = Vec::new();
        if let Some(system_prompt) = agent.system_prompt.as_deref() {
            messages.push(ChatMessage::system(system_prompt));
        }
        // Nudge the synthesizer to actually use its tools instead of declaring
        // missing information unavailable.
        messages.push(ChatMessage::user(format!("{base_prompt}\n\n{SYNTH_TOOL_HINT}")));

        let max_turns = self.config.fusion.tools.max_tool_turns.max(1);
        let mut tool_invocations = 0u32;
        let mut tool_failures = 0u32;

        for _ in 0..max_turns {
            let response = client
                .complete(synth_request(&agent, messages.clone(), Some(tools.clone()), None))
                .await?;
            if response.tool_calls.is_empty() {
                return Ok(candidate_from_response(&agent, response, started_at.elapsed()));
            }

            messages.push(ChatMessage::assistant_with_tool_calls(
                response.content.clone(),
                response.tool_calls.clone(),
            ));
            for call in &response.tool_calls {
                tool_invocations += 1;
                let (ok, result) = match self.execute_tool(&call.name, &call.arguments, images).await
                {
                    Ok(text) => (true, text),
                    Err(error) => {
                        tool_failures += 1;
                        (
                            false,
                            format!("tool `{}` failed: {}", call.name, format_error_chain(&error)),
                        )
                    }
                };
                trace.push(ToolInvocation {
                    tool: call.name.clone(),
                    arguments: call.arguments.clone(),
                    ok,
                    output: truncate(&result, 1000),
                });
                messages.push(ChatMessage::tool_result(&call.id, result));
            }
        }

        // Turn cap reached while still requesting tools. Record *why* (so the
        // caller can tell upstream-info-gap from tool-failure), then force one
        // final answer with tools disabled.
        let likely_cause = if tool_failures > 0 {
            "tool execution failures"
        } else {
            "upstream information still insufficient"
        };
        notes.push(AgentError {
            agent_id: synthesizer_id.to_string(),
            message: format!(
                "tool turn cap ({max_turns}) reached: {tool_invocations} tool call(s), \
                 {tool_failures} failed; likely cause: {likely_cause}",
            ),
        });
        let response = client
            .complete(synth_request(
                &agent,
                messages,
                Some(tools),
                Some(json!("none")),
            ))
            .await?;
        Ok(candidate_from_response(&agent, response, started_at.elapsed()))
    }

    fn synth_tool_specs(&self) -> Vec<ToolSpec> {
        self.config
            .fusion
            .tools
            .enabled
            .iter()
            .filter_map(|name| tool_spec_for(name))
            .collect()
    }

    async fn execute_tool(&self, name: &str, arguments: &str, images: &[ImageUrl]) -> Result<String> {
        match name {
            "ask_vision" => {
                let args: Value = serde_json::from_str(arguments).unwrap_or(Value::Null);
                let question = args
                    .get("question")
                    .and_then(Value::as_str)
                    .unwrap_or("Describe the image(s) in precise detail.");
                self.ask_vision(question, images).await
            }
            other => Err(ModelFusionError::InvalidConfig(format!(
                "synthesizer requested unknown tool `{other}`"
            ))),
        }
    }

    async fn ask_vision(&self, question: &str, images: &[ImageUrl]) -> Result<String> {
        let provider_id = self
            .config
            .fusion
            .tools
            .vision_provider
            .clone()
            .or_else(|| self.first_multimodal_provider_id())
            .ok_or_else(|| {
                ModelFusionError::InvalidConfig(
                    "ask_vision requires a multimodal provider (set fusion.tools.vision_provider \
                     or mark a provider capabilities = [\"multimodal-input\"])"
                        .to_string(),
                )
            })?;
        let client = self
            .clients
            .get(&provider_id)
            .cloned()
            .ok_or_else(|| ModelFusionError::ProviderNotFound(provider_id.clone()))?;
        let request = CompletionRequest {
            messages: vec![ChatMessage::user_with_images(question, images.to_vec())],
            model: None,
            temperature: None,
            max_tokens: None,
            extra_body: None,
            tools: None,
            tool_choice: None,
        };
        Ok(client.complete(request).await?.content)
    }

    fn first_multimodal_provider_id(&self) -> Option<String> {
        self.config
            .providers
            .iter()
            .find(|provider| provider_is_multimodal(&self.config.providers, &provider.id))
            .map(|provider| provider.id.clone())
    }
}

/// Build the `ToolSpec` for a known internal tool name. Phase A exposes only
/// `ask_vision`; `consult_panel` / `web_*` are phase B and return `None`.
fn tool_spec_for(name: &str) -> Option<ToolSpec> {
    match name {
        "ask_vision" => Some(ToolSpec {
            name: "ask_vision".to_string(),
            description: "Ask a vision-capable model a specific question about the input image(s). \
                          Use when you need a precise detail (an exact value, a label, a legend \
                          entry) that the analysis or transcript does not cover."
                .to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "question": {
                        "type": "string",
                        "description": "The specific question to ask about the image(s)."
                    }
                },
                "required": ["question"]
            }),
        }),
        _ => None,
    }
}

fn synth_request(
    agent: &AgentConfig,
    messages: Vec<ChatMessage>,
    tools: Option<Vec<ToolSpec>>,
    tool_choice: Option<Value>,
) -> CompletionRequest {
    CompletionRequest {
        messages,
        model: None,
        temperature: agent.temperature,
        max_tokens: agent.max_tokens,
        extra_body: agent.extra_body.clone(),
        tools,
        tool_choice,
    }
}

fn candidate_from_response(
    agent: &AgentConfig,
    response: CompletionResponse,
    elapsed: Duration,
) -> CandidateAnswer {
    CandidateAnswer {
        agent_id: agent.id.clone(),
        role: agent.role.clone(),
        provider_id: response.provider_id,
        model: response.model,
        content: response.content,
        thinking: response.thinking,
        weight: agent.weight(),
        latency_ms: elapsed.as_millis().min(u128::from(u64::MAX)) as u64,
    }
}

fn truncate(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let head: String = text.chars().take(max_chars).collect();
    format!("{head}…[truncated]")
}

fn provider_is_multimodal(providers: &[ProviderConfig], provider_id: &str) -> bool {
    providers
        .iter()
        .find(|provider| provider.id == provider_id)
        .map(|provider| {
            provider.capabilities.iter().any(|capability| {
                matches!(
                    capability,
                    ModelCapability::MultimodalInput | ModelCapability::Vision
                )
            })
        })
        .unwrap_or(false)
}

async fn run_agent(
    agent: AgentConfig,
    client: ProviderClient,
    user_message: ChatMessage,
) -> Result<CandidateAnswer> {
    let mut messages = Vec::new();
    if let Some(system_prompt) = agent.system_prompt.as_deref() {
        messages.push(ChatMessage::system(system_prompt));
    }
    messages.push(user_message);

    let started_at = Instant::now();
    let weight = agent.weight();
    let response = client
        .complete(CompletionRequest {
            messages,
            model: None,
            temperature: agent.temperature,
            max_tokens: agent.max_tokens,
            extra_body: agent.extra_body,
            tools: None,
            tool_choice: None,
        })
        .await?;
    let latency_ms = started_at.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;

    Ok(CandidateAnswer {
        agent_id: agent.id,
        role: agent.role,
        provider_id: response.provider_id,
        model: response.model,
        content: response.content,
        thinking: response.thinking,
        weight,
        latency_ms,
    })
}

/// Resolve the effective strategy. A bare `highest-weight` config that names a
/// `synthesizer_agent` is promoted to `synthesis` (legacy behavior), but an
/// explicit `deliberation` strategy is never overridden.
fn resolve_strategy(options: &FusionOptions) -> FusionStrategy {
    match options.strategy {
        FusionStrategy::Deliberation => FusionStrategy::Deliberation,
        FusionStrategy::Synthesis => FusionStrategy::Synthesis,
        FusionStrategy::HighestWeight => {
            if options.synthesizer_agent.is_some() {
                FusionStrategy::Synthesis
            } else {
                FusionStrategy::HighestWeight
            }
        }
    }
}

fn judge_agent_id(options: &FusionOptions) -> Option<String> {
    options
        .judge_agent
        .clone()
        .or_else(|| options.synthesizer_agent.clone())
}

/// Panel agents for the generation stage. For deliberation the judge and
/// synthesizer are excluded so they do not pollute the candidate set; other
/// strategies use every configured agent.
fn select_panel(
    agents: &[AgentConfig],
    strategy: FusionStrategy,
    judge: Option<&str>,
    synthesizer: Option<&str>,
) -> Vec<AgentConfig> {
    if strategy != FusionStrategy::Deliberation {
        return agents.to_vec();
    }
    agents
        .iter()
        .filter(|agent| {
            Some(agent.id.as_str()) != judge && Some(agent.id.as_str()) != synthesizer
        })
        .cloned()
        .collect()
}

fn best_candidate(candidates: &[CandidateAnswer]) -> Option<&CandidateAnswer> {
    candidates.iter().max_by(|left, right| {
        left.weight
            .partial_cmp(&right.weight)
            .unwrap_or(Ordering::Equal)
            .then_with(|| right.latency_ms.cmp(&left.latency_ms))
    })
}

fn confidence(agents: &[AgentConfig], candidates: &[CandidateAnswer]) -> f32 {
    let total_weight = agents.iter().map(AgentConfig::weight).sum::<f32>();
    if total_weight <= f32::EPSILON {
        return 0.0;
    }

    let successful_weight = candidates
        .iter()
        .map(|candidate| candidate.weight)
        .sum::<f32>();
    (successful_weight / total_weight).clamp(0.0, 1.0)
}

/// Extract the outermost JSON object from a model response, tolerating code
/// fences or stray prose around it.
fn extract_json(text: &str) -> Option<&str> {
    let start = text.find('{')?;
    let end = text.rfind('}')?;
    if end >= start {
        Some(&text[start..=end])
    } else {
        None
    }
}

fn judge_prompt(prompt: &str, candidates: &[CandidateAnswer]) -> String {
    let mut content = String::new();
    content.push_str(JUDGE_INSTRUCTIONS);
    content.push_str("\n\nOriginal task:\n");
    content.push_str(prompt);
    content.push_str("\n\nCandidate answers:\n");

    for candidate in candidates {
        content.push_str("\n--- model: ");
        content.push_str(&candidate.agent_id);
        content.push('\n');
        content.push_str(&candidate.content);
        content.push('\n');
    }

    content
}

fn synthesis_prompt(prompt: &str, candidates: &[CandidateAnswer]) -> String {
    let mut content = String::new();
    content.push_str("You are the final fusion agent. Compare the candidate answers, preserve the strongest facts, resolve conflicts, and produce one concise final answer.\n\n");
    content.push_str("Original task:\n");
    content.push_str(prompt);
    content.push_str("\n\nCandidate answers:\n");

    for candidate in candidates {
        content.push_str("\n---\n");
        content.push_str("Agent: ");
        content.push_str(&candidate.agent_id);
        content.push_str("\nProvider: ");
        content.push_str(&candidate.provider_id);
        content.push_str("\nWeight: ");
        content.push_str(&candidate.weight.to_string());
        content.push_str("\nAnswer:\n");
        content.push_str(&candidate.content);
        content.push('\n');
    }

    content
}

fn synthesis_with_analysis_prompt(
    prompt: &str,
    candidates: &[CandidateAnswer],
    analysis: Option<&DeliberationAnalysis>,
) -> String {
    let mut content = synthesis_prompt(prompt, candidates);
    if let Some(analysis) = analysis {
        content.push_str(
            "\n\nA judge model produced this structured deliberation. Use it: lead with the \
             consensus, resolve the contradictions, cover the partial and unique points where \
             valid, and explicitly address the blind spots.\n",
        );
        content.push_str(&serde_json::to_string_pretty(analysis).unwrap_or_default());
        content.push('\n');
    }
    content
}

fn format_error_chain(error: &ModelFusionError) -> String {
    let mut parts = vec![error.to_string()];
    let mut source = std::error::Error::source(error);

    while let Some(error) = source {
        parts.push(error.to_string());
        source = error.source();
    }

    parts.join(": ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(id: &str) -> AgentConfig {
        AgentConfig {
            id: id.to_string(),
            provider: "local".to_string(),
            role: None,
            system_prompt: None,
            weight: None,
            temperature: None,
            max_tokens: None,
            extra_body: None,
        }
    }

    fn options(
        strategy: FusionStrategy,
        synthesizer: Option<&str>,
        judge: Option<&str>,
    ) -> FusionOptions {
        FusionOptions {
            strategy,
            synthesizer_agent: synthesizer.map(str::to_string),
            judge_agent: judge.map(str::to_string),
            transcriber_agent: None,
            tools: crate::FusionToolOptions::default(),
        }
    }

    #[test]
    fn resolve_strategy_does_not_override_deliberation() {
        let opts = options(FusionStrategy::Deliberation, Some("synth"), Some("judge"));
        assert_eq!(resolve_strategy(&opts), FusionStrategy::Deliberation);
    }

    #[test]
    fn resolve_strategy_promotes_highest_weight_with_synthesizer() {
        let opts = options(FusionStrategy::HighestWeight, Some("synth"), None);
        assert_eq!(resolve_strategy(&opts), FusionStrategy::Synthesis);
    }

    #[test]
    fn resolve_strategy_keeps_plain_highest_weight() {
        let opts = options(FusionStrategy::HighestWeight, None, None);
        assert_eq!(resolve_strategy(&opts), FusionStrategy::HighestWeight);
    }

    #[test]
    fn judge_agent_falls_back_to_synthesizer() {
        let opts = options(FusionStrategy::Deliberation, Some("synth"), None);
        assert_eq!(judge_agent_id(&opts).as_deref(), Some("synth"));

        let opts = options(FusionStrategy::Deliberation, Some("synth"), Some("judge"));
        assert_eq!(judge_agent_id(&opts).as_deref(), Some("judge"));
    }

    #[test]
    fn select_panel_excludes_judge_and_synthesizer_for_deliberation() {
        let agents = vec![agent("panel-a"), agent("panel-b"), agent("judge"), agent("synth")];
        let panel = select_panel(
            &agents,
            FusionStrategy::Deliberation,
            Some("judge"),
            Some("synth"),
        );
        let ids: Vec<&str> = panel.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids, vec!["panel-a", "panel-b"]);
    }

    #[test]
    fn select_panel_keeps_all_agents_for_other_strategies() {
        let agents = vec![agent("a"), agent("synth")];
        let panel = select_panel(&agents, FusionStrategy::Synthesis, None, Some("synth"));
        assert_eq!(panel.len(), 2);
    }

    #[test]
    fn extract_json_handles_code_fences_and_prose() {
        let fenced = "Here you go:\n```json\n{ \"consensus\": [\"x\"] }\n```\nDone.";
        assert_eq!(extract_json(fenced), Some("{ \"consensus\": [\"x\"] }"));

        let bare = "{\"a\":1}";
        assert_eq!(extract_json(bare), Some("{\"a\":1}"));

        assert_eq!(extract_json("no json here"), None);
    }

    #[test]
    fn extract_json_then_parses_into_analysis() {
        let raw = "```json\n{ \"consensus\": [\"use rust\"], \"blind_spots\": [\"no tests\"] }\n```";
        let json = extract_json(raw).unwrap();
        let analysis: DeliberationAnalysis = serde_json::from_str(json).unwrap();
        assert_eq!(analysis.consensus, vec!["use rust"]);
        assert_eq!(analysis.blind_spots, vec!["no tests"]);
    }

    fn provider(id: &str, capabilities: Vec<ModelCapability>) -> ProviderConfig {
        ProviderConfig {
            id: id.to_string(),
            kind: crate::ProviderKind::OpenAiCompatible,
            model: "m".to_string(),
            base_url: None,
            api_key_ref: None,
            api_key_env: None,
            api_key_file: None,
            api_key: None,
            timeout_secs: None,
            temperature: None,
            max_tokens: None,
            extra_body: None,
            capabilities,
        }
    }

    #[test]
    fn ask_vision_tool_spec_is_built() {
        let spec = tool_spec_for("ask_vision").unwrap();
        assert_eq!(spec.name, "ask_vision");
        assert!(spec.parameters["properties"]["question"].is_object());
        assert_eq!(spec.parameters["required"][0], "question");
    }

    #[test]
    fn unknown_tool_spec_is_none() {
        assert!(tool_spec_for("consult_panel").is_none());
        assert!(tool_spec_for("nope").is_none());
    }

    #[test]
    fn provider_multimodal_detection() {
        let providers = vec![
            provider("vision", vec![ModelCapability::Vision]),
            provider("mm", vec![ModelCapability::MultimodalInput]),
            provider("text", vec![ModelCapability::Thinking]),
            provider("bare", vec![]),
        ];
        assert!(provider_is_multimodal(&providers, "vision"));
        assert!(provider_is_multimodal(&providers, "mm"));
        assert!(!provider_is_multimodal(&providers, "text"));
        assert!(!provider_is_multimodal(&providers, "bare"));
        assert!(!provider_is_multimodal(&providers, "missing"));
    }
}
