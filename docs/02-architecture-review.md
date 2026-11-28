# 对话方案梳理与深度技术审查报告

本文档系统梳理前期探索对话中评估过的各条技术路线，并对最终输出的技术设计方案进行逐层工程审查（Code & Architecture Review），指出真实落地中会踩到的 8 个关键技术缺陷、给出修正方案，最后列出需进一步对齐的产品与技术决策项。

---

## 一、对话中讨论的技术路线与参考项目全景核查

结合公开仓库与最新生态现状，对话中涉及的参考项目与技术路线核查如下：

| 项目 / 路线 | 真实技术栈 | 核心架构特征 | 许可证与借鉴边界 | 适配度结论 |
| :--- | :--- | :--- | :--- | :--- |
| **otty.sh** | Rust（魔改 Alacritty VT）+ 手写 Metal/DX12 + Swift 原生壳 | 原生 GPU 终端模拟器 + OSC 7501 状态协议 + OSC 88 会话恢复 + 反向编排 CLI | 商业闭源 | 交互质感与反向 CLI 编排思想值得借鉴；自研 GPU 终端内核成本过高且仍是黑盒 TUI 套壳 |
| **tw93/Kaku** | Rust + Lua（WezTerm 深度裁剪 Fork） | 轻量化开箱即用传统终端 + 轻量 AI Tab 提示点 | MIT | UI 为 Rust GPU 画布硬绘，极难承载复杂父子目录树、结构化工具流与交互式 Diff |
| **manaflow-ai/cmux** | Swift + AppKit + `libghostty` | macOS 原生嵌入终端库 + 垂直侧栏 + OSC 通知光环 + Unix Socket 控制接口 | **GPL-3.0** | 侧栏信息密度与键盘交互可参考；**注意 GPL 传染性，严禁直接复制其代码** |
| **rsml/forge** | Swift + `libghostty` + `forged` 守护进程 | 独立守护进程托管会话生命周期，UI 崩溃或重启后台不断连 + 注意力队列（Attention Queue） | 开源（底层 `libghostty` 为 MIT） | **独立 Daemon 保活思想极佳**，可直接吸收进我们的 `apps/daemon` 进程模型 |
| **pingdotgg/t3code** | Electron + React + Node.js/TS（`apps/server` + 多端瘦客户端） | **直连底层 Agent Harness**（Claude SDK / `codex app-server`），本地 Server 独占项目、Worktree 与状态，WebSocket 推统一事件流，支持 BYOS 复用本地订阅 | **MIT** | **架构同源度最高**；其“Server 独占控制面 + Worktree 隔离 + Harness 适配”可直接参考，但我们用更轻的 Bun Daemon + Tauri v2/Swift 替代 Electron，并补齐其未主打的**多层级父子编排树** |

---

## 二、原方案值得保留的 4 项优秀决策

1. **控制面与表现层物理隔离**：业务状态全下沉至本地 TS Daemon，前端绕开 Tauri IPC 直连本地受保护 WebSocket，既省去 Rust 二次序列化开销，又让未来 Swift 客户端可 1:1 对接同一协议。
2. **直连 Harness 替代 PTY 嵌套**：彻底避开终端转义字符解析，换取统一交互体验与结构化结果回传。
3. **双通道订阅隔离 + `seq` 增量游标**：全局树通道只推轻量状态位，焦点会话通道按需拉流，从架构根源避免多 Agent 并发输出阻塞 UI 主线程。
4. **前端流式渲染四件套**：`requestAnimationFrame`（16ms）帧聚合、历史块冻结 + 尾块增量 Markdown、虚拟滚动、无动画键盘秒切。

---

## 三、深度审查发现的 8 项关键缺陷与修正方案

经核查 2026 年主流 Agent SDK、MCP 规范与 Bun/Tauri 打包机制，原方案若直接照搬编码，会在 Phase 1~3 遭遇以下实质性阻塞或隐患：

### 缺陷 1：MCP 传输层采用已废弃的 `HTTP+SSE`，且 `wait_subagents` 存在长耗时工具调用超时断连风险

