# 系统架构与协议权威规范（v0.2）

> 本文档是 `anyOne` 的**唯一权威技术架构规范**，已完整吸收 [01-product-vision.md](01-product-vision.md) 的产品闭环补全与 [02-architecture-review.md](02-architecture-review.md) 的工程审查修正。后续所有阶段的开发均以此规范为准。

---

## 1. 系统总体架构

```mermaid
flowchart TB
  subgraph Clients["表现层客户端 (无业务状态，可随时替换或并存)"]
    Desktop["apps/desktop (V1: Tauri v2 + 终端风 Web UI)"]
    SwiftApp["apps/macos-swift (Phase 4: SwiftUI + AppKit)"]
    CLI["anyone CLI / 浏览器调试端"]
  end

  subgraph Daemon["核心控制面: apps/daemon (Bun + TypeScript 独立常驻守护进程)"]
    WS["Local WebSocket RPC Server (JSON-RPC 2.0 + Token)"]
    Env["macOS Login Shell PATH 水合器 & 单实例锁"]
    TreeSM["Session Tree & Human-Lock 状态机"]
    Orchestrator["Orchestrator MCP 总线 (Streamable HTTP + stdio 桥)"]
    WT["Worktree 全生命周期管理器 (Bootstrap / Diff / Merge)"]
    DB["SQLite Store (WAL 模式 + 250ms 落库增量聚合)"]
    Pool["Stateful Agent Session Runtime Pool (并发信号量与看门狗)"]
  end

  subgraph Harnesses["底层 Agent 执行引擎 (BYOS 本机工具链 & 参谋接口)"]
    Claude["ClaudeRuntime (Claude Agent SDK / CLI)"]
    Codex["CodexRuntime (codex app-server stdio)"]
    ACP["AcpRuntime (Gemini CLI --acp 等)"]
    Pi["PiRuntime (pi --mode rpc)"]
    Advisor["ModelAdvisorRuntime (只读检索 + 兼容 API)"]
  end

  Desktop <-->|"ws://127.0.0.1:port/ws"| WS
  SwiftApp <-->|"URLSessionWebSocketTask"| WS
  CLI <-->|"Local WebSocket / IPC"| WS

  WS --> TreeSM
  TreeSM --> DB
  TreeSM --> WT
  TreeSM --> Pool
  Orchestrator <--> TreeSM
  Pool --> Claude
  Pool --> Codex
  Pool --> ACP
  Pool --> Pi
  Pool --> Advisor
  Claude -.->|"MCP: spawn / wait / report"| Orchestrator
```

### 核心架构不变式（Invariants）

1. **Daemon 唯一权威**：所有项目配置、父子会话树、子进程池、审批状态、Worktree 生命周期与持久化独占收敛于 `apps/daemon`。UI 层与 Tauri Rust 层保持极薄、无核心业务调度。
2. **协议语言无关与 Swift-Ready**：客户端与 Daemon 仅通过 Local WebSocket + JSON-RPC 2.0 通信；类型严格受 `packages/protocol` 约束，禁用 `any` 与无模式 `unknown`，全部采用扁平判别联合（`type`）与闭合递归类型 `JsonValue`。
3. **可脱离窗口存活（Detachable Lifecycle）**：Daemon 采用单实例锁独立保活，支持客户端热重连与关窗后台续跑，避免窗口生命周期误杀运行中的并行 Agent。
4. **有状态长连接池**：底层 Agent 会话采用长连接 Runtime 托管，支持多轮低延迟复聊、中途人工插话（Steer）、实时中断、双向审批与空闲超时自动休眠。

---

## 2. Monorepo 模块结构规划

