# 设计方案：Deliberation 融合策略（对齐 OpenRouter Fusion）

> 状态：草案 / 待评审
> 范围：`modelfusion-core`（含 `types.rs`、`fusion.rs`、config），向后兼容现有 CLI 与 server。

## 1. 背景与目标

OpenRouter 的 `openrouter:fusion` 把"多模型协作"拆成三段：一组 **analysis 模型**并行生成 → 一个 **judge 模型**产出*结构化分析 JSON*（而非直接答案）→ 调用方/synthesis 模型基于这份分析写最终答案。其核心价值在于：judge 不直接覆写答案，而是先把多个回答的**共识、分歧、覆盖差异、独到见解、盲点**显式拆出来，最终合成时就有了可审计的中间产物，也是论文里"低成本小模型组合打赢单个强模型"的关键机制。

本项目目标：在不破坏现有 `highest-weight` / `synthesis` 两种策略的前提下，新增一个 **`deliberation`** 策略，复刻这条三段式流水线，并让 judge 输出**对齐 OpenRouter 的五段式 schema**。

## 2. 与现有架构的差异（Gap 分析）

现状（`fusion.rs::run`）：

```text
prompt -> agents 并发 -> candidates 收集
       -> 若 strategy=synthesis: synthesizer agent 直接把 candidates 揉成最终答案
       -> 否则: 按 weight 选最优 candidate
```

现有 `synthesis` 已经做了"多生成 + 一个合成模型"，但缺的正是中间那层**结构化评议**：`synthesis_prompt()` 只是把候选答案拼进一个 prompt 让合成模型自由发挥，没有强制产出可机读的 consensus/contradictions/blind_spots，也无法单独审计 judge 的判断。

差异点：

| 维度 | 现有 synthesis | 目标 deliberation |
| --- | --- | --- |
| 中间产物 | 无（直接出答案） | 结构化 `analysis` JSON |
| judge 角色 | 合成即 judge，二合一 | judge（出分析）与 synthesizer（出答案）可拆分 |
| 可审计性 | 仅 `synthesis.content` | `analysis` 五段式 + 原始 `responses` |
| 失败降级 | 合成失败即整体失败 | judge 失败可降级为无分析合成 |

## 3. 总体设计：三阶段流水线

```text
Stage 0  多模态预同步（仅当输入含图片且存在纯文本 panel 模型时触发；详见第 12 节）
  多模态 agent 对图片做一轮转述 -> 文本描述注入后续纯文本模型的 context

Stage 1  Panel 生成
  configured analysis agents 并发 -> CandidateAnswer[]（复用现有 run_agent）

Stage 2  Judge 评议
  judge agent 接收 (原始 prompt + 所有 candidate.content)
  -> 强约束输出 JSON -> 解析为 DeliberationAnalysis
  -> 解析失败/judge 报错 -> analysis = None（降级，记 error）

Stage 3  Synthesis 合成
  synthesizer agent 接收 (原始 prompt + candidates + analysis)
  -> 写最终答案 final_answer
  -> synthesizer 失败时降级为 best_candidate（按 weight 选最优候选）
```

判定与现有保持一致的工程约束：所有 stage 复用 `ProviderClient` 与 `run_agent`，并发用 `join_all`；Stage 2/3 串行（依赖前一阶段产物）。判分 panel 全失败时沿用现有 `AllAgentsFailed`。

`judge` 与 `synthesizer` **默认是同一个 agent**（对应 OpenRouter "model 默认 = 外层 model" 的 second-opinion 行为）：不配 `judge_agent` 时，judge 自动复用 `synthesizer_agent`。也可配成两个不同 agent（强模型当 judge、便宜模型当 synthesizer，或反之）。

## 4. 类型改动（`types.rs`）

### 4.1 新增结构化分析 schema（对齐 OpenRouter）

