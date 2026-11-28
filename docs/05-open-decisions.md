# 架构与产品决策台账（已锁定基线 & 待确认事项）

本文档集中维护 `anyOne` 在方案设计阶段**已拍板锁定的核心决策**与**待进一步沟通确认的开放问题**，作为后续启动开发前的唯一核对清单。

---

## 一、已确认锁定的核心决策（Locked Decisions）

| 编号 | 决策领域 | 已锁定结论 | 关联权威文档 |
| :--- | :--- | :--- | :--- |
| **D-01** | **项目与运行态命名** | 产品名 **anyOne**，Monorepo 作用域 `@anyone/*`，守护进程与 CLI 命令名 `anyone`，本地运行态目录 `~/.anyone/` | [03-architecture-spec.md](03-architecture-spec.md) |
| **D-02** | **底层架构主路线** | 采纳 **协议化无头控制面（ACP / JSON-RPC / SDK）**，放弃重型 PTY 终端仿真套壳；保持控制面（`apps/daemon`）与表现层彻底解耦，协议严格 Swift-Ready | [0001-control-plane-over-pty.md](adr/0001-control-plane-over-pty.md)<br>[protocol-vs-pty-mux.md](research/protocol-vs-pty-mux.md) |
| **D-03** | **主力引擎与模型归属** | 直连本机四大原生 Agent 服务：**`claude`、`codex`、`agy`、`pi`**；所有模型（含 `agy` 下的 Carbon / Neon / Hydrogen 等）均在各自原生 Agent 内运行，不自造直连 API 工具循环 | [02-architecture-review.md](02-architecture-review.md) |
| **D-04** | **端到端主控协同范式** | **单入口主控负责制**：用户日常仅面向主控对话抓「说需求」与「拍板」（`waiting_decision`）；主控按可配置 **Playbook** 自动编排双盲独立方案、审交互文案、后端派活单、自主联调测试与最多 2 轮独立代码审查 | [01-product-vision.md](01-product-vision.md) |
| **D-05** | **子代理分层边界** | **微检索留内、跨模与派活上树**：主控秒级同构只读搜索留在自身节点内部折叠；独立方案、审交互文案、后端派活单、PR 独立审查强制走外层控制面并在左侧会话树生成阶段子节点 | [02-architecture-review.md](02-architecture-review.md) |
| **D-06** | **控制流与数据流分离** | 仅 5 个轻量调度信号走极简 MCP（同构暴露 `anyone` CLI）；长篇方案、设计稿、派活单与回执正文一律通过 `~/.anyone/sessions/<root-id>/artifacts/` 本地文件直接读写交换 | [03-architecture-spec.md](03-architecture-spec.md) |
| **D-07** | **零全局配置污染** | 编排工具与沙盒策略仅通过单会话临时参数挂载（`claude --mcp-config`、`codex -c`、`agy acp/--settings`、`pi -e pi-bridge.mjs`），绝不修改用户全局 CLI 配置或污染项目 Git 工作树 | [02-architecture-review.md](02-architecture-review.md) |
| **D-08** | **分级权限与两级合流** | 参谋与审查强制 `read_only`，隔离派活单默认 `worktree_auto`；开发期子任务 Worktree 由主控验收后自主合入特性分支，交付期 PR 走 `maxReviewRounds = 2` 硬护栏流水线 | [03-architecture-spec.md](03-architecture-spec.md) |
| **D-09** | **首版桌面端技术栈** | **Bun + TypeScript** 独立常驻可分离守护进程 + **Tauri v2 + React 19 + Vite + Tailwind CSS v4 + Zustand**（Phase 4 预留纯原生 `apps/macos-swift`） | [0002-detachable-bun-daemon-and-swift-ready-rpc.md](adr/0002-detachable-bun-daemon-and-swift-ready-rpc.md) |

---

## 二、待确认与可继续探讨的事项（Open Questions）

以下事项不影响核心控制面架构根基，但在细化 Playbook 规范与 UI 审阅交互前值得与你对齐偏好（每项均附推荐默认方案）：