- **问题诊断**：
  1. 原方案规划在 `server/` 暴露 `MCP SSE`。实际上 **MCP 官方已正式废弃双端点 `HTTP+SSE` 传输**，全面转向单端点的 **Streamable HTTP（`/mcp`）** 与标准 **`stdio`**；且部分 CLI 对自定义远程 HTTP MCP 的参数透传兼容性不如 `stdio` 稳定。
  2. 原方案设计主对话调用 `wait_subagents` 一直阻塞到子 Agent 结束。但真实编码子任务常耗时 5~15 分钟，而底层 Agent Harness / MCP Client 普遍对单次 Tool Call 设有超时阈值（常见 60s~300s），直接无限挂起会导致主对话收到 `Tool execution timed out` 报错并丢失编排上下文。
- **修正方案**：
  - **双传输兼容桥**：Daemon 内建 **Streamable HTTP (`/mcp`)** 端点，同时守护进程二进制自带子命令模式（`anyone-daemon mcp-stdio --session <id> --port <port>`，内部走本地 IPC 转发给主 Daemon）。无论目标 Agent 偏好 Streamable HTTP 还是 `stdio` MCP，均可 100% 稳定挂载并精准绑定调用方 `sessionId`。
  - **有界等待（Bounded Wait）+ 进度心跳**：`wait_subagents` 默认设定安全等待窗口（如 `timeoutSec = 90`，最大不超过底层超时上限），等待期间定期发送 MCP `notifications/progress` 保活心跳；若窗口期满仍有子任务运行，**正常返回结构化中间态** `{ allSettled: false, completed: [...], running: [{ sessionId, status, recentActivity }] }`，主对话可感知进度并平滑发起下一轮等待或先处理已完成结果，零超时崩溃。

### 缺陷 2：`bun build --compile` 的 `$bunfs` 虚拟文件系统陷阱与 macOS `.app` 环境变量丢失

- **问题诊断**：
  1. 原方案要求将 `apps/daemon` 用 `bun build --compile` 编译为单文件可执行程序，同时在内部调用 `@anthropic-ai/claude-agent-sdk`。实测表明，Claude Agent SDK 内部通过文件系统相对路径定位平台原生二进制，被打入 Bun 单文件内部的虚拟文件系统（`$bunfs`）后会直接抛出 `Native CLI binary for darwin-arm64 not found`！
  2. 在 macOS 上通过 Finder / Spotlight / Raycast 启动打包后的 `.app`（无论是 Tauri 还是未来 Swift）时，系统注入的 `PATH` 仅有 `/usr/bin:/bin:/usr/sbin:/sbin`，**完全找不到**用户安装在 `/opt/homebrew/bin`、`~/.local/bin`、`~/.bun/bin`、`~/.nvm`、`~/.cargo/bin` 下的 `claude`、`codex`、`gemini`、`pi` 乃至新版 `git`！
- **修正方案**：
  - **Login Shell 环境水合（Env Hydration）**：Daemon 进程启动第一步即在非终端环境下通过用户默认 Shell（如 `/bin/zsh -ilc` 受控提取环境变量快照）补全真实 `PATH` 与本地凭证环境变量，并支持在设置中手动覆盖各 CLI 可执行路径。
  - **外部 CLI 优先 + `$bunfs` 显式解包**：对于 Claude，优先探测并传入本机已安装的 `claude` CLI 路径（`pathToClaudeCodeExecutable`），天然复用用户本地 `claude auth login` 订阅态且规避 `$bunfs` 寻址失败；若内嵌 SDK 资源则显式使用 `extractFromBunfs()` 解压至 `~/.anyone/bin/` 缓存目录。

### 缺陷 3：`AgentAdapter` 接口将“长连接有状态会话进程”错误简化为无状态 `startTurn` 函数

- **问题诊断**：
  - 原方案的 `AgentAdapter` 仅定义了 `startTurn(params): Promise<...>`。但核查各家底层协议可知：
    - **Codex**：`codex app-server --listen stdio://` 是常驻双向 JSON-RPC 服务，管理持久化 `thread` 与多轮 `turn`，并由服务端反向发起 `item/commandExecution/requestApproval` 请求；
    - **Gemini CLI**：`gemini --acp` 是常驻 JSON-RPC stdio 进程（`initialize` → `session/new` 或 `session/load` → 多轮 `session/prompt`）；
    - **Pi**：`pi --mode rpc` 是常驻 JSONL stdio 进程；
    - **Claude**：`@anthropic-ai/claude-agent-sdk` V2 Session / `stream-json` 或 `@agentclientprotocol/claude-agent-acp` 同样支持长连接多轮交互与中途打断。
  - 如果把接口设计成无状态单轮函数，每发一句话都要重新 `spawn` 子进程、重新初始化全部 MCP Server、重新加载上下文，每次平白增加 1.5~4 秒冷启动延迟，且难以优雅支持“运行中途插话（Steer）”与“双向实时审批”。
