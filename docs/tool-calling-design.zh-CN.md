# 设计 note：Fusion 内部工具调用（synth 持工具）

> 状态：方案 A 已实现（A.1 地基 + A.2 `ask_vision` 闭环）；方案 B 与 Anthropic 工具映射待做。配置见 `docs/config-guide.zh-CN.md` §8。
> 范围：provider 层工具调用协议、`ChatMessage` 角色扩展、内部工具注册表、deliberation 的 synth 阶段改为工具循环。
> 关联：[[deliberation-fusion-design]]（Stage 0 转述路由 / deliberation 流水线）。

## 1. 目标与核心洞察

把最终综合模型（synthesizer）从"被动收材料"升级成"**持工具的 agent**"：它能在写最终答案前自己决定要不要追问图片细节、要不要再问一轮 panel。控制权从硬编码流水线反转给最终模型——这与 OpenRouter 把整个 fusion 暴露成一个 server tool 给外层模型调用是同构的。

核心洞察：**tool-call 循环本身就是运行时决定的动态 graph**。上一轮纠结的"追问反馈边 / 要不要 graph 化"，在工具方案里自然消解——那张"图"变成最终模型的 tool-call 轨迹，不需要预先搭静态图引擎。

直接收益：Stage 0 转述信息不足时，synth 调一个 `ask_vision(question)` 就地补齐，比"判断转述够不够再回头重跑文本 panel"干净得多。

## 2. 与现有架构的关系

当前 synth 是一次性调用（`synthesize_with_analysis` → `run_agent` 一次返回）。改造点是把这"一次"换成"**有界工具循环**"：调用 → 若返回 tool_calls 则本地执行并回灌 → 再调用 → 直到返回纯文本。panel/judge/transcribe 仍可保持现状（取决于第 7 节选哪种控制模型）。

需要动的层：

- 消息模型（`ChatMessage`/`MessageContent`）：加 tool 角色与 tool_calls 承载。
- `CompletionRequest`/`CompletionResponse`：加 tools 入参与 tool_calls 出参。
- 两个 provider：请求侧带 tools、响应侧解析 tool_calls（OpenAI 与 Anthropic 格式不同）。
- fusion：`ToolHost`（执行内部工具）+ synth 的工具循环 + 递归/轮数守卫。

## 3. Provider 层工具调用协议

### 3.1 请求侧

- OpenAI 兼容：顶层 `tools: [{type:"function", function:{name, description, parameters(JSON Schema)}}]`，可选 `tool_choice`。
- Anthropic：顶层 `tools: [{name, description, input_schema}]`，可选 `tool_choice`。

两家 schema 不同，需各自映射；统一的内部表示见 §4。

### 3.2 消息模型扩展

工具往返要求消息能表达三件新事：assistant 发起的工具调用、tool 角色的执行结果、结果与调用的关联 id。

- 新增 `MessageRole::Tool`。
- `ChatMessage` 加可选字段：assistant 消息的 `tool_calls: Option<Vec<ToolCall>>`；tool 消息的 `tool_call_id: Option<String>`。
- OpenAI：assistant 带 `tool_calls`，结果是 `{role:"tool", tool_call_id, content}`。
- Anthropic：assistant 的 content 里出现 `{type:"tool_use", id, name, input}` 块，结果是 user 消息里的 `{type:"tool_result", tool_use_id, content}` 块。映射时把内部 `Tool` 角色 + `tool_call_id` 翻译成 Anthropic 的 user/tool_result 形态。

### 3.3 响应侧

- OpenAI：`finish_reason == "tool_calls"`，从 `choices[0].message.tool_calls` 取 `{id, function:{name, arguments(JSON 字符串)}}`。
- Anthropic：`stop_reason == "tool_use"`，从 content 的 `tool_use` 块取 `{id, name, input(对象)}`。

统一解析成 `Vec<ToolCall>` 放进 `CompletionResponse`。

### 3.4 有界循环

```text
loop (depth < max_tool_turns):
  resp = model.complete(messages, tools)
  if resp.tool_calls 为空: return resp.content        # 最终答案
  for call in resp.tool_calls:
    result = tool_host.execute(call.name, call.args)  # 本地执行
    messages.push(assistant tool_calls); messages.push(tool result)
到达上限仍在调工具 → 强制再要一次"不带工具的最终答案"或降级
```

## 4. 类型改动草图

```rust
pub enum MessageRole { System, User, Assistant, Tool }   // 新增 Tool

pub struct ChatMessage {
    pub role: MessageRole,
    pub content: MessageContent,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<Vec<ToolCall>>,   // assistant 发起
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,        // tool 结果回指
}

pub struct ToolCall { pub id: String, pub name: String, pub arguments: serde_json::Value }

pub struct ToolSpec {            // 暴露给模型的工具描述
    pub name: String,
    pub description: String,
    pub parameters: serde_json::Value,  // JSON Schema
}

// CompletionRequest 增:  pub tools: Option<Vec<ToolSpec>>, pub tool_choice: Option<Value>,
// CompletionResponse 增: pub tool_calls: Vec<ToolCall>,
```

