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

## Phase 1：单 Agent 全链路跑通与权限闭环（Vertical Slice）

### 目标
打通主力协调者（Claude）与主力执行者（Codex）的有状态 Runtime 接入，验证从发消息、流式事件、分级权限拦截审批到进程重启恢复的端到端体验。

### 核心交付物
- `ClaudeRuntime` 与 `CodexRuntime`（`codex app-server`）有状态会话池管理（含空闲休眠与 `provider_session_id` 恢复）。
- 分级权限引擎（`read_only` / `worktree_auto` / `supervised`）与 `pending_approvals` 拦截回调。
- 极简调试前端（随后无缝演进为 `apps/desktop` 视图层）：项目注册、会话创建、流式对话展示、内联 Y/N 审批交互。

### 验收标准（DoD）
- 使用本机既有订阅登录态分别驱动 Claude 与 Codex 完成多轮真实编码对话；
- 触发越界写文件或敏感命令时准确挂起并冒泡审批，批准/拒绝后底层 Harness 正常继续或中止；
- 重启客户端甚至重启 Daemon 后，历史对话完整回放且续聊上下文不断裂。

---

## Phase 2：父子编排总线、Worktree 全闭环与多模型扩展（Core Differentiation）

### 目标
跑通产品最核心的差异化场景：**主对话对齐需求 → 拉起参谋子对话分析方案 → 拆解并派生多个隔离 Worktree 子对话并行编码 → 人工随时切入接管 → Diff 审阅与代码合流**。

### 核心交付物
- `WorktreeManager`：隔离分支创建、`base_commit` 锚定、`.env*` Bootstrap 软链、Unified Diff 提取、Apply/Squash/Merge 合流与未合并防误删保护。
- `Orchestrator MCP`（Streamable HTTP + `mcp-stdio` 双模桥）：实现 `list_available_agents`、`spawn_subagent`、有界 `wait_subagents`（含进度心跳）、`send_to_subagent`、`inspect_subagent_diff` 以及深度/并发信号量护栏。
- 人机控制权协调（`human_locked`）：人工插话期间挂起自动回传，支持一键交回主对话。
- 扩展 `AcpRuntime`（接入 Gemini CLI `--acp`）、`PiRuntime`（`pi --mode rpc`）与轻量只读 `ModelAdvisorRuntime`。

### 验收标准（DoD）
- 端到端实测：Claude 主对话调用参谋模型评审方案后，单轮并发派生 2 个 Codex 在独立 Worktree 中修改不同模块，中途人工切入其中一个子对话插话纠偏并审批命令，最终两个子对话向主对话回传干净 `TaskReport` 并成功合流至目标分支。

---

## Phase 3：Tauri v2 独立桌面壳与终端级性能打磨（Daily-Driver Polish）

### 目标
交付独立可安装、全键盘流、高帧率跟手的 macOS（及跨平台）极简桌面端，达到日常重度自用水准。

### 核心交付物
- `apps/desktop` Tauri v2 集成：`titleBarStyle: "Overlay"` 沉浸窗口、按需探测/拉起 Detachable Daemon、系统级审批/完成通知、全局唤起快捷键。
- 左侧目录树总控视图：树状连接线、实时状态指示灯、向上冒泡的未决审批徽标、`Cmd+Shift+A` 秒跳下一个待审批节点。
- 右侧高性能工作区：`16ms` rAF 流式缓冲、历史块虚拟列表 + 底部活跃块分离防抖、Web Worker 异步语法高亮与交互式 Diff 审阅面板、`Cmd+K` 命令面板与一键在外部终端/编辑器打开当前 Worktree。
- Bun 单文件 Daemon 编译（含 `$bunfs` 兼容验证）与 `.app` 脱离终端冷启动全链路验证。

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
