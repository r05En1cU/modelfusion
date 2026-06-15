# ModelFusion 配置教程

一份配置文件描述：**有哪些 provider（模型端点）→ 哪些 agent（带角色/提示词的调用单元）→ 用什么 fusion 策略融合**。凭证可内联，也可集中放进 `secret/`。

配置文件整体是一个 TOML，由四块组成（顺序随意）：

```toml
[secrets]      # 可选：指向 key 注册表
[[providers]]  # 一个或多个：模型端点
[[agents]]     # 一个或多个：调用单元
[fusion]       # 可选：融合策略
```

最小可跑配置（本地 Ollama，无需 key）：

```toml
[[providers]]
id = "local"
kind = "openai-compatible"
base_url = "http://localhost:11434/v1"
model = "qwen2.5:7b"

[[agents]]
id = "worker"
provider = "local"

[fusion]
strategy = "highest-weight"
```

```powershell
cargo run -p modelfusion-cli -- run --config 上面这个.toml --prompt "你好"
```

---

## 1. providers（模型端点）

每个 `[[providers]]` 是一个可调用的模型端点。

| 字段 | 必填 | 说明 |
| --- | --- | --- |
| `id` | ✓ | 唯一标识，供 agent 用 `provider = "<id>"` 引用 |
| `kind` | ✓ | `openai-compatible` 或 `anthropic-compatible` |
| `model` | ✓ | 模型名（如 `gpt-4o-mini`、`claude-3-5-haiku-latest`） |
| `base_url` | | 端点地址；省略则用默认（见下） |
| `timeout_secs` | | 请求超时，默认 `120` |
| `temperature` | | 默认采样温度（可被 agent 覆盖） |
| `max_tokens` | | 默认最大生成 token（可被 agent 覆盖） |
| `extra_body` | | 透传给底层 API 的额外字段（见 §4） |
| `capabilities` | | 能力标签（见下，目前仅元数据） |
| `api_key` / `api_key_file` / `api_key_env` / `api_key_ref` | | 凭证，见 §2 |

`base_url` 默认值与拼接规则：

- `openai-compatible` 默认 `https://api.openai.com/v1`，请求打到 `{base_url}/chat/completions`。所以 **base_url 应写到 `/v1` 为止**。
- `anthropic-compatible` 默认 `https://api.anthropic.com`，请求打到 `{base_url}/v1/messages`。所以 **base_url 写到域名根**即可，别带 `/v1`。

`capabilities` 取值：`thinking`、`multimodal-input`、`vision`、`tool-use`。**注意：一期里这些只是元数据标记，融合逻辑还不消费它们**；多模态预同步（会真正读 `multimodal-input` / `vision`）是二期内容。

---

## 2. 凭证管理

### 方式 A：直接写在 provider 上

三选一，优先级从高到低：`api_key`（内联明文）> `api_key_file`（从文件读）> `api_key_env`（从环境变量读）。

```toml
[[providers]]
id = "openai"
kind = "openai-compatible"
model = "gpt-4o-mini"
api_key_env = "OPENAI_API_KEY"      # 推荐：走环境变量
# api_key_file = "secret/keys/openai.key"
# api_key = "sk-..."                 # 不推荐明文
```

兜底：若以上都没配，`openai-compatible` 会尝试读环境变量 `OPENAI_API_KEY`、`anthropic-compatible` 读 `ANTHROPIC_API_KEY`。key 读出来会自动 `trim`，空值视为无 key。

### 方式 B：集中式 key 注册表（推荐多 provider 时用）

provider 只写一个 `api_key_ref`，真正的凭证集中在另一个文件里，便于 git 忽略。

`secret/models.toml`：

```toml
[secrets]
keys_file = "keys.toml"          # 相对 models.toml 所在目录解析

[[providers]]
id = "openai-main"
kind = "openai-compatible"
base_url = "https://api.openai.com/v1"
model = "gpt-4o-mini"
api_key_ref = "openai-primary"   # 指向 keys.toml 里的某个 id
```

`secret/keys.toml`：

```toml
[[keys]]
id = "openai-primary"
provider = "openai"              # 仅作标注，可省
file = "keys/openai.key"         # 相对 keys.toml 所在目录解析
# 也可用 env = "OPENAI_API_KEY" 或 value = "sk-..."
```