> 兼容性：`ChatMessage` 新增字段都 `Option` + `skip_serializing_if`，旧 payload 照常解析；现有 `ChatMessage::user/system` 构造器不变（两个新字段默认 `None`）。

## 5. 内部工具注册表与守卫

`ToolHost` 持有 engine 上下文（providers/clients、原始 images、当前 depth），按名分发：

- `ask_vision(question: string)` → 选一个多模态 provider，把原图 + question 发过去，返回文本。**这就是"追问"的本体。**
- `consult_panel(prompt: string)` → 跑一轮 panel+judge，返回结构化 analysis（即"fusion 作为工具"）。
- 之后可加 `web_search(query)` / `web_fetch(url)`（OpenRouter 在 analysis/judge 上开了这俩）。

守卫（对齐 OpenRouter 的 `x-openrouter-fusion-depth`）：

- `max_tool_turns`：单次 synth 循环的工具调用轮数上限。
- 递归深度：`consult_panel` 内部产生的 synth 不能再暴露 `consult_panel`，避免无限自调。
- 工具白名单按 agent 配置（见 §8）。

## 6. 配置增量（示意）

```toml
[fusion]
strategy = "deliberation"
judge_agent = "judge"
synthesizer_agent = "synth"

[fusion.tools]                 # synth 可用的内部工具
enabled = ["ask_vision"]       # 或 ["ask_vision", "consult_panel"]
max_tool_turns = 3
vision_provider = "MiniMax"    # ask_vision 路由目标；省略则自动挑多模态 provider
```

## 7. 两种控制模型对比（本 note 的决策核心）

差别在于"给最终模型多大的编排权"。

### 方案 A：确定性 pre-pass + synth 只持 `ask_vision`

panel+judge 仍按现在的确定性流程先跑，只给 synth 开工具、且仅 `ask_vision`。synth 拿到 analysis 后，缺图片细节就追问、不缺就直接写。

- 优点：基线质量由确定性流程保证；agentic 面积最小，只引入一个事实型工具；小模型只需"会不会用一个工具"这一最低能力；递归守卫简单（无 `consult_panel` 即无自递归）。
- 缺点：编排权有限，synth 不能主动要求重开一轮 panel；表达力弱于完全 agentic。
- 适合：当前开发/验证阶段，先把工具往返地基和 `ask_vision` 闭环跑稳。

### 方案 B：synth 持多工具（`ask_vision` + `consult_panel`），趋近完全 agentic

synth 自己决定要不要看图、要不要再问 panel，panel/judge 退化为可选工具而非固定阶段。

- 优点：控制权完全交给最终模型，最贴合"取决于最后综合模型"的设想；流水线由模型运行时决定，最灵活。
- 缺点：**小参数模型当 orchestrator 不靠谱**——该追问不追、或乱调一通、或忽略工具直接瞎答；递归/成本/延迟都更难控；调试更难（每次轨迹不同）。
- 适合：等地基稳、且换上编排能力较强的模型后再放开。

### 倾向

把 A 作为**第一步落地**、B 作为**演进目标**：A 与 B 共用同一套 provider 工具调用地基和 `ToolHost`，区别只在"给 synth 注册哪些工具 + panel/judge 是固定阶段还是工具"。先 A 后 B 不浪费工作量，且能在最小风险面下验证工具闭环。最终选择仍由你拍板。

## 8. 渐进路线

1. provider 层工具调用地基：消息扩展、请求/响应映射、有界循环（两个 provider 都要）。先用一个简单内置工具（如 `echo` 或 `ask_vision`）跑通往返。
2. `ToolHost` + `ask_vision`，接入 synth 循环（= 方案 A）。
3. 场景验证：转述信息不足时 synth 是否会追问、追问是否补全。
4. 加 `consult_panel` + 递归守卫（= 方案 B），并按 agent 配置工具白名单。
5. 视需要加 `web_search`/`web_fetch`。

## 9. 向后兼容与风险

- 不开 `[fusion.tools]` 时，synth 退化为现在的一次性调用，行为完全不变。
- 新增消息字段全部 `Option`，旧 server/CLI 调用与现有测试不受影响（构造器签名不变）。
- 工具循环会放大延迟与 token 成本（多轮往返）——`max_tool_turns` 必须有保守默认。
- 小模型工具调用稳定性是最大不确定项：需在方案 A 阶段实测"会不会用、用得对不对"，再决定是否放开 B。
- Anthropic 与 OpenAI 的 tool 消息形态差异较大，映射要分别测（尤其 Anthropic 的 tool_result 走 user 消息这点）。

## 10. 决策记录（已拍板）

| # | 问题 | 决定 |
| --- | --- | --- |
| 1 | 第一步控制模型 | **方案 A**：确定性 pre-pass + synth 只持 `ask_vision`；B 作演进目标 |
| 2 | `max_tool_turns` 默认值 | **2** |
| 3 | 轮数耗尽的处理 | 不盲目降级。强制一次"无工具最终答案"，并把**原因诊断**（上游信息不足 vs 工具调用失败）记进 `errors`/trace 供分析 |
| 4 | 工具白名单粒度 | **全局** `[fusion.tools]`；按模态/特殊格式的细分另说 |
| 5 | `ask_vision` 图片上下文 | 先用**全部原始输入图**，等实测再决定要不要让 synth 指定看第几张 |