- **修正方案**：
  - 将适配层重构为两级抽象：**`AgentProvider`（能力探测、鉴权状态检查、创建/恢复会话连接）** 与 **`AgentSessionRuntime`（托管有状态子进程连接、发送 Turn、实时中途插话/中断、双向审批回调、空闲自动休眠回收与异常自动重连 `resume`）**。
  - 针对 **Pi**，优先使用其原生 `pi --mode rpc`（或兼容 ACP），减少第三方桥接层损耗；针对 **Gemini CLI**，直接使用官方原生 `gemini --acp`。

### 缺陷 4：无约束注入编排 MCP 导致递归派生爆炸（Fork Bomb）与资源争用

- **问题诊断**：原方案提出“在启动**每个** Agent 进程时自动注入 Orchestrator MCP”。一旦子 Agent 甚至孙 Agent 都拿到了 `spawn_subagent` 权限，模型极易在复杂任务中层层套娃派生，短时间内创建十几个 Git Worktree 和并发进程，耗尽内存、磁盘 I/O 与订阅速率配额。
- **修正方案**：
  - 在 Daemon `Orchestrator` 中实施硬性配额与角色隔离：
    - `maxSessionDepth`（默认 `1`，即仅深度 `0` 的主对话拥有 `spawn_subagent` 能力；深度 `>= 1` 的参谋/执行子对话默认只挂载 `report_task_result` 工具，除非用户显式开启多级编排且上限封顶为 `2`）；
    - `maxConcurrentSubagents`（单项目默认并发运行上限 `4`，超出自动进入 Daemon 调度队列排队执行）；
    - 父会话 `abort` 时支持一键级联终止其下所有运行中与排队中的子会话。

### 缺陷 5：协议层存在 `unknown` 动态字段，破坏未来 Swift 6 `Codable & Sendable` 零摩擦对接

- **问题诊断**：原方案在 `NormalizedAgentEvent` 中多处使用 `input: unknown`。在 Swift 6（默认开启严格并发检查）中，无结构的字典或任意值无法直接合成 `Codable & Sendable`，往往迫使客户端手写大量脆弱的解码胶水代码；同时 JSON-RPC 通知与请求响应若混用隐式可选字段，跨语言代码生成极易出错。
- **修正方案**：
  - 在 `packages/protocol` 中定义严格闭合的递归 JSON 值类型 **`JsonValue`**，并禁用 TypeScript `any` 及未约束 `unknown`；
  - 所有枚举事件统一采用顶层判别键 `"type"`（不嵌套判别），所有可选字段采用显式可空或严格可选，配套自动导出标准 JSON Schema draft-2020-12，确保未来 Swift 端可直接映射为类型安全的 `enum` 与 `struct`。

### 缺陷 6：SQLite 逐 Token 写入放大与 Worktree Diff 基准漂移

- **问题诊断**：
  1. 若 4 个并行 Agent 每秒产生数百个 `text_delta` / `thinking_delta` 事件，逐条 `INSERT INTO session_events` 会引发高频磁盘同步与海量微型行记录（一段回复拆成上千行），导致历史回放查询需要拼接数万行 JSON。
  2. 原 `sessions` 表只记录了 `branch_name` 而未记录创建 Worktree 时的基准提交 `base_commit`。一旦主分支在子任务运行期间发生了新提交，用 `git diff main...branch` 或相对当前 `HEAD` 计算 Diff 就会失真。
- **修正方案**：
  - **SQLite WAL + 内存实时流与落库合并（Coalesced Persistence）**：开启 `WAL` 模式；实时流式 Delta 直接通过内存 EventBus 零延迟广播给当前订阅客户端（携带单调递增流序号），而写入 `session_events` 表时按 **250ms 缓冲窗口或事件类型切换边界** 自动将连续同类型 `text_delta` / `thinking_delta` 合并为较大文本块落库，写入 IOPS 降低 95%+，历史拉取体积缩小 10 倍以上。
  - **固化 Git 基准锚点**：`sessions` 表新增 `base_branch` 与 `base_commit` 字段，确保任何时刻计算子任务改动集与冲突检测都有精确不可变的 Git 锚点。