注册表里每条 key 用 `file` / `env` / `value`（分别等价于 provider 的 `api_key_file` / `api_key_env` / `api_key`）。加载时按 `api_key_ref` 把对应凭证合并进 provider——**仅在 provider 自己没显式设同名字段时才合并**，所以 provider 上的直配会覆盖注册表。

### 路径解析规则（容易踩）

- `secrets.keys_file`、provider 的 `api_key_file`：相对路径按 **models.toml 所在目录** 解析。
- keys.toml 里 key 的 `file`：相对路径按 **keys.toml 所在目录** 解析。

所以推荐目录结构：

```text
secret/
  models.toml
  keys.toml
  keys/
    openai.key      # 文件内容就是裸 key，一行
    anthropic.key
```

`secret/` 已在 `.gitignore` 里；仓库只跟踪 `*.example.toml` 模板。复制模板起步：

```powershell
Copy-Item secret/models.example.toml secret/models.toml
Copy-Item secret/keys.example.toml   secret/keys.toml
# 然后把真实 key 写进 secret/keys/*.key
```

---

## 3. agents（调用单元）

每个 `[[agents]]` 绑定一个 provider，加上角色与提示词。同一个 provider 可被多个 agent 复用（如不同温度/不同 system_prompt）。

| 字段 | 必填 | 说明 |
| --- | --- | --- |
| `id` | ✓ | 唯一标识；deliberation 里 `judge_agent`/`synthesizer_agent` 用它引用 |
| `provider` | ✓ | 引用某个 provider 的 `id` |
| `role` | | 角色标签（`worker`/`judge`/`fusion`…），仅元数据 |
| `system_prompt` | | 该 agent 的系统提示词 |
| `weight` | | 权重，默认 `1.0`；影响 `highest-weight` 选择与 `confidence` |
| `temperature` | | 覆盖 provider 的同名值 |
| `max_tokens` | | 覆盖 provider 的同名值 |
| `extra_body` | | 与 provider 的 `extra_body` 合并，**同名键以 agent 为准** |

覆盖关系小结：`temperature` / `max_tokens` 取 agent 优先、否则 provider；`extra_body` 是先铺 provider 的、再用 agent 的覆盖同名键。

---

## 4. extra_body：透传底层 API 参数

`extra_body` 里的键会原样并进发给模型的请求体，用来开启各家私有参数。例如开思考/推理：

```toml
[[providers]]
id = "deepseek"
kind = "openai-compatible"
base_url = "https://api.deepseek.com"
model = "deepseek-reasoner"
extra_body = { reasoning_effort = "high", thinking = { type = "enabled" } }

# deliberation 的 judge 想强制 JSON 输出：
[[agents]]
id = "judge"
provider = "deepseek"
extra_body = { response_format = { type = "json_object" } }
```

后端不认识的字段一般会被忽略，所以加了也不会报错；judge 即使没拿到 JSON，`extract_json` 也会从代码块/前后缀里兜底抽取。

---

## 5. fusion（融合策略）

```toml
[fusion]
strategy = "..."              # highest-weight | synthesis | deliberation
synthesizer_agent = "..."     # synthesis / deliberation 需要
judge_agent = "..."           # deliberation 可选；省略则复用 synthesizer
```

### 三种策略

**highest-weight** —— 并发跑全部 agent，按 `weight` 选最优候选直接当答案。最省、最快。

```toml
[fusion]
strategy = "highest-weight"
```

**synthesis** —— 并发跑全部 agent，再由一个合成 agent 把候选揉成最终答案。

```toml
[fusion]
strategy = "synthesis"
synthesizer_agent = "synth"
```

> 兼容行为：即使 `strategy` 写成 `highest-weight`，只要配了 `synthesizer_agent`，也会被提升为 synthesis。

**deliberation** —— 三段式：panel 并发生成 → judge 出结构化分析（共识/分歧/盲点…）→ synthesizer 基于分析写最终答案。质量最高、调用次数最多。

```toml
[fusion]
strategy = "deliberation"
judge_agent = "judge"
synthesizer_agent = "synth"
```

deliberation 的关键约定：