```rust
/// Judge 阶段产出的结构化评议，字段对齐 OpenRouter Fusion tool result。
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct DeliberationAnalysis {
    /// 多数/全部模型一致的要点。
    #[serde(default)]
    pub consensus: Vec<String>,
    /// 模型间的分歧，及各方立场。
    #[serde(default)]
    pub contradictions: Vec<Contradiction>,
    /// 仅部分模型覆盖到的点。
    #[serde(default)]
    pub partial_coverage: Vec<PartialCoverage>,
    /// 单个模型提出的独到见解。
    #[serde(default)]
    pub unique_insights: Vec<UniqueInsight>,
    /// 所有模型都遗漏的盲点。
    #[serde(default)]
    pub blind_spots: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Contradiction {
    pub topic: String,
    pub stances: Vec<Stance>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Stance {
    pub model: String,   // 用 agent_id 或 model 标识来源
    pub stance: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct PartialCoverage {
    pub models: Vec<String>,
    pub point: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct UniqueInsight {
    pub model: String,
    pub insight: String,
}
```

> 对照 OpenRouter 的 `tool result schema`：`consensus: string[]`、`contradictions: {topic, stances:[{model,stance}]}[]`、`partial_coverage: {models, point}[]`、`unique_insights: {model, insight}[]`、`blind_spots: string[]`。逐字段对齐，便于将来直接互通。

所有字段 `#[serde(default)]`，judge 漏给某段时退化为空数组而非解析失败——这对小参数模型的容错很重要。

### 4.2 扩展 `FusionStrategy`

```rust
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum FusionStrategy {
    #[default]
    HighestWeight,
    Synthesis,
    Deliberation,   // 新增
}
```

### 4.3 扩展 `FusionOptions`

```rust
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct FusionOptions {
    #[serde(default)]
    pub strategy: FusionStrategy,
    pub synthesizer_agent: Option<String>,
    /// deliberation 策略下的 judge agent；省略时回退为 synthesizer_agent。
    pub judge_agent: Option<String>,
}
```

`Default` 同步加 `judge_agent: None`。

### 4.4 扩展 `FusionDecision`

在结尾加一个可选字段，保持 `native` 输出向后兼容：

```rust
pub struct FusionDecision {
    pub task: String,
    pub strategy: FusionStrategy,
    pub final_answer: String,
    pub confidence: f32,
    pub candidates: Vec<CandidateAnswer>,
    pub synthesis: Option<CandidateAnswer>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub analysis: Option<DeliberationAnalysis>,   // 新增
    pub errors: Vec<AgentError>,
}
```

> `analysis` 仅在 `native` 格式里序列化；`chatcompletion` / `message` 格式不变（它们只放 `final_answer`，符合现有"标准格式不带 ModelFusion trace 字段"的约定）。注意：现有代码里到处用结构体字面量构造 `FusionDecision`（含测试），新增字段后这些地方都要补 `analysis: None`。

## 5. 流程改动（`fusion.rs`）

`run()` 里在收集完 candidates、判定 strategy 之后增加分支：

```rust
let (final_answer, synthesis, analysis) = match strategy {
    FusionStrategy::Deliberation => {
        // Stage 2: judge 出结构化分析（失败则降级 None 并记 error）
        let analysis = match self.deliberate(&prompt, &candidates).await {
            Ok(a) => Some(a),
            Err(e) => { errors.push(AgentError { agent_id: "judge".into(),
                                                 message: format_error_chain(&e) }); None }
        };
        // Stage 3: synthesizer 基于 analysis 写最终答案
        let synthesized = self.synthesize_with_analysis(&prompt, &candidates, analysis.as_ref()).await?;
        let answer = synthesized.content.clone();
        (answer, Some(synthesized), analysis)
    }
    FusionStrategy::Synthesis => { /* 现有逻辑，analysis = None */ }
    FusionStrategy::HighestWeight => { /* 现有逻辑，analysis = None */ }
};
```

新增两个方法（与现有 `synthesize()` 同构，复用 agent 查找 + `run_agent`）：

- `deliberate(prompt, candidates) -> Result<DeliberationAnalysis>`：取 `judge_agent`（回退 `synthesizer_agent`），用 `judge_prompt()` 调模型，对返回文本做 **JSON 抽取 + `serde_json::from_str` 解析**。
- `synthesize_with_analysis(prompt, candidates, analysis)`：在现有 `synthesis_prompt()` 基础上，若 `analysis` 存在则把五段式摘要拼进 prompt。

`should_synthesize()` 与 `best_candidate()` / `confidence()` 不变。

### 5.1 JSON 解析的健壮性

