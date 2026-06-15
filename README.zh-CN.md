# modelfusion

[English](README.md)

一个轻量级本地多模型协作、智能体评估与答案融合主机。

ModelFusion 被设计为围绕 OpenAI-compatible 和 Anthropic-compatible LLM API
构建的 Rust 控制平面。它可以并发调用多个智能体，收集候选答案，并为 CLI
工具、本地服务以及未来的 TypeScript 管理界面产出统一的融合结果。

## 当前形态

```text
Rust Host
  -> OpenAI-compatible / Anthropic-compatible providers
  -> 多智能体工作会话
  -> 轻量评估与融合
  -> CLI 和本地 HTTP API

可选 Python sidecar
  -> 未来的 evaluator worker
  -> 结构化评分 / 信息抽取

TypeScript 管理界面
  -> 未来基于 Rust API 的管理控制台
```

## 工作区

```text
crates/
  modelfusion-core    # provider 适配、智能体会话、融合引擎
  modelfusion-cli     # 命令行运行器
  modelfusion-server  # 面向应用/管理界面的本地 HTTP API
examples/
  local-openai-compatible.toml      # 本地 Ollama panel
  deliberation-small-models.toml    # panel + judge + synthesizer + 工具
docs/
  architecture.md
```

## 文档索引

| 文档 | 内容 |
| --- | --- |
| [快速上手](docs/quickstart.zh-CN.md) | 5 分钟从零跑通一次融合 |
| [配置教程](docs/config-guide.zh-CN.md) | providers / agents / fusion / 凭证 / 多模态 / 工具 全字段说明 |
| [架构](docs/architecture.md) | 整体架构与原则 |
| [Deliberation 设计](docs/deliberation-fusion-design.md) | 结构化评议（共识/分歧/盲点）策略设计 |
| [Deliberation 验证手册](docs/deliberation-validation.md) | 本地验证场景、调 prompt、多模态与工具测试 |
| [工具调用设计](docs/tool-calling-design.zh-CN.md) | synth 持工具（ask_vision）的设计与决策记录 |

流水线一句话：一组模型并行生成 → judge 产出结构化评议 → synthesizer 写最终答案。
有图片输入时，多模态模型先为纯文本 panel 转述（Stage 0）；开启工具后，synthesizer
可按需调用 `ask_vision` 补齐精确细节。

## Provider 支持

第一版 provider 层支持：

- `openai-compatible`
  - OpenAI API
  - Ollama `/v1`
  - LM Studio
  - llama.cpp server
  - vLLM
- `anthropic-compatible`
  - Anthropic API
  - 兼容的本地或代理端点

## 快速开始

直接调用一个 provider：

```powershell
cargo run -p modelfusion-cli -- chat `
  --kind openai-compatible `
  --base-url http://localhost:11434/v1 `
  --model llama3.1:8b `
  --prompt "Give me a concise architecture risk review."
```

运行一个已配置的多智能体融合会话：

```powershell
cargo run -p modelfusion-cli -- run `
  --config examples/local-openai-compatible.toml `
  --prompt "Should this project keep Python as an optional evaluator sidecar?"
```

使用 `secret/` 中的私有 provider 配置和 API key 运行：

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

以 OpenAI ChatCompletion-compatible 结构返回融合结果：

```powershell
cargo run -p modelfusion-cli -- run `
  --config examples/local-openai-compatible.toml `
  --prompt "Summarize the architecture decision." `
  --format chatcompletion
```

启动本地 API 服务：

```powershell
cargo run -p modelfusion-server -- `
  --config examples/local-openai-compatible.toml `
  --bind 127.0.0.1:8787
```

通过统一 API 运行一次融合请求：

```powershell
Invoke-RestMethod `
  -Uri http://127.0.0.1:8787/v1/fusion/run `
  -Method Post `
  -ContentType "application/json" `
  -Body '{"prompt":"Compare Rust and Python for this project architecture."}'
```

请求 Anthropic Message-compatible 融合响应：

```powershell
Invoke-RestMethod `
  -Uri http://127.0.0.1:8787/v1/fusion/run `
  -Method Post `
  -ContentType "application/json" `
  -Body '{"prompt":"Summarize the architecture decision.","format":"message"}'
```

通过 API 调用一个已配置的 provider：

```powershell
Invoke-RestMethod `
  -Uri http://127.0.0.1:8787/v1/providers/local/chat `
  -Method Post `
  -ContentType "application/json" `
  -Body '{"messages":[{"role":"user","content":"Say hello from ModelFusion."}]}'
```

使用 OpenAI Chat Completions-compatible 入口：

```powershell
Invoke-RestMethod `
  -Uri http://127.0.0.1:8787/v1/chat/completions `
  -Method Post `
  -ContentType "application/json" `
  -Body '{"messages":[{"role":"user","content":"Fuse this request."}]}'
```

使用 Anthropic Messages-compatible 入口：

```powershell
Invoke-RestMethod `
  -Uri http://127.0.0.1:8787/v1/messages `
  -Method Post `
  -ContentType "application/json" `
  -Body '{"messages":[{"role":"user","content":"Fuse this request."}]}'
```

## 配置

参考 `examples/local-openai-compatible.toml` 配置本地 OpenAI-compatible 服务。
如果使用托管 API，可以将 `api_key_env` 设置为保存 provider key 的环境变量名，
也可以使用 `api_key_file` 从 `secret/keys/*.key` 读取密钥。

私有配置放在 `secret/` 下：

```text
secret/
  models.toml              # ignored，本地 provider/model/agent 配置
  models.example.toml      # tracked 模板
  keys.toml                # ignored key registry
  keys.example.toml        # tracked key registry 模板
  keys/
    openai.key             # ignored API key
    anthropic.key          # ignored API key
    minimax.key            # ignored API key
    deepseek.key           # ignored API key
```

推荐使用 `api_key_ref` 连接 provider 和 key：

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

`keys_file` 会按 `models.toml` 所在目录解析。key 的 `file` 路径会按
`keys.toml` 所在目录解析。单个 provider 上的旧字段 `api_key_file`、
`api_key_env` 和 `api_key` 仍然可用。

## Fusion 输出格式

融合会话可以返回：

- `native`：完整 `FusionDecision`，包含候选答案、置信度、错误和可选 synthesis。
- `chatcompletion`：OpenAI Chat Completions-compatible 响应结构。
- `message`：Anthropic Messages-compatible 响应结构。

标准兼容格式会把最终答案放在 provider 常规 assistant message 字段中；ModelFusion 自有追踪信息保留在 `native` 格式。