- panel = 除 `judge_agent` 和 `synthesizer_agent` 之外的所有 agent。**所以 judge/synth 要单独定义成 agent，且 panel 至少留一个**，否则报错。
- 不配 `judge_agent` 时，judge 自动复用 `synthesizer_agent`（一个 agent 既评议又合成）。
- 降级：judge 失败 → 无分析直接合成；synthesizer 失败 → 退回最高权重候选；panel 全失败 → 整体报错。降级都会记进结果的 `errors`。

完整可跑示例见 `examples/deliberation-small-models.toml`，验证场景见 `docs/deliberation-validation.md`。

---

## 6. 常见 provider 接入片段

```toml
# OpenAI
[[providers]]
id = "openai"
kind = "openai-compatible"
base_url = "https://api.openai.com/v1"
model = "gpt-4o-mini"
api_key_env = "OPENAI_API_KEY"

# Anthropic（base_url 到域名根，别带 /v1）
[[providers]]
id = "anthropic"
kind = "anthropic-compatible"
base_url = "https://api.anthropic.com"
model = "claude-3-5-haiku-latest"
api_key_env = "ANTHROPIC_API_KEY"

# DeepSeek（OpenAI 兼容）
[[providers]]
id = "deepseek"
kind = "openai-compatible"
base_url = "https://api.deepseek.com"
model = "deepseek-chat"
api_key_env = "DEEPSEEK_API_KEY"

# MiniMax（Anthropic 兼容入口）
[[providers]]
id = "minimax"
kind = "anthropic-compatible"
base_url = "https://api.minimaxi.com/anthropic"
model = "MiniMax-M3"
api_key_ref = "minimax-anthropic-primary"

# 本地：Ollama / LM Studio / vLLM / llama.cpp（都走 OpenAI 兼容，通常无需 key）
[[providers]]
id = "ollama"
kind = "openai-compatible"
base_url = "http://localhost:11434/v1"   # LM Studio 默认 1234，vLLM 默认 8000
model = "llama3.1:8b"
```

---

## 7. 运行

```powershell
# 直接调单个 provider（不融合）
cargo run -p modelfusion-cli -- chat --kind openai-compatible `
  --base-url http://localhost:11434/v1 --model llama3.1:8b --prompt "hi"

# 跑配置好的融合会话
cargo run -p modelfusion-cli -- run --config secret/models.toml --prompt "..." --format native

# 起本地 HTTP 服务
cargo run -p modelfusion-server -- --config secret/models.toml --bind 127.0.0.1:8787
```

`--format` 可选 `native`（完整结构，含 deliberation 的 `analysis`）/ `chatcompletion`（OpenAI 形）/ `message`（Anthropic 形）。

`run` 还支持 `--log <文件>`：把每次运行的完整 native 决策（带 `ts_unix` 时间戳和 config 路径）作为一行 JSON **追加**写入该文件（JSONL 审计日志），便于事后回看 panel/judge/synth/工具调用全过程。例如 `--log runs.jsonl`，之后 `Get-Content runs.jsonl` 逐行就是一次次运行记录。

传图片用 `--image`（可重复），`chat` 和 `run` 都支持：

```powershell
# 直接把图发给单个多模态模型
cargo run -p modelfusion-cli -- chat --kind openai-compatible `
  --base-url https://api.minimaxi.com/v1 --model MiniMax-M3 --api-key <key> `
  --image chart.png --prompt "描述这张图"

# 融合会话带图（触发 Stage 0 多模态路由）
cargo run -p modelfusion-cli -- run --config secret/models.toml `
  --prompt "分析这张图" --image chart.png --format native
```

---

## 8. 多模态输入（图片）

### capabilities 必须标在 provider 上

能力判定读的是 **provider** 的 `capabilities`，不是 agent 的。能吃图片的端点要标 `multimodal-input` 或 `vision`：

```toml
[[providers]]
id = "MiniMax"
kind = "openai-compatible"
base_url = "https://api.minimaxi.com/v1"
model = "MiniMax-M3"
api_key = "..."
capabilities = ["multimodal-input"]   # ← 必须在 provider 块，写在 agent 上会被静默忽略
```