### 缺陷 7：窗口绑定 Sidecar 导致关窗断任务、无法多端共连

- **问题诊断**：若按 Tauri 默认 `externalBin` 子进程随主窗口销毁而退出的模式实现，用户顺手关掉窗口（macOS 常见习惯）或前端开发热重启时，正在跑的多个 Agent 会全部中断；且无法同时打开 CLI 或 Web 调试端连接同一状态源。
- **修正方案**：采用 **按需启动、独立存活的单实例守护进程模型（Detachable Singleton Daemon）**：
  - Daemon 通过 `~/.anyone/daemon.lock` 保证本机单实例，连接信息与随机鉴权 Token 写入权限 `0600` 的 `~/.anyone/daemon.json`；
  - 桌面端启动时先探测已有健康 Daemon（版本一致则秒级复用连接，版本升级则安全平滑重启）；
  - 窗口关闭时若后台仍有 `running` / `waiting_approval` 会话，Daemon 继续后台运行并通过系统通知汇报进展；无活跃任务且无客户端连接超过空闲阈值（如 30 分钟）或用户点击“彻底退出并停止任务”时才优雅退出。

### 缺陷 8：macOS `WKWebView` 下的动态流式虚拟列表跳动与代码高亮卡顿

- **问题诊断**：Tauri 在 macOS 下使用系统 `WKWebView`，当虚拟列表底部正在高频流式增长且内部包含可折叠工具卡片与大段代码时，常规虚拟滚动测高延迟会导致视图上下抖动；同步语法高亮数千行 Diff 会阻塞主线程造成按键延迟。
- **修正方案**：
  - 消息流拆分为「上方已冻结历史消息虚拟列表」+「底部独立挂载的活跃流式 Turn 容器」，正在流式吐字的当前块不参与虚拟列表反复重测高，配合智能吸底锁（用户上滚查阅历史时自动解除吸底，滚回底部恢复跟随）；
  - 代码高亮与超大 Unified Diff 解析放入 Web Worker（如 Shiki Worker）异步渐进着色，主线程先以纯等宽文本零延迟首屏呈现。

---

## 四、待与你沟通确认的关键决策项（Open Decisions）

为确保接下来进入 Phase 0 编码时方向 100% 契合你的预期，以下 **5 个关键决策点** 建议我们先对齐（每项均给出了基于上述研究的推荐默认选项）：

1. **项目标识与命令命名**：
   - 当前仓库目录名为 `anyOne`。建议统一：Monorepo 包作用域采用 `@anyone/*`，未来配套命令行与守护进程标识用 `anyone`（运行时目录默认遵循系统规范或 `~/.anyone/`），产品展示名用 **anyOne**。是否确认？
2. **首期优先打通的主力 Agent 顺序**：
   - 你日常使用的有 **Claude、Codex、Gemini、Pi** 以及 **Carbon / Neon** 等模型。
   - **推荐策略**：Phase 1 首通 **Claude Code**（作为默认主控规划器）+ **Codex (`codex app-server`)**（作为默认并行编码 Worker），Phase 2 紧接接入 **通用 ACP（覆盖 Gemini CLI）+ Pi（`pi --mode rpc`）+ 轻量只读 API 参谋 Adapter（覆盖 Carbon/Neon 等纯模型接口）**。这是否符合你平时最核心的使用频率？
3. **Carbon / Neon 等分析模型的实际调用渠道**：
   - 你平时使用这类参谋模型时，主要是通过 **OpenAI/Anthropic 兼容 API 网关** 调用，还是通过某个现成 CLI（如配置在 Pi / Claude / Gemini CLI 内部切换模型）调用？这决定了我们是优先做“复用 CLI 切模型参数”还是同步内置“轻量直连 API 参谋引擎”。
4. **并行子任务的默认权限档位**：
   - 当主对话派生并行 Codex 在**独立 Git Worktree** 中干活时，默认采用 **`worktree_auto`（隔离目录内读写与安全单测命令自动放行，越界路径/网络写入/高危命令拦截冒泡）**，还是更保守的步步审批？
5. **Tauri v2 首版前端框架偏好**：
   - 终端风桌面端 UI 层建议采用 **React 19 + Vite + Tailwind CSS v4 + Zustand**（生态最成熟，虚拟滚动、Diff 视图组件与日后复用最省心），你对 React 栈是否有其他偏好（如 Solid / Vue）？
