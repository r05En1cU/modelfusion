# Deliberation 本地验证手册（一期）

配套：`examples/deliberation-small-models.toml`、`docs/deliberation-fusion-design.md`。
目标：用一组预设场景验证 deliberation 流水线行为，并沉淀一批"好问题"用于后续打磨 judge / synthesizer 的 system prompt。

## 怎么跑

```powershell
# 看完整结构（含 analysis 五段 / candidates / synthesis / errors）
cargo run -p modelfusion-cli -- run `
  --config examples/deliberation-small-models.toml `
  --prompt "<场景 prompt>" `
  --format native

# 只看最终答案的标准封装
cargo run -p modelfusion-cli -- run `
  --config examples/deliberation-small-models.toml `
  --prompt "<场景 prompt>" `
  --format chatcompletion
```

先跑空跑单测确认逻辑层无回归：

```powershell
cargo test -p modelfusion-core
```

单测覆盖（均无网络）：config 解析、`DeliberationAnalysis` 全量/缺段解析、`extract_json` 容错、`resolve_strategy` 不覆盖 deliberation、judge 回退 synthesizer、panel 排除 judge/synth、native 含 analysis 而标准格式不含。

## 看 `native` 输出时核对什么

- `candidates[]`：应只含 panel 三个 agent，**不含** `judge` / `synth`（panel 过滤生效）。
- `analysis`：五段式 JSON；`contradictions[].stances[].model` 应是 **agent_id**（`panel-a/b/c`），不是模型名。
- `synthesis`：synthesizer 的最终答案；`final_answer` 应等于它的 content。
- `errors[]`：降级时这里会有记录（judge 失败 / synth 失败 / 某 panel 失败）。
- `confidence`：成功 panel 权重 / panel 总权重。

## A. 功能场景（验证 analysis 五段各自被正确填充）

每个场景给出 prompt 和"期望信号"。模型小、不必苛求完美，重点看**结构是否对、归类是否合理**。

| # | 目的 | Prompt | 期望信号 |
| --- | --- | --- | --- |
| A1 | consensus 为主 | "列出在零停机的前提下，安全轮换生产数据库密码的步骤。" | `consensus` 较满，`contradictions` 很少/空 |
| A2 | contradictions | "一个小团队的新后端，应该用模块化单体还是微服务？给出明确推荐。" | `contradictions` 至少 1 条，`stances` 按 agent_id 列出对立立场 |
| A3 | partial_coverage | "评审这个方案：把一个 50GB 的 Postgres 跨区域迁移、尽量少停机。可能出什么问题？" | `partial_coverage` 出现（不同 agent 覆盖不同故障类） |
| A4 | unique_insights | "为一个高并发网络服务在 Rust 和 Go 之间选一个，并说明理由。" | 出现 `unique_insights`（某 agent 提出别人没提的点） |
| A5 | blind_spots | "怎么给一个 Web 服务里一次昂贵的外部 API 调用做缓存？" | `blind_spots` 出现常被忽略项（缓存击穿/失效策略/TTL/内存上限） |
| A6 | 短任务 sanity | "插入一个平衡二叉搜索树的时间复杂度是多少，为什么？" | 流水线正常，`consensus` 命中 O(log n)，analysis 稀疏但不报错 |

> A5 也可作为"幻觉共识"探针：若 `consensus` 里塞进了其实没人提到的点，说明 judge 在编——需要在 JUDGE_INSTRUCTIONS 里加"只能基于候选答案，禁止臆造"。

## B. 健壮性 / 降级场景

| # | 制造方式 | 期望行为 |
| --- | --- | --- |
| B1 | judge 输出非 JSON（用一个不擅长 JSON 的小模型当 judge，或去掉 `response_format`） | `analysis = null`，`errors` 记一条 judge 错误，**synthesis 仍照常产出最终答案** |
| B2 | synthesizer provider 不可用（把 `synth` 指向一个错的 `base_url`） | `final_answer` 降级为 `best_candidate`，`synthesis = null`，`errors` 记 synth 错误 |
| B3 | 验证 panel 过滤 | `candidates[]` 不含 judge/synth；把 judge 也加进 panel id 也不应重复生成 |
| B4 | 全 panel 失败（三个 panel 全指向错 base_url） | 整体返回 `AllAgentsFailed`，不进入 judge/synth |
| B5 | 不配 `judge_agent`（注释掉那一行） | judge 自动回退用 `synth`，流程照常 |

## C. 用于打磨 system prompt 的"好问题"集

挑选标准：要么**逼出明确分歧**（检验 contradictions/stance 归类），要么**有公认盲点**（检验 blind_spots），要么**可验证对错**（检验是否幻觉共识）。

可验证 / 易抓幻觉：
- "判断闰年的函数怎么写？" —— 盲点常是"整百年要被 400 整除"；若 `consensus` 说"判断能否被 4 整除即可"就是错误共识。
- "两个字符串是否互为字母异位词，怎么实现？" —— 盲点：大小写 / 空白 / Unicode 归一化。
- "UTC 和 Unix 时间戳的关系是什么？" —— 检验是否把闰秒/时区当共识乱讲。

逼出分歧（检验 stance 是否按 agent_id 正确归属）：
- "REST 还是 gRPC 做内部服务通信？二选一。"
- "ORM 还是手写 SQL？给团队一个默认选择。"
- "前端状态管理：用全局 store 还是组件本地状态优先？"