`AgentConfig` 没有 `capabilities` 字段，写上去 serde 会默默丢弃（不报错），导致该模型被当纯文本——图片就传不进去。

### Stage 0 转述路由怎么工作

带图片跑 `run`（即 `run_with_images`）时：

1. 若 panel 里**存在纯文本模型**，先用一个多模态模型把图片转述成文本（只转一次）。转述后端选取顺序：`fusion.transcriber_agent` 指定的 agent → 第一个 provider 多模态的 agent → `fusion.tools.vision_provider` → 任一标了多模态的 provider（后两者无需对应 agent）。
2. 多模态 agent 直接收到原图；纯文本 agent 收到 `prompt + [Image transcription] + 转述文本`。
3. 若 panel 全是多模态模型，跳过转述，各自直接收图。
4. 转述失败（如没有任何多模态 provider）会降级为纯文本并把错误记进 `errors[]`——所以带图跑完务必检查 `errors[]` 是否为空。

可选显式指定转述模型：

```toml
[fusion]
strategy = "deliberation"
judge_agent = "judge"
synthesizer_agent = "synth"
transcriber_agent = "panel-a"   # 省略则自动挑第一个多模态 agent
```

### 图片来源

`--image` 接受本地文件（PNG/JPEG/GIF/WebP），CLI 会编码成 `data:` URL。底层也支持 http(s) 图片 URL。OpenAI 兼容端点收 `image_url`，Anthropic 兼容端点会自动转成它家的 `image` 块（`data:` → base64 source）。

### 思考内容（thinking）

部分 OpenAI 兼容模型（如 MiniMax-M3）把推理内联成 `<think>...</think>`，DeepSeek 等用独立 `reasoning_content` 字段。两者都会被自动剥离：正文进 `content`，思考进 `thinking`（仅出现在 `native` 输出，供审计）。思考**不会**喂给 judge 或 synthesizer，行为与不输出 thinking 的 Claude 类 API 保持一致。

### synthesizer 工具调用（ask_vision）

deliberation 下可以给最终的 synthesizer 开内部工具：转述信息不够时，synth 自己调 `ask_vision(question)` 向多模态模型追问具体细节，再写最终答案。默认不开（`enabled` 为空时 synth 行为与以前一致）。

```toml
[fusion]
strategy = "deliberation"
judge_agent = "judge"
synthesizer_agent = "synth"

[fusion.tools]
enabled = ["ask_vision"]     # 目前仅 ask_vision；consult_panel/web_* 是后续
max_tool_turns = 2           # 单次合成内工具调用轮数上限，默认 2
vision_provider = "MiniMax"  # ask_vision 路由目标；省略则自动挑多模态 provider
```

仅当**有图片输入**且 `enabled` 非空时才进入工具循环；否则 synth 仍是一次性调用。轮数耗尽仍在调工具时，会强制一次"无工具最终答案"，并把原因（上游信息不足 / 工具调用失败）记进 `native` 输出的 `errors[]` 供诊断。`ask_vision` 要求至少有一个多模态 provider（`vision_provider` 指定或自动挑选）。

每次工具调用都会记进 `native` 输出的 `tool_invocations[]`（`{tool, arguments, ok, output}`，为空则不输出），用来确认 synth 到底有没有调、调了什么、成没成。若 panel 里已有多模态模型直接看图，synth 往往无需追问，`tool_invocations` 会是空的——想触发 `ask_vision`，让 panel 全是文本模型、MiniMax 只作 `vision_provider`。

---

## 9. 易踩清单

- `openai-compatible` 的 `base_url` 写到 `/v1`；`anthropic-compatible` 写到域名根。
- key 文件里就放**裸 key 一行**，会自动 trim。
- `keys_file` 与 provider 的 `api_key_file` 相对 models.toml 解析；keys.toml 内的 `file` 相对 keys.toml 解析。
- deliberation 必须把 judge/synth 单独建成 agent，且 panel 至少剩一个。
- **多模态 `capabilities` 要标在 provider 块，不是 agent**——写错位置会被静默忽略，图片传不进去。
- 带图跑完先看 `native` 的 `errors[]`：有 transcriber 错误说明没有可用的多模态 provider。
- provider 上的直配凭证会覆盖注册表里 `api_key_ref` 带来的值。