小参数模型常在 JSON 外包裹 ` ```json ` 代码块或前后多余文字。`deliberate()` 解析前先做提取：截取第一个 `{` 到最后一个 `}`，再 `from_str`。解析失败不抛到顶层，按降级处理（`analysis = None`）。若 provider 支持，可在 judge agent 的 `extra_body` 里设 `response_format = { type = "json_object" }`（OpenAI 兼容）来提升成功率——这点复用现有 `extra_body` 透传，无需新字段。

## 6. Prompt 设计（judge 阶段）

judge 的 system/user prompt 需要：(a) 给出原始任务，(b) 列出每个 candidate（标 `agent_id`/`model` 作为 `stance.model` 的来源标识），(c) 强约束只输出指定 schema 的 JSON。草稿：

```text
You are a deliberation judge. You are given an original task and several
candidate answers from different models. Do NOT answer the task yourself.
Output ONLY a JSON object with exactly these keys:
  consensus: string[]
  contradictions: [{ "topic": string, "stances": [{ "model": string, "stance": string }] }]
  partial_coverage: [{ "models": string[], "point": string }]
  unique_insights: [{ "model": string, "insight": string }]
  blind_spots: string[]
Use the given model identifiers verbatim. No prose outside the JSON.

Original task:
<prompt>

Candidate answers:
--- model: <agent_id>
<content>
...
```

## 7. 输出格式与降级

- `native`：完整 `FusionDecision`，含 `analysis`、`candidates`、`synthesis`、`errors`——审计与 admin UI 用。
- `chatcompletion` / `message`：只放 `final_answer`，与现状完全一致（`to_chat_completion_value` / `to_message_value` 无需改）。
- 降级链：judge 失败 → 无分析直接合成；**synthesizer 失败 → 降级为 `best_candidate`**（复用现有 `best_candidate()` 按 weight 选最优候选作为 `final_answer`，并把 synthesizer 错误记入 `errors`，`synthesis = None`）；panel 全失败 → `AllAgentsFailed`。OpenRouter 对应的是 `status: "error"` 后调用方自行兜底，我们用 `errors` 数组 + `analysis: None` / `synthesis: None` 表达。

## 8. 小模型 Panel 配置示例

新增 `examples/deliberation-small-models.toml`（示意，provider 用本地/便宜模型）：

```toml
[[providers]]
id = "ollama"
kind = "openai-compatible"
base_url = "http://localhost:11434/v1"
model = "qwen2.5:7b"

[[providers]]
id = "deepseek"
kind = "openai-compatible"
base_url = "https://api.deepseek.com/v1"
model = "deepseek-chat"
api_key_ref = "deepseek-primary"

# Panel：三个小模型并行生成
[[agents]]
id = "panel-a"
provider = "ollama"
role = "worker"
[[agents]]
id = "panel-b"
provider = "deepseek"
role = "worker"
[[agents]]
id = "panel-c"
provider = "ollama"
role = "worker"
temperature = 0.7   # 拉开多样性

# Judge：出结构化分析
[[agents]]
id = "judge"
provider = "deepseek"
role = "judge"

# Synthesizer：写最终答案
[[agents]]
id = "synth"
provider = "deepseek"
role = "fusion"

