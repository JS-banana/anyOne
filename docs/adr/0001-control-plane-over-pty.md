# ADR-0001：直连底层 Agent Harness 控制面而非 PTY 终端仿真套壳

- **状态**：已采纳（Accepted）
- **日期**：2026-11-28

## 背景

项目最初构想做一个独立安装、具备纯粹终端手感的多 Agent 管理软件，曾参考 `otty.sh`、`tw93/Kaku`、`cmux`、`rsml/forge` 等方案。这类传统多 Agent 终端的通用做法是：内置终端仿真引擎（如 `libghostty`、`xterm.js`、Alacritty VT 解析器或 WezTerm 内核），通过 PTY（伪终端）运行 `claude`、`codex`、`gemini`、`pi` 等 CLI 工具，并依赖终端转义序列（如 OSC 9/777/7501）或输出正则匹配来感知状态。

与此同时，新一代 Agent CLI（Claude Code、Codex、Gemini CLI、Pi）内部均已演进为「**底层执行引擎（Harness）+ 表层官方 TUI**」的两层结构，并原生暴露了结构化通信接口（Claude Agent SDK / `stream-json`、`codex app-server` JSON-RPC、`gemini --acp`、`pi --mode rpc` 及通用 ACP 协议）。

## 备选方案

1. **方案 A（PTY 终端仿真壳）**：嵌入 `libghostty` 或 `xterm.js`，在各个面板中直接渲染各家 CLI 的原生 TUI。
2. **方案 B（直连 Harness 结构化协议控制面，T3 Code 同源思路）**：绕过各家表层 TUI，由本地 Daemon 通过 SDK / stdio JSON-RPC / ACP 直连各 Agent 底层 Harness，将输出归一化为统一结构化事件流，由我们自己的客户端统一渲染对话、工具卡片、Diff 与审批交互。

## 决策

采纳 **方案 B：直连底层 Agent Harness 结构化协议控制面**。应用定位为“具备极简终端美学与全键盘流体验的独立多 Agent 编排工作台”，而非通用 VT100 终端模拟器。

## 理由与影响

### 正向收益
1. **省去 80% 终端底层泥潭**：无需自研或深度维护 VT 解析、字体光栅化、复杂 IME 输入法桥接与嵌套 TUI 重绘兼容。
2. **精准的状态机与审批控制**：直接获得协议级 `thinking_delta`、`tool_call`、`approval_requested`、`turn_completed` 事件，左侧父子会话树状态 100% 精准，彻底告别 OSC 序列猜测与终端脏字符清洗。
3. **父子编排结果干净闭环**：子 Agent 完成后，Daemon 可直接提取干净的结构化结论与 Git Diff 摘要回传给主 Agent，不污染主会话上下文。
4. **多端天然统一**：不同 Agent 在同一套极简 UI 与快捷键体系下工作，且同一套 JSON 事件流天然兼容桌面端、Web 端与未来原生 Swift 客户端。

### 代价与应对
- **需维护轻量 Provider Adapter 适配层**：通过“核心主力原生 Adapter（Claude / Codex / Pi）+ 通用标准 `AcpAdapter`（覆盖 Gemini CLI 及其他 ACP 兼容工具）+ 轻量 API 参谋 Adapter”收敛维护面。
- **不包含内置完整交互式 Shell**：首版通过“一键在系统主力终端（如 Otty / Ghostty）打开当前 Worktree”满足临时敲原生命令的需求，后续视真实高频需求再决定是否挂载可选轻量 Shell 抽屉。