```text
anyOne/
├── packages/
│   └── protocol/                   # 跨端唯一协议真相源（零平台依赖）
│       ├── src/
│       │   ├── json.ts             # 严格 JsonValue 与基础标量 Schema
│       │   ├── models.ts           # Project / Session / Worktree / TaskBrief / TaskReport
│       │   ├── events.ts           # NormalizedAgentEvent 与 TreeStateEvent 定义
│       │   ├── rpc.ts              # JSON-RPC 2.0 请求、响应、错误码与通知契约
│       │   └── schema-export.ts    # 导出标准 JSON Schema（供 Phase 4 Swift 代码生成）
│       └── package.json
├── apps/
│   ├── daemon/                     # 本地控制面守护进程（Bun 编译单文件可执行程序）
│   │   ├── src/
│   │   │   ├── index.ts            # CLI 入口（daemon 主服务模式 | mcp-stdio 桥接子模式）
│   │   │   ├── bootstrap/          # 单实例文件锁、随机 Token 生成、macOS Login PATH 水合
│   │   │   ├── server/             # WebSocket JSON-RPC 服务 + Streamable HTTP (/mcp, /health)
│   │   │   ├── db/                 # bun:sqlite (WAL)、Schema 迁移、落库流式合并写入器
│   │   │   ├── core/               # SessionTreeManager、HumanLock 协调器、并发队列、Watchdog
│   │   │   ├── worktree/           # Git Worktree 创建、Bootstrap 软链、基准 Diff、Merge/Cleanup
│   │   │   ├── mcp/                # 内置编排 MCP 工具集与角色权限过滤
│   │   │   └── providers/          # 两层式 Provider & SessionRuntime 实现
│   │   │       ├── types.ts        # AgentProvider 与 AgentSessionRuntime 接口
│   │   │       ├── claude/         # Claude Code 适配（外部 CLI 探测 + SDK/stream-json）
│   │   │       ├── codex/          # Codex app-server 双向 JSON-RPC 适配
│   │   │       ├── acp/            # 标准 ACP 适配（原生覆盖 gemini --acp 等）
│   │   │       ├── pi/             # Pi Coding Agent (--mode rpc) 原生适配
│   │   │       └── advisor/        # 轻量只读 API 参谋引擎（内置安全检索工具）
│   │   └── package.json
│   ├── desktop/                    # V1 独立桌面客户端（Tauri v2）
│   │   ├── src-tauri/              # 极薄 Rust：沉浸窗口、快捷键、系统通知、Daemon 探测拉起
│   │   └── src/                    # 极简终端美学前端（左侧父子会话树 + 右侧统一流/Diff/审批）
│   └── macos-swift/                # [Phase 4] 纯原生 macOS 客户端（SwiftUI + AppKit）
```

---

## 3. 守护进程启动、环境水合与安全握手

1. **环境水合（macOS GUI 兼容）**：
   - `daemon` 启动时若检测到非交互 GUI 启动环境，执行一次受控 Login Shell 环境采集（超时保护 2s），合并 `/opt/homebrew/bin`、`~/.local/bin`、`~/.bun/bin` 等用户路径，确保所有本地 CLI 与凭证可见。
2. **单实例发现与握手**：
   - 运行态目录默认位于 `~/.anyone/`（目录权限 `0700`）。
   - 获取 `~/.anyone/daemon.lock` 排他锁，绑定 `127.0.0.1` 随机空闲端口（或配置端口），生成 32 字节加密随机 `token`。
   - 原子写入 `~/.anyone/daemon.json`（权限 `0600`）并向 `stdout` 输出单行启动回执：
     ```json
     { "port": 54820, "token": "64-char-hex", "pid": 41920, "version": "0.1.0", "protocolVersion": 1 }
     ```
3. **客户端安全连接**：
   - 客户端读取 `~/.anyone/daemon.json`（若不存在或 `/health` 不可达则拉起 `daemon`），连接 `ws://127.0.0.1:<port>/ws`，并在首包或握手中校验 `Authorization` / `token` 及 `Origin` 白名单，阻断浏览器跨站 WebSocket 劫持（CSWSH）。

---

## 4. 核心数据模型（SQLite WAL Schema）

启动连接时强制执行：
```sql
PRAGMA journal_mode = WAL;
PRAGMA synchronous = NORMAL;
PRAGMA foreign_keys = ON;
PRAGMA busy_timeout = 5000;
```

### 核心表结构定义