[fusion]
strategy = "deliberation"
judge_agent = "judge"
synthesizer_agent = "synth"
```

> 注意：`run()` 当前会把 `config.agents` **全部**当 panel 并发跑，包括 judge/synth。需要在 deliberation 分支里把 judge/synth 从 panel 集合中排除（按 `judge_agent`/`synthesizer_agent` id 过滤），否则它们会被当成普通 candidate 也参与生成。这是本设计引入的一个**必须处理的行为变化**，见第 9 节。

## 9. 向后兼容性与需要注意的点

0. **`should_synthesize()` 会吞掉新策略（关键）**：`run()` 第 97~101 行用 `should_synthesize()` 决定最终 strategy，而该函数在 `synthesizer_agent.is_some()` 时返回 `true` 并把 strategy 强制改写为 `Synthesis`。deliberation 配置必然也设了 `synthesizer_agent`，于是 `Deliberation` 永远进不了自己的分支。**必须改 `should_synthesize()`**：当 `strategy == Deliberation` 时不要覆写，或干脆把"按 strategy 分派"重写成直接 `match self.config.fusion.strategy`，仅在 strategy 缺省且 synthesizer 存在时才回退 synthesis。这是落地时的头号陷阱。
1. **新增 enum variant**：`FusionStrategy::Deliberation` 是新增项；现有 `match`/比较都要补这个分支（`fusion.rs::run` 第 98/103 行，`should_synthesize` 第 198 行）。`FusionStrategy` 仅在 `fusion.rs` 与 `types.rs` 出现，CLI/server 不直接 match，改动面可控。
2. **`FusionDecision` 新字段**：所有字面量构造点（含 `types.rs` 测试 `renders_openai_and_anthropic_fusion_outputs`）需加 `analysis: None`。
3. **panel 成员过滤**：deliberation 下需把 judge/synthesizer 排除出并发生成集合——现有 synthesis 策略其实也有同样的"synthesizer 被当 candidate"的语义，但因为它取 `best`/合成覆盖了，不明显；deliberation 显式拆三段后必须处理，否则 judge 的 candidate 会污染 analysis 输入。建议顺带统一这块逻辑。
4. config 反序列化：`judge_agent` 为 `Option`，旧配置不写也能解析，默认 `None` 回退 synthesizer。
5. CLI/server 无需改接口，`--format` / `/v1/fusion/run` 自动支持新策略。

## 10. 实施步骤建议（评审通过后）

1. `types.rs`：加 `DeliberationAnalysis` 等结构体、`FusionStrategy::Deliberation`、`FusionOptions.judge_agent`、`FusionDecision.analysis`；修测试字面量。
2. `fusion.rs`：panel 过滤、`deliberate()`、`synthesize_with_analysis()`、`run()` 分支、JSON 提取工具函数。
3. prompt 常量 + JSON 解析单测（喂脏输出验证容错）。
4. `examples/deliberation-small-models.toml` + README 增一节。
5. 端到端：用本地 Ollama 跑一遍，检查 `native` 输出里 `analysis` 五段齐全。

> **分两期实施**。一期（步骤 1~5）：纯文本 deliberation 策略，改动集中在 `types.rs` / `fusion.rs`，风险低。二期：第 12 节多模态 Stage 0，需动 `ChatMessage` 与两个 provider 的序列化，独立推进、独立测试。

## 11. 决策记录（已拍板）

| # | 问题 | 决定 |
| --- | --- | --- |
| 1 | synthesizer 失败如何处理 | **降级为 `best_candidate`**，记 error，`synthesis = None`（见第 7 节） |
| 2 | judge 是否默认复用 synthesizer | **是**，不配 `judge_agent` 时 judge = synthesizer 同一 agent（见第 3 节） |
| 3 | `stance.model` 用什么标识 | **agent_id**（稳定可读；judge prompt 里用 agent_id 作为来源标签） |
| 4 | judge 是否拆多子集 | **否**，单 judge 看全部 candidate，优先保持复现一致性 |
| 5 | 多模态输入与纯文本模型的兼容 | **新增 Stage 0 预同步**：非多模态模型的图片输入，先由多模态模型转述为文本再注入 context（见第 12 节） |

## 12. Stage 0：多模态上下文预同步（决策 #5）

> 状态：**已实现**。`ChatMessage` 已改为 `MessageContent`，两 provider 支持图片序列化，CLI 加了 `--image`，`run_with_images` 实现了转述路由，OpenAI 兼容响应自动剥离 `<think>`/`reasoning_content`。使用与验证见 `docs/config-guide.zh-CN.md` §8 和 `docs/deliberation-validation.md` §F。下文为原始设计记录。

### 12.1 动机

panel 里混用模型时，常有一部分模型不支持图片输入（纯文本小模型）。若用户输入带图片，这些模型会拿不到图像信息，导致它们的候选答案"脱离 context"，进而污染 judge 的共识/分歧判断。方案：**检测到非多模态模型时，把多模态输入交给一个支持多模态的模型做一轮"图片转述"，把转述文本注入纯文本模型的 prompt，使全 panel 共享同一份 context。**

### 12.2 现状缺口

当前 `ChatMessage` 只有 `content: String`，**根本还没有承载图片的能力**；`ModelCapability` 里已有 `MultimodalInput` / `Vision` 枚举值，且 `ProviderConfig.capabilities` 已存在——能力标记有了，但消息体还不能带图。所以本特性需要先给消息体加多模态内容承载。

### 12.3 类型改动

给消息内容引入"内容块"表示（对齐 OpenAI content-parts 风格），保持 `String` 的向后兼容：

```rust
/// 消息内容：要么是纯文本（向后兼容旧配置/旧调用），要么是多模态块序列。
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(untagged)]
pub enum MessageContent {
    Text(String),
    Parts(Vec<ContentPart>),
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentPart {
    Text { text: String },
    /// 图片，url 支持 http(s) 或 data: base64。
    ImageUrl { image_url: ImageUrl },
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ImageUrl {
    pub url: String,
}
```

`ChatMessage.content` 由 `String` 改为 `MessageContent`。`#[serde(untagged)]` 让旧的 `"content": "..."` 字符串仍能解析为 `MessageContent::Text`，现有构造器 `ChatMessage::user/system/assistant(impl Into<String>)` 保持不变（内部包成 `Text`）。**注意：provider 序列化要相应处理**——`OpenAiRequest.messages` 现在直接 `&[ChatMessage]` 序列化，改 enum 后需确认 OpenAI/Anthropic 两个 provider 都能把 `Parts` 正确序列化成各自的多模态格式（OpenAI 的 `content: [{type, ...}]`、Anthropic 的 `content: [{type:"image", source:{...}}]`，两者结构不同，需各自映射）。

helper（判断/抽取图片）：

```rust
impl ChatMessage {
    pub fn has_images(&self) -> bool { /* content 含 ImageUrl */ }
    pub fn image_parts(&self) -> Vec<&ImageUrl> { /* ... */ }
}
```

### 12.4 能力判定与 transcriber 选取

- **非多模态模型**：provider 的 `capabilities` 不含 `MultimodalInput` 也不含 `Vision`。
- **transcriber 选取**：可选新增 `fusion.transcriber_agent`；省略时**自动挑选**第一个 provider 具备 `MultimodalInput`/`Vision` 能力的 agent。若 panel 里没有任何多模态 agent，则跳过 Stage 0（纯文本模型直接拿不到图，记一条 warning 级 error）。

### 12.5 流程

```text
若 输入 messages 含 image 且 存在非多模态 panel agent:
  1. 选 transcriber（配置优先，否则自动挑多模态 agent）
  2. transcriber 收到 (图片 + 固定转述指令) -> 产出文本描述 transcript
  3. 对非多模态 agent：把原始 user 文本 + "[图片转述]\n{transcript}" 拼成纯文本 prompt
  4. 多模态 agent：仍收到原始图片（不降级）
  5. transcript 缓存一次，供所有纯文本 agent 复用（不重复转述）
失败降级：转述失败 -> 纯文本 agent 仅用文本部分，记 error，流程继续
```

转述只跑一次（对整组图片），结果对所有纯文本 agent 复用，避免 N 个文本模型触发 N 次图像调用。

### 12.6 转述指令（prompt 草稿）

```text
You are an image transcription assistant. Describe the attached image(s) in
faithful, neutral detail so a text-only model can reason about them: layout,
text content (verbatim if legible), charts/numbers, and salient visual facts.
Do not answer the user's task; only describe. Output plain text.
```

### 12.7 配置增量

```toml
[fusion]
strategy = "deliberation"
judge_agent = "judge"
synthesizer_agent = "synth"
transcriber_agent = "vision"   # 可选；省略则自动挑多模态 agent
```

对应 `FusionOptions` 再加一个 `pub transcriber_agent: Option<String>`（`Default` 同步加 `None`）。

### 12.8 影响面与风险

- 这是一次**比 deliberation 本身更深的改动**（动到 `ChatMessage`、两个 provider 的序列化、CompletionRequest 流转），建议作为**独立第二期**实现，先落 deliberation（纯文本）再做多模态 Stage 0，降低单次改动风险。
- `ModelCapability::Vision` 与 `MultimodalInput` 语义需统一：建议把"能吃图片输入"统一判定为 `MultimodalInput || Vision`。
- 转述会引入一次额外 LLM 调用的延迟与成本，仅在确有图片 + 确有纯文本模型时触发，属按需开销。
