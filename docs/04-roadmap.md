# 分阶段研发路线图与验收标准

为保证架构稳固、每一步均可独立验证并尽早投入日常自用，研发严格划分为 5 个递进阶段。每个阶段完成后均须通过真实验收标准再进入下一阶段。

---

## Phase 0：契约先行与守护进程地基（Foundation & Protocol）

### 目标
立住跨语言协议唯一真相源与本地独立守护进程骨架，跑通数据库、环境水合、安全握手与双通道订阅闭环。

### 核心交付物
- `packages/protocol`：完整定义 `JsonValue`、数据模型、JSON-RPC 2.0 协议、标准化事件流与 JSON Schema 自动导出脚本。
- `apps/daemon` 基础底座：
  - 单实例文件锁（`daemon.lock`）、随机 Token 握手（`daemon.json`）、macOS Login Shell `PATH` 水合；
  - `bun:sqlite` WAL 初始化、Schema 迁移、250ms/块边界流式事件合并落库器；
  - WebSocket JSON-RPC 服务端（全局轻量树订阅 + 焦点会话 `afterSeq` 游标增量订阅）。

### 验收标准（DoD）
- `bun test` 覆盖：断线后携带 `afterSeq` 重连零丢失补齐增量事件、多客户端并发订阅隔离、非法 Token/跨站 Origin 连接被拒绝、协议成功导出无 `any/unknown` 的标准 JSON Schema。

---

## Phase 1：主力双引擎（`claude` + `codex`）全链路闭环（Vertical Slice）

### 目标
率先打通本机 `claude` 与 `codex`（`codex app-server`）有状态长连接 Runtime，验证从发消息、流式事件、`worktree_auto` 分级权限拦截审批到会话恢复的端到端闭环。

### 核心交付物
- `ClaudeRuntime`（绑定本机 `claude`）与 `CodexRuntime`（基于 `codex app-server generate-ts` 生成类型对接）有状态会话池管理。
- 分级权限引擎（`read_only` / `worktree_auto` / `supervised`）与 `pending_approvals` 拦截回调。
- `apps/desktop` Web 调试视图基座（React 19 + Tailwind CSS v4 + Zustand）：项目注册、会话创建、流式对话展示、内联 Y/N 审批交互。

### 验收标准（DoD）
- 使用本机既有登录态分别驱动 `claude` 与 `codex` 完成多轮编码对话与运行中插话；
- 触发越界写文件或敏感命令时准确挂起并冒泡审批，批准/拒绝后底层正常继续或中止；
- 重启客户端与重启 Daemon 后，历史对话完整回放且续聊上下文不断裂。

---

## Phase 2：主控编排流水线、`agy` + `pi` 接入与两级合流闭环（Core Differentiation）

### 目标
接入本机 `agy`（承载 Carbon / Neon / Hydrogen 等模型）与 `pi`（`--mode rpc`），完整跑通四泳道核心研发闭环：**人类说需求 → `claude` 主控与 `agy (Neon)` 双盲独立出方案并归因合成 → `waiting_decision` 人类拍板 → 审交互文案 → 发派活单给隔离 Worktree `codex` 写后端 + 主控自主合流写前端跑测试 → 最多 2 轮独立审查流水线**。

### 核心交付物
- `AgyRuntime`（`agy acp --process-per-session` / `stream-json`）与 `PiRuntime`（`pi --mode rpc` + 零污染 `pi-bridge.mjs`）。
- 本地结构化产物交换目录（`~/.anyone/sessions/<root-id>/artifacts/`）与可配置 **Orchestration Playbook**（角色-模型映射与 `maxReviewRounds = 2` 硬护栏）。
- 极简控制总线（MCP 与 `anyone` CLI 同构暴露 `dispatch_agent`、`wait_agents`、`followup_agent`、`integrate_worktree`、`request_human_decision`）。
- 两级 `WorktreeManager`：特性工作区与子派活单 Worktree 创建、Bootstrap 软链、主控特性内自主合流、未合并防误删保护。

### 验收标准（DoD）
- 端到端实测：用户仅在主控对话输入需求并拍板一次，主控自动完成与 `agy (Neon)` 的双盲方案合成、向 `codex` 下发后端文件派活单、自主吸收子 Worktree 改动联调测试，并走完受 2 轮上限保护的独立审查闭环；全过程长文本通过本地 `artifacts/` 交换且对全局配置零污染。

---

## Phase 3：Tauri v2 独立桌面壳与终端级性能打磨（Daily-Driver Polish）

### 目标
交付独立可安装、全键盘流、高帧率跟手的 macOS（及跨平台）极简桌面端，达到日常重度自用水准。

### 核心交付物
- `apps/desktop` Tauri v2 集成：`titleBarStyle: "Overlay"` 沉浸窗口、按需探测/拉起 Detachable Daemon、系统级审批/完成通知、全局唤起快捷键。
- 左侧目录树总控视图：树状连接线、实时状态指示灯、向上冒泡的未决审批徽标、`Cmd+Shift+A` 秒跳下一个待审批节点。
- 右侧高性能工作区：`16ms` rAF 流式缓冲、历史块虚拟列表 + 底部活跃块分离防抖、Web Worker 异步语法高亮、**合成方案与代码 Diff 的行级多点批注打包回传（Batch Line Review）**、`Cmd+K` 命令面板与一键在外部终端/编辑器打开当前 Worktree。
- 守护进程高并发打磨：空闲会话子进程自动休眠与透明唤醒（Idle Runtime Hibernation）、APFS `cp -c` Worktree 秒级克隆、Bun 单文件编译（含 `$bunfs` 兼容验证）与 `.app` 脱离终端冷启动全链路验证。

### 验收标准（DoD）
- 直接双击打包后的 `.app`（不经终端启动）能正确识别本机所有 Agent CLI 与 Git；
- 后台 4 个子 Agent 并发高频输出时，左侧树秒切焦点 `< 32ms`、输入框打字与滚动无卡顿；关闭窗口后台运行中任务不中断，重开窗口秒级恢复现场。

---

## Phase 4：macOS 原生 Swift 客户端演进（Native Evolution）

### 目标
在不改动 `apps/daemon` 一行业务逻辑的前提下，基于 `packages/protocol` 导出的协议 Schema 构建纯原生 macOS 界面层，压榨极致原生内存与系统融合体验。

### 核心交付物
- `apps/macos-swift`：Swift 6（Strict Concurrency）+ SwiftUI 窗口骨架与原生侧边目录树 + AppKit 高性能流式文本/Diff 视图。
- 基于 JSON Schema 的 Swift `Codable & Sendable` 协议模型自动化同步链路。
- 内嵌同一 `anyone-daemon` 二进制与 `URLSessionWebSocketTask` 客户端复用。

### 验收标准（DoD）
- Swift 客户端与 Tauri/Web 客户端可同时或交替连接同一个本地 Daemon 实例，会话树、实时流与审批状态 100% 同步一致。