```sql
-- 1. 项目工作区表
CREATE TABLE projects (
  id                  TEXT PRIMARY KEY,
  name                TEXT NOT NULL,
  root_path           TEXT NOT NULL UNIQUE,
  default_branch      TEXT NOT NULL DEFAULT 'main',
  worktree_config_json TEXT,                  -- Bootstrap 软链文件、初始化命令等配置
  max_concurrent      INTEGER NOT NULL DEFAULT 4,
  created_at          INTEGER NOT NULL,
  updated_at          INTEGER NOT NULL
);

-- 2. 层级会话表（树形状态机核心）
CREATE TABLE sessions (
  id                  TEXT PRIMARY KEY,
  project_id          TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  parent_session_id   TEXT REFERENCES sessions(id) ON DELETE SET NULL,
  root_session_id     TEXT NOT NULL,
  depth               INTEGER NOT NULL DEFAULT 0, -- 0=主对话, 1=子对话, 2=孙对话(受控上限)
  sort_order          INTEGER NOT NULL DEFAULT 0,
  role                TEXT NOT NULL,          -- 'main' | 'advisor' | 'worker'
  title               TEXT NOT NULL,
  provider_id         TEXT NOT NULL,          -- 'claude' | 'codex' | 'gemini-acp' | 'pi' | 'advisor:...'
  model               TEXT,
  provider_session_id TEXT,                   -- 底层 Harness 原生会话 ID，用于进程恢复
  permission_mode     TEXT NOT NULL,          -- 'read_only' | 'worktree_auto' | 'supervised'
  status              TEXT NOT NULL,          -- 'queued' | 'idle' | 'running' | 'waiting_approval' | 'completed' | 'error' | 'aborted'
  human_locked        INTEGER NOT NULL DEFAULT 0, -- 1 表示用户正在人工接管纠偏，暂挂自动回传父会话
  worktree_mode       TEXT NOT NULL,          -- 'shared' | 'isolated'
  worktree_path       TEXT NOT NULL,
  base_branch         TEXT,                   -- 创建隔离 Worktree 时的源分支
  base_commit         TEXT,                   -- 创建隔离 Worktree 时的精确基准 Commit SHA
  branch_name         TEXT,                   -- 隔离分支名，如 agent/s-8f3a21
  integration_status  TEXT,                   -- 'none' | 'pending_review' | 'merged' | 'conflict' | 'discarded'
  task_brief_json     TEXT,                   -- 父会话下发的结构化 TaskBrief
  task_report_json    TEXT,                   -- 回传给父会话的结构化 TaskReport
  usage_input_tokens  INTEGER NOT NULL DEFAULT 0,
  usage_output_tokens INTEGER NOT NULL DEFAULT 0,
  created_at          INTEGER NOT NULL,
  updated_at          INTEGER NOT NULL,
  archived_at         INTEGER
);
CREATE INDEX idx_sessions_project_root ON sessions(project_id, root_session_id, sort_order);
CREATE INDEX idx_sessions_parent ON sessions(parent_session_id);

-- 3. 标准化会话事件流表（经 250ms/块边界合并后落库，支持按 seq 增量重放）
CREATE TABLE session_events (
  seq                 INTEGER PRIMARY KEY AUTOINCREMENT,
  session_id          TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
  turn_id             TEXT,
  event_type          TEXT NOT NULL,
  payload_json        TEXT NOT NULL,
  created_at          INTEGER NOT NULL
);
CREATE INDEX idx_events_session_seq ON session_events(session_id, seq);

-- 4. 待决权限审批表（驱动左侧树实时冒泡计数与一键跳转）
CREATE TABLE pending_approvals (
  id                  TEXT PRIMARY KEY,
  session_id          TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
  call_id             TEXT,
  risk_category       TEXT NOT NULL,          -- 'file_write_outside' | 'shell_exec' | 'git_mutation' | 'network'
  tool_name           TEXT NOT NULL,
  summary             TEXT NOT NULL,
  input_json          TEXT NOT NULL,
  status              TEXT NOT NULL,          -- 'pending' | 'approved' | 'denied' | 'canceled'
  decision_reason     TEXT,
  created_at          INTEGER NOT NULL,
  resolved_at         INTEGER
);
CREATE INDEX idx_approvals_pending ON pending_approvals(status, session_id);
```

---

## 5. 客户端与 Daemon 协议契约（`packages/protocol`）

### 5.1 严格 JSON 基础类型（Swift 6 `Codable & Sendable` 友好）

```typescript
export type JsonPrimitive = string | number | boolean | null;
export type JsonValue = JsonPrimitive | JsonValue[] | { readonly [key: string]: JsonValue };
export type JsonObject = { readonly [key: string]: JsonValue };
```

### 5.2 双通道订阅模型

1. **全局轻量树通道（连接建立并鉴权后默认推送）**：
   - 仅推送节点拓扑与状态摘要：`tree.project_updated`、`tree.session_upserted`、`tree.approval_Summary_changed`。
   - 后台 5 个子 Agent 并发高频吐字时，此通道**零文本 Delta 流量**。