### Q-01：交付期自动流水线（`开合并请求 → 合并 → 发布 → 核实线上`）的外部工具链衔接
- **背景**：四泳道流程图底部定义了开合并请求后经最多 2 轮 Codex 审查、自动检查、合并、发布直到核实线上的完整闭环；不同项目的托管平台与发布方式存在差异（如 GitHub `gh pr` + GitHub Actions 自动部署 vs GitLab `glab` vs 本地部署脚本 + 线上健康检查接口/日志 CLI）。
- **推荐默认方案**：不在 Daemon 硬编码某一家 CI/发布平台，而是在项目级 Playbook（`.anyone/playbook.json`）中提供标准化的**交付钩子槽位（Delivery Hooks / Commands）**——默认适配 `gh` CLI（建 PR、查 Checks 状态、合并 PR），并支持按项目声明可选的 `deployCommand` 与 `verifyInstructions`（供主控在发布后执行线上核实，失败自动告警冒泡）。
- **待你确认**：你日常主力项目的代码托管、CI 发布与“查线上/核实线上”最常用的具体工具或链路是什么？是否需要针对某套固定工作流做开箱即用预设？

### Q-02：从 Orca 提炼的「方案 / Diff 行级多点批注打包回传」交互优先级
- **背景**：在你的工作流中，「方案拍板」是最关键的人类介入节点。有时主控合成的方案整体 85% 满意，但有 3~4 处细节你想针对具体段落提修改意见；如果在底部普通聊天框逐条描述位置比较费劲。Orca 广受好评的 `Annotate Diff` 支持直接在文档/代码具体行旁打多条批注，攒齐后一键打包发回给主控一次性改完。
- **推荐默认方案**：在右侧工作区的「合成方案审阅视图」与「Diff 视图」中纳入**行级批注暂存栏（Batch Line Review）**——无意见时一键「拍板通过」，有局部意见时直接在对应段落/代码行旁写批注并一键打包提交给主控修订。
- **待你确认**：这种「段落/行级打批注 + 一键打包回传主控」的拍板交互是否契合你的习惯，是否纳入首版桌面 UI（Phase 3）核心体验？

### Q-03：混合架构边界 —— 是否需要预留「轻量伴生终端 / `OSC 7501` 观测窗格」？
- **背景**：经对比研究确认，`anyOne` 的多 Agent 编排主干应坚定走 **ACP / JSON-RPC 协议化无头路线**；同时，开发联调时偶尔存在运行常驻 `dev server` 或临时使用尚未支持协议接口的长尾 CLI 的场景。
- **推荐默认方案**：
  - **Phase 1~3 保持极简纯粹**：不内嵌 `xterm.js` 终端模拟器，省去多实例终端内存开销，统一提供快捷键一键在外部原生终端（如你已安装的 Otty）中直达对应 Worktree；
  - **协议层预留正交扩展位**：若日后确有内置查看 `dev server` 或挂载纯 TUI 工具的需求，再以正交隔离的伴生面板（仅用 `OSC 7501` 做单向状态指示灯，严禁向 PTY 自动盲注指令编排）接入。
- **待你确认**：首版完全不内嵌终端面板、直接联动外部 Otty 终端，是否完全满足你的使用预期？

### Q-04：多路并发撞上订阅配额限流（HTTP 429 / Quota Exhausted）时的处理策略
- **背景**：Orca 等多 Agent 工具的高频实战痛点之一，是并行派单或高频审查时触发单一订阅账号的短时限流或额度耗尽。
- **推荐默认方案**：采用 **「同引擎退避重试优先 + 绝不静默降档」** 策略——短时速率限制（Rate Limit）由 Daemon 自动按 `retry-after` 退避等待；若遇配额耗尽（Quota Exhausted），立即将节点标为需要关注并在主控侧提示你（或按你在 Playbook 中显式配置的备选同档位模型切换），绝不擅自静默降级为低能力小模型以免影响代码质量。
- **待你确认**：是否认同“严禁静默降档，配额耗尽时按预设同级备选提示或交你确认”？