有公认盲点（检验 blind_spots 召回）：
- "设计一个短链服务。" —— 常漏：滥用/限流、过期、自定义域名、统计、热点 key。
- "实现一个登录接口。" —— 常漏：限速、锁定、计时攻击、会话失效、密码哈希算法。
- "做一个文件上传功能。" —— 常漏：大小/类型校验、病毒扫描、断点续传、存储配额。

多领域（检验 partial_coverage 分布）：
- "我们要把单体拆出一个支付服务，列出风险。" —— 数据一致性 / 部署 / 监控 / 回滚 / 团队边界往往被不同模型分别覆盖。

## D. 调 prompt 时重点盯的失败模式

观察上述输出，按这些症状去改 `JUDGE_INSTRUCTIONS`（`fusion.rs`）和 synthesizer prompt：

- judge **直接回答任务**而不是做分析 → 在指令里强化 "Do NOT answer the task"，并给最小 JSON 例子。
- `stance.model` 用了模型名/编号而非 **agent_id** → 指令里强调 "use the given model identifiers verbatim"，并在 candidate 段落把 `--- model: <agent_id>` 标得更显眼。
- **幻觉共识 / 盲点** → 加 "only use content present in the candidate answers; if unsure, leave the array empty"。
- 五段经常**漏段或给错类型** → 给一个 one-shot 的完整 JSON 示例（小模型对 few-shot 很敏感）。
- synthesizer **无视 analysis**（最终答案没体现盲点/没解决分歧）→ 在 synthesizer prompt 里改成显式步骤："1) 先陈述共识 2) 逐条解决分歧 3) 收尾点名盲点"。
- 小模型 JSON 包在 ```json 代码块或带前后缀 → 已由 `extract_json` 兜底；若仍失败，给 judge 配 `response_format = { type = "json_object" }`（已在示例里）。

## E. 观察记录模板（每轮迭代填一行）

```text
日期 | 场景# | judge模型 | 改了什么prompt | analysis是否合理 | 降级是否触发 | 备注
```

记下来后，把反复出现的有效改法回填到 `JUDGE_INSTRUCTIONS` 常量，再跑一遍 A/B 场景回归。

## F. 二期：多模态 Stage 0 路由验证

前置：panel 里能吃图的 provider 必须在 **provider 块**标 `capabilities = ["multimodal-input"]`（或 `vision`）；标在 agent 上会被静默忽略。

先确认图能直接过 modelfusion 送到多模态模型（替代早期的 python smoke test）：

```powershell
cargo run -p modelfusion-cli -- chat --kind openai-compatible `
  --base-url https://api.minimaxi.com/v1 --model MiniMax-M3 --api-key <key> `
  --image test-assets/revenue-line-chart.png --prompt "描述这张图"
```

再测 deliberation + Stage 0 路由：

```powershell
cargo run -p modelfusion-cli -- run --config examples/deliberation-small-models.toml `
  --prompt "分析这张收入成本图的趋势" --image test-assets/revenue-line-chart.png --format native
```

`native` 输出核对：

| 检查点 | 期望 |
| --- | --- |
| `errors[]` | 为空。出现 transcriber 错误 = 没有可用多模态 provider（多半是 capabilities 标错位置） |
| 多模态 agent 的 candidate | 含**真实数值**（图里的具体数字），说明它直接看到了图 |
| 纯文本 agent 的 candidate | 基于转述作答、有数据，而不是"我无法查看图表" |
| 各 candidate 的 `content` | 不含 `<think>`；思考已挪到 `thinking` 字段 |

### 工具调用（ask_vision）验证

开启 `[fusion.tools] enabled = ["ask_vision"]` 后（配置见 `config-guide.zh-CN.md` §8），用一个**信息缺口明显**的配置去逼 synth 用工具——最干净的办法是 panel 全是文本模型、多模态模型只作 `vision_provider`：

```toml
# panel 只留文本模型；MiniMax 不进 panel，仅作 vision_provider
[[agents]]
id = "panel-b"
provider = "DeepSeek"
role = "worker"

[fusion.tools]
enabled = ["ask_vision"]
vision_provider = "MiniMax"
```

`--json` 输出核对（已实测通过的预期）：

- `tool_invocations[]` 出现 `ask_vision`、`ok: true`，`output` 是多模态模型读出的数据；
- synth 的 `thinking` 体现它拿到工具结果后再作答（如"vision model confirmed the data"）；
- `errors[]` 为空（转述经 provider 回退成功）。

注意：转述回退生效后，panel 文本模型其实已从转述拿到数据，synth 可能**仍会按钩子提示再调一次 ask_vision 做二次确认**——属正常，多一道校验。若想让它只在确实缺信息时才调，软化 `SYNTH_TOOL_HINT`（`fusion.rs`）的措辞。

### 多模态 Stage 0 的失败模式与调法

- 纯文本 agent 仍说"看不到图" → 转述失败或没注入。查 `errors[]` 和 transcriber 选取（是否有多模态 provider）。
- 转述**不够精确**（数值错/漏数据点）→ 改 `TRANSCRIBE_INSTRUCTION`（`fusion.rs`），强化逐数据点报数值的要求；或换更强的多模态模型当 `transcriber_agent`。
- 转述把图"解读"成了结论而非客观描述 → 指令里强调 "Do NOT interpret or answer; only describe"。
- 多模态 agent 与转述结果对图的读数**打架** → 正常，judge 会把它归到 `contradictions`；若想以原图为准，可让多模态模型权重更高或只用多模态 panel。