2. **焦点会话实时流通道（单会话或多栏按需订阅）**：
   - 客户端调用 `session.subscribe({ sessionId, afterSeq })`；
   - Daemon 先补齐 SQLite 中 `seq > afterSeq` 的已持久化事件与内存未刷盘缓冲块，随后实时推送该会话的 `session.stream_event`。

### 5.3 核心 RPC 方法矩阵

| 领域 | 方法名 | 说明 |
| :--- | :--- | :--- |
| **系统与能力** | `system.handshake` / `provider.list` | 协议版本校验、探测本机可用 CLI / 模型与登录状态 |
| **项目管理** | `project.list` / `project.create` / `project.update` / `project.delete` | 注册本地 Git 仓库与并发/Worktree Bootstrap 配置 |
| **会话树** | `tree.getSnapshot` / `session.create` / `session.archive` / `session.abort` | 获取完整项目父子树快照、手动新建会话、中断会话（含可选级联终止子会话） |
| **流与交互** | `session.subscribe` / `session.unsubscribe` / `session.getEvents` | 焦点会话增量订阅、分页向上加载更早历史消息 |
| **输入与接管** | `turn.send` / `session.setHumanLock` / `session.releaseToParent` | 发送消息/运行中插话纠偏、显式锁定或释放子会话向父会话的自动交付 |
| **权限审批** | `approval.listPending` / `approval.resolve` | 查询所有未决审批（支持 Cmd+Shift+A 跳转）、批准或附理由拒绝 |
| **Worktree 闭环** | `worktree.getDiff` / `worktree.integrate` / `worktree.openExternal` / `worktree.cleanup` | 基于 `base_commit` 提取 Diff、执行 Apply/Squash/Merge 合流、在外部终端/编辑器打开、安全清理 |

### 5.4 标准化事件枚举（`NormalizedAgentEvent`）

```typescript
export type NormalizedAgentEvent =
  | { type: 'user_message'; messageId: string; text: string; byHumanSteer: boolean }
  | { type: 'thinking_delta'; itemId: string; delta: string }
  | { type: 'text_delta'; itemId: string; delta: string }
  | { type: 'tool_call_started'; callId: string; toolName: string; title: string; input: JsonValue }
  | { type: 'tool_call_updated'; callId: string; outputDelta: string }
  | { type: 'tool_call_completed'; callId: string; output: string; isError: boolean; durationMs: number }
  | { type: 'file_diff_emitted'; callId: string; filePath: string; unifiedDiff: string }
  | { type: 'approval_requested'; approvalId: string; toolName: string; summary: string; riskCategory: string; input: JsonValue }
  | { type: 'approval_resolved'; approvalId: string; decision: 'approve' | 'deny'; reason: string | null }
  | { type: 'subagent_spawned'; childSessionId: string; role: 'advisor' | 'worker'; providerId: string; title: string; worktreePath: string }
  | { type: 'subagent_settled'; childSessionId: string; status: 'completed' | 'error' | 'aborted'; summary: string }
  | { type: 'turn_completed'; turnId: string; inputTokens: number | null; outputTokens: number | null }
  | { type: 'system_notice'; level: 'info' | 'warn' | 'error'; code: string; message: string };
```

---

## 6. 父子 Agent 编排总线（Orchestrator MCP）

### 6.1 注入与传输机制

- 支持两种等价接入方式，由各 Provider Adapter 自动选择最稳方式注入：
  1. **Streamable HTTP**：`http://127.0.0.1:<port>/mcp`（携带会话专属短期签发凭证）；
  2. **本地 `stdio` 桥接子模式**：`anyone-daemon mcp-stdio --session <id>`（零额外依赖，兼容一切仅支持命令行 `stdio` MCP 的 CLI）。
- **按深度裁剪工具集**：
  - 深度 `0`（主对话）：挂载完整编排工具集；
  - 深度 `>= 1`（参谋/执行子对话）：默认仅挂载 `submit_task_report`（防止递归派生风暴）。

### 6.2 暴露给主控 Agent 的核心工具

1. **`list_available_agents()`**
   - 返回当前本机已就绪的 `providerId`、可用模型、角色定位（`coordinator` / `advisor` / `worker`）与当前项目并发余量。
