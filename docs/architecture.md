 # Architecture

ModelFusion is a lightweight local decision host. Rust owns orchestration,
provider access, timeouts, retries, fusion, and the unified API. Python can be
added later as an optional evaluator sidecar, but it should not become the
system of record for sessions or final decisions.

## Principles

- Keep the core small and auditable.
- Treat OpenAI/Anthropic-compatible APIs as provider boundaries.
- Run agents concurrently where possible.
- Keep final fusion and session state in Rust.
- Prefer JSON/TOML protocols over shared in-process state.
- Expose one Rust API for CLI, admin UI, and external tools.
- Keep local secrets and private model wiring under `secret/`.

## Components

```text
modelfusion-core
  provider       OpenAI-compatible and Anthropic-compatible clients
  fusion         multi-agent session runner and final answer selection
  types          shared request/response/config structures

modelfusion-cli
  chat           direct provider call
  run            configured multi-agent session

modelfusion-server
  /health
  /v1/fusion/run
  /v1/chat/completions
  /v1/messages
  /v1/providers/:provider_id/chat
```

## Secret Directory

`secret/` is the local-only place for sensitive configuration:

```text
secret/
  models.toml
  keys.toml
  keys/
    openai.key
    anthropic.key
    minimax.key
    deepseek.key
```

Only templates are tracked. Real API keys and private model wiring are ignored.
Provider config should reference `api_key_ref`; the key registry maps that id to
`file`, `env`, or inline `value`. `keys_file` is resolved from `models.toml`, and
key files are resolved from `keys.toml`.

## Fusion Flow

```text
Task prompt
  -> configured agents run concurrently
  -> each agent calls its provider
  -> candidate answers are collected
  -> highest-weight answer is selected, or a synthesizer agent is called
  -> FusionDecision is returned as native, ChatCompletion, or Message JSON
```

## Fusion Output Formats

`/v1/fusion/run` accepts `format`:

- `native`: full `FusionDecision` for audit and admin UI use.
- `chatcompletion`: OpenAI Chat Completions-compatible wrapper.
- `message`: Anthropic Messages-compatible wrapper.

The CLI exposes the same option through `modelfusion run --format`.

`openai` and `anthropic` are accepted as backward-compatible aliases, but the
protocol object names are preferred for new callers. Standard-compatible formats
do not include ModelFusion-specific trace fields; those stay in `native`.

The server also exposes compatibility entrypoints:

- `/v1/chat/completions`: accepts OpenAI-style chat messages and returns a ChatCompletion object.
- `/v1/messages`: accepts Anthropic-style messages and returns a Message object.

Reference shapes:

- OpenAI ChatCompletion: `id`, `object = chat.completion`, `created`, `model`, `choices`, `usage`.
- Anthropic Message: `id`, `type = message`, `role`, `content`, `model`, `stop_reason`, `stop_sequence`, `usage`.

Official references:

- OpenAI API Reference: https://platform.openai.com/docs/api-reference/chat/object
- Anthropic Messages API: https://docs.anthropic.com/en/api/messages

## Near-Term Roadmap

1. Add retry and per-provider concurrency limits.
2. Add JSONL audit logs for every session.
3. Add structured evaluator reports.
4. Add Python sidecar over stdio JSONL.
5. Generate TypeScript API types from the Rust server schema.
