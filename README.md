# modelfusion

[简体中文](README.zh-CN.md)

A lightweight local host for multi-model collaboration, agent evaluation, and answer fusion.

ModelFusion is designed as a Rust control plane around OpenAI-compatible and
Anthropic-compatible LLM APIs. It can call multiple agents concurrently, collect
their candidate answers, and produce a unified fusion result for CLI tools,
local services, and a future TypeScript admin UI.

## Current Shape

```text
Rust Host
  -> OpenAI-compatible / Anthropic-compatible providers
  -> multi-agent work sessions
  -> lightweight evaluation and fusion
  -> CLI and local HTTP API

Optional Python sidecar
  -> future evaluator worker
  -> structured scoring / extraction

TypeScript admin UI
  -> future management console over the Rust API
```

## Workspace

```text
crates/
  modelfusion-core    # provider adapters, agent sessions, fusion engine
  modelfusion-cli     # command line runner
  modelfusion-server  # local HTTP API for apps/admin UI
examples/
  local-openai-compatible.toml      # local Ollama panel
  deliberation-small-models.toml    # panel + judge + synthesizer + tools
docs/
  architecture.md
```

## Documentation

| Doc | What it covers |
| --- | --- |
| [Quick start (中文)](docs/quickstart.zh-CN.md) | 5 分钟从零跑通一次融合 |
| [Configuration guide (中文)](docs/config-guide.zh-CN.md) | providers / agents / fusion / 凭证 / 多模态 / 工具 全字段说明 |
| [Architecture](docs/architecture.md) | 整体架构与原则 |
| [Deliberation design](docs/deliberation-fusion-design.md) | 结构化评议（consensus/contradictions/blind_spots）策略设计 |
| [Deliberation validation](docs/deliberation-validation.md) | 本地验证场景、调 prompt 指南、多模态与工具测试 |
| [Tool-calling design (中文)](docs/tool-calling-design.zh-CN.md) | synth 持工具（ask_vision）的设计与决策记录 |

Pipeline overview: a panel of models generates in parallel, a judge produces a
structured deliberation, and a synthesizer writes the final answer. With image
input, a multimodal model transcribes for text-only panels (Stage 0); with tools
enabled, the synthesizer can call `ask_vision` to fill precise gaps on demand.

## Provider Support

The first provider layer supports:

- `openai-compatible`
  - OpenAI API
  - Ollama `/v1`
  - LM Studio
  - llama.cpp server
  - vLLM
- `anthropic-compatible`
  - Anthropic API
  - compatible local/proxy endpoints

## Quick Start

Call one provider directly:

```powershell
cargo run -p modelfusion-cli -- chat `
  --kind openai-compatible `
  --base-url http://localhost:11434/v1 `
  --model llama3.1:8b `
  --prompt "Give me a concise architecture risk review."
```

Run a configured multi-agent fusion session:

```powershell
cargo run -p modelfusion-cli -- run `
  --config examples/local-openai-compatible.toml `
  --prompt "Should this project keep Python as an optional evaluator sidecar?"
```

Run with private providers and API keys from `secret/`:

```powershell
Copy-Item secret/models.example.toml secret/models.toml
Copy-Item secret/keys.example.toml secret/keys.toml
Copy-Item secret/keys/openai.key.example secret/keys/openai.key
Copy-Item secret/keys/anthropic.key.example secret/keys/anthropic.key
Copy-Item secret/keys/minimax.key.example secret/keys/minimax.key
Copy-Item secret/keys/deepseek.key.example secret/keys/deepseek.key

cargo run -p modelfusion-cli -- run `
  --config secret/models.toml `
  --prompt "Compare the configured models."
```

Return the fusion result in an OpenAI ChatCompletion-compatible shape:

```powershell
cargo run -p modelfusion-cli -- run `
  --config examples/local-openai-compatible.toml `
  --prompt "Summarize the architecture decision." `
  --format chatcompletion
```

Start the local API server:

```powershell
cargo run -p modelfusion-server -- `
  --config examples/local-openai-compatible.toml `
  --bind 127.0.0.1:8787
```

Run a fusion request through the unified API:

```powershell
Invoke-RestMethod `
  -Uri http://127.0.0.1:8787/v1/fusion/run `
  -Method Post `
  -ContentType "application/json" `
  -Body '{"prompt":"Compare Rust and Python for this project architecture."}'
```

Request an Anthropic Message-compatible fusion response:

```powershell
Invoke-RestMethod `
  -Uri http://127.0.0.1:8787/v1/fusion/run `
  -Method Post `
  -ContentType "application/json" `
  -Body '{"prompt":"Summarize the architecture decision.","format":"message"}'
```

Call a configured provider through the API:

```powershell
Invoke-RestMethod `
  -Uri http://127.0.0.1:8787/v1/providers/local/chat `
  -Method Post `
  -ContentType "application/json" `
  -Body '{"messages":[{"role":"user","content":"Say hello from ModelFusion."}]}'
```

Use OpenAI Chat Completions-compatible entrypoint:

```powershell
Invoke-RestMethod `
  -Uri http://127.0.0.1:8787/v1/chat/completions `
  -Method Post `
  -ContentType "application/json" `
  -Body '{"messages":[{"role":"user","content":"Fuse this request."}]}'
```

Use Anthropic Messages-compatible entrypoint:

```powershell
Invoke-RestMethod `
  -Uri http://127.0.0.1:8787/v1/messages `
  -Method Post `
  -ContentType "application/json" `
  -Body '{"messages":[{"role":"user","content":"Fuse this request."}]}'
```

## Configuration

See `examples/local-openai-compatible.toml` for a local OpenAI-compatible setup.
For hosted APIs, set `api_key_env` to the environment variable that contains the
provider key, or use `api_key_file` to read the key from `secret/keys/*.key`.

Private configuration lives under `secret/`:

```text
secret/
  models.toml              # ignored, local provider/model/agent config
  models.example.toml      # tracked template
  keys.toml                # ignored key registry
  keys.example.toml        # tracked key registry template
  keys/
    openai.key             # ignored API key
    anthropic.key          # ignored API key
    minimax.key            # ignored API key
    deepseek.key           # ignored API key
```

Recommended provider wiring uses `api_key_ref`:

```toml
[secrets]
keys_file = "keys.toml"

[[providers]]
id = "openai-fast"
kind = "openai-compatible"
model = "gpt-4o-mini"
api_key_ref = "openai-primary"
```

```toml
[[keys]]
id = "openai-primary"
provider = "openai"
file = "keys/openai.key"

[[keys]]
id = "minimax-anthropic-primary"
provider = "minimax"
file = "keys/minimax.key"

[[keys]]
id = "deepseek-primary"
provider = "deepseek"
file = "keys/deepseek.key"
```

`keys_file` is resolved relative to `models.toml`. Key `file` paths are resolved
relative to `keys.toml`. Legacy `api_key_file`, `api_key_env`, and `api_key`
still work on individual providers.

## Fusion Output Formats

Fusion sessions can return:

- `native`: full `FusionDecision` with candidates, confidence, errors, and optional synthesis.
- `chatcompletion`: OpenAI Chat Completions-compatible response shape.
- `message`: Anthropic Messages-compatible response shape.

The standard-compatible formats keep the final answer in the provider's normal
assistant message location. ModelFusion-specific trace data stays in `native`.