2. **`spawn_subagent(params)`**
   - 入参：`title`、`role`（`advisor` | `worker`）、`providerId`、`model?`、`worktreeMode`（`advisor` 强制 `shared` + `read_only`；`worker` 默认 `isolated` + `worktree_auto`）、结构化 `brief: TaskBrief`。
   - 行为：立即在会话树挂载子节点；若为 `isolated`，创建独立分支 `agent/<short-id>` 与 Worktree、记录 `base_commit`、执行 Bootstrap 软链；投入并发池立即或排队启动；秒级返回 `{ childSessionId, status, branchName, worktreePath }`，支持单轮并发调用多次。
3. **`wait_subagents({ sessionIds, timeoutSec = 90 })`**
   - **有界阻塞等待 + 进度心跳**：在全部目标子会话进入终态（且 `human_locked === 0`）或达到 `timeoutSec` 时返回。
   - 返回结构：`{ allSettled: boolean, settled: TaskReport[], active: ActiveProgressSummary[] }`。若某子会话正处于 `human_locked`（用户人工插话重改中），在 `active` 中明确告知主对话“用户正在人工协同调整该子会话”，避免提前收割。
4. **`get_subagent_status({ sessionId })`**
   - 非阻塞查看子会话实时进展、最近工具活动与未决审批状态。
5. **`send_to_subagent({ sessionId, message })`**
   - 主对话审阅 `TaskReport` 或 Diff 后如需追问、补充约束或要求修复单测，直接复用该子会话上下文与既有 Worktree 追加新一轮执行。
6. **`inspect_subagent_diff({ sessionId, statOnly? })`**
   - 主对话按需读取子会话 Worktree 相对 `base_commit` 的变更统计或指定文件 Diff，用于验收把关。

---

## 7. 两层式 Provider & SessionRuntime 适配层

```typescript
export interface AgentProvider {
  readonly id: string;
  readonly kind: 'full_harness' | 'model_advisor';
  probe(env: Record<string, string>): Promise<ProviderAvailability>;
  createRuntime(init: SessionRuntimeInit): Promise<AgentSessionRuntime>;
}

export interface AgentSessionRuntime {
  readonly providerSessionId: string | null;
  runTurn(input: TurnInput, callbacks: RuntimeCallbacks, signal: AbortSignal): Promise<TurnResult>;
  steer?(message: string): Promise<void>; // 支持运行中动态注入纠偏指令的 Harness
  dispose(): Promise<void>;
}
```

### 各主力执行器接入矩阵

| 目标对象 | 接入协议与通道 | 关键工程要点 |
| :--- | :--- | :--- |
| **Claude Code** | `@anthropic-ai/claude-agent-sdk`（显式绑定本机 `claude` 路径）或 `@agentclientprotocol/claude-agent-acp` | 直接复用 `claude auth login` 本地订阅态；通过 `canUseTool` 回调精准对接 Daemon 分级权限与审批队列 |
| **Codex** | `codex app-server --listen stdio://`（双向 JSON-RPC） | 原生支持持久化 Thread、Turn 流、文件变更 Diff 与 `requestApproval` 反向拦截，最适合高并发隔离编码 |
| **Gemini CLI** | 官方原生 `gemini --acp`（`@agentclientprotocol/sdk`） | 标准 ACP `session/new`、`session/load` 与 `mcpServers` 注入，同一 `AcpRuntime` 可扩展其他 ACP 兼容工具 |
| **Pi** | 原生 `pi --mode rpc`（JSONL over stdio）及 ACP 兼容 | 进程常驻极轻，响应延迟低，可灵活切换其内部配置的多家模型 |
| **Carbon / Neon 等参谋模型** | 内置 `ModelAdvisorRuntime`（兼容 API + Daemon 受控只读检索工具） | 无需外部重型 CLI，强制只读沙盒边界，毫秒级启动完成方案对比与深度架构审查 |

---

## 8. 表现层性能指标与交互基线

- **启动与切流预算**：桌面窗口冷启动可见 `< 400ms`；左侧目录树节点上下切换首屏渲染历史快照 `< 32ms`（零过渡动画）。
- **并发吞吐稳定性**：后台同时运行 4~6 个高频输出子 Agent 时，前台 UI 主线程帧率稳定 `60fps`/`120fps`（ProMotion），前台输入框键入零掉帧。
- **流式视图分层**：已完成历史消息走虚拟滚动并冻结 Markdown AST；当前活跃流式块独立挂载于底部容器，按 `16ms` `rAF` 批量刷新；代码块高亮与 Diff 解析交由 Web Worker 异步执行。
