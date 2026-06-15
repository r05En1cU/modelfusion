# 快速上手

5 分钟从零跑通一次模型融合。详细配置见 `docs/config-guide.zh-CN.md`。

## 0. 准备

- 安装 Rust 工具链（`rustup`，含 `cargo`）。
- 准备至少一个模型端点：本地的 [Ollama](https://ollama.com)（免 key，最省事）或任意 OpenAI / Anthropic 兼容的云端 API（需 key）。

本地起步可先拉个小模型：

```powershell
ollama pull qwen2.5:7b
```

## 1. 构建

```powershell
cargo build
```

## 2. 第一次调用：直连单个模型

不涉及融合，先确认端点通。

```powershell
cargo run -p modelfusion-cli -- chat `
  --kind openai-compatible `
  --base-url http://localhost:11434/v1 `
  --model qwen2.5:7b `
  --prompt "你好"
```

能看到模型回复就说明链路正常。

## 3. 跑一次融合

新建 `my-fusion.toml`（放哪都行）：

```toml
[[providers]]
id = "local"
kind = "openai-compatible"
base_url = "http://localhost:11434/v1"
model = "qwen2.5:7b"

[[agents]]
id = "panel-a"
provider = "local"
temperature = 0.3

[[agents]]
id = "panel-b"
provider = "local"
temperature = 0.9

[fusion]
strategy = "highest-weight"
```

运行：

```powershell
cargo run -p modelfusion-cli -- run `
  --config my-fusion.toml `
  --prompt "用三句话解释什么是向量数据库"
```

## 4. 升级到 deliberation（多模型评议）

把策略换成三段式：panel 并发生成 → judge 出结构化分析 → synthesizer 写最终答案。直接用现成示例：

```powershell
cargo run -p modelfusion-cli -- run `
  --config examples/deliberation-small-models.toml `
  --prompt "一个小团队的新后端，应该用模块化单体还是微服务？" `
  --format native
```

`--format native` 会输出完整结构，重点看 `analysis` 里的 `consensus` / `contradictions` / `blind_spots` 等五段，以及 `final_answer`。
想要标准接口形态就用 `--format chatcompletion` 或 `--format message`。

> 想接云端模型（DeepSeek / MiniMax / OpenAI / Anthropic），把 provider 的 `base_url`、`model` 换掉，凭证用 `api_key_env` 或集中放进 `secret/`——别把真实 key 写进 `examples/`（会进 git）。详见 `docs/config-guide.zh-CN.md` §2。

## 5. 起本地 HTTP 服务

想被其他程序调用：

```powershell
cargo run -p modelfusion-server -- --config my-fusion.toml --bind 127.0.0.1:8787
```

```powershell
Invoke-RestMethod -Uri http://127.0.0.1:8787/v1/fusion/run -Method Post `
  -ContentType "application/json" `
  -Body '{"prompt":"你好","format":"native"}'
```

## 下一步

- 配置详解：`docs/config-guide.zh-CN.md`
- deliberation 设计：`docs/deliberation-fusion-design.md`
- 本地验证场景 + 调 prompt：`docs/deliberation-validation.md`
- 跑逻辑层单测：`cargo test -p modelfusion-core`