## 11. 实施分步（每步可独立编译）

- **A.1（地基）**：消息模型加 `Tool` 角色与 `tool_calls`/`tool_call_id`、`CompletionRequest` 加 `tools`/`tool_choice`、`CompletionResponse` 加 `tool_calls`；OpenAI provider 改为手工映射消息 + 解析 tool_calls（允许 tool_calls 时 content 为空）；Anthropic 先忽略 tools（不发送、不解析）。单测验证序列化/解析形状。
- **A.2（闭环）**：`ToolHost` + `ask_vision`、synth 工具循环、`[fusion.tools]` 配置、轮数守卫与原因诊断。
- 后续：~~Anthropic 工具映射~~（已完成，见 §12）、`consult_panel`（方案 B）、`web_search`/`web_fetch`。

## 12. Anthropic 工具映射方案（A\ 兼容）

> 状态：**已实现**（`anthropic.rs`）。请求支持 `tools`/`tool_choice`，消息映射处理 assistant `tool_use` 与 `tool_result` 合并，响应解析 `tool_use` 块，含无网络单测。
> 依据官方文档（platform.claude.com/docs Tool use / Handle tool calls，2026-06 查阅）。

### 12.1 Anthropic 的工具格式（与 OpenAI 的关键差异）

| 维度 | OpenAI 兼容（已实现） | Anthropic |
| --- | --- | --- |
| 工具定义 | `tools:[{type:"function", function:{name, description, parameters}}]` | `tools:[{name, description, input_schema}]`（`input_schema` 即 JSON Schema） |
| 发起调用 | assistant 消息带 `tool_calls:[{id, function:{name, arguments(JSON 字符串)}}]` | `stop_reason:"tool_use"`，content 块 `{type:"tool_use", id, name, input(对象)}` |
| 参数类型 | `arguments` 是 **JSON 字符串** | `input` 是 **JSON 对象** |
| 回灌结果 | 独立 `tool` 角色消息 `{role:"tool", tool_call_id, content}` | **无 tool 角色**；放进 `user` 消息的 `{type:"tool_result", tool_use_id, content, is_error?}` 块 |
| tool_choice | `"none"/"auto"` 或对象 | `{type:"auto"|"any"|"tool"|"none", name?}` |

### 12.2 硬性格式要求（Anthropic）

- `tool_result` 块必须**紧跟**对应的 assistant `tool_use` 消息，中间不能插别的消息。
- 在那条 user 消息里，`tool_result` 块必须**排在最前**，文本块只能放其后。
- 一次 assistant 多个并行 `tool_use` 的结果，应**合并进同一条 user 消息**的多个 `tool_result` 块。

### 12.3 内部 `ChatMessage` ↔ Anthropic 映射

我们内部沿用 OpenAI 风格（`Tool` 角色 + `tool_call_id`），转换在 `anthropic.rs` 做：

- `ToolSpec{name, description, parameters}` → `{name, description, input_schema: parameters}`。
- 内部 assistant 消息（`tool_calls`）→ assistant content：非空正文先放一个 `text` 块，再每个 `ToolCall` 一个 `tool_use` 块，`input` = 把 `ToolCall.arguments`（字符串）**解析成对象**（解析失败兜底 `{}`）。
- 内部 `Tool` 角色消息（`tool_call_id` + 文本）→ `tool_result` 块，放进 **user 消息**、排在最前；**连续的多条 `Tool` 消息合并进一条 user 消息**。
- 响应解析：`stop_reason=="tool_use"` 时，从 content 收 `tool_use` 块 → `ToolCall{id, name, arguments: 把 input 对象 stringify}`，填进 `CompletionResponse.tool_calls`。
- `tool_choice` 翻译：内部的 OpenAI 形（`"none"/"auto"`/对象）映射到 Anthropic 形（`{type:"none"|"auto"|"tool", name?}`）；synth 循环里强制收尾用的 `"none"` → Anthropic `{type:"none"}`（或直接不发 tools）。

### 12.4 改动点与风险

- 主要在 `anthropic.rs`：`AnthropicRequest` 加 `tools`/`tool_choice`；重写 `split_anthropic_messages` 处理 assistant `tool_use` 与 `tool_result` 合并；响应解析 `tool_use` 块。`fusion.rs` 的 synth 循环不动（provider 无关）。
- 风险点：`input` 对象 vs 字符串的来回转换；`tool_result` 必须最前 + 紧跟 + 合并这三条格式约束；现有把 `Tool` 角色降级成普通 user 文本的临时实现要替换。
- 当前 synth 用的是 DeepSeek（OpenAI 兼容），此映射是为"用 Anthropic 兼容端点当 synth/judge"准备；可独立于现有功能推进、独立测试。

### 12.5 验证

构造一条含 `tool_use`/`tool_result` 的 Anthropic 响应/请求做序列化与解析单测（无网络），再用一个 Anthropic 兼容端点当 synth 跑一次带 `ask_vision` 的 deliberation。
