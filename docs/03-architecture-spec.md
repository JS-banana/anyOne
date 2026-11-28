# 系统架构与协议权威规范（v0.3）

> 本文档是 `anyOne` 的**唯一权威技术架构规范**，已融合 [01-product-vision.md](01-product-vision.md) 的产品闭环、[02-architecture-review.md](02-architecture-review.md) 的审查修正，以及本机四大主力服务（`claude`、`codex`、`agy`、`pi`）的实测接口研究与基线决策。

---

## 1. 系统总体架构

```mermaid
flowchart TB
  subgraph Clients["表现层客户端 (无业务状态，可随时替换或并存)"]
    Desktop["apps/desktop (V1: Tauri v2 + React 19 + Tailwind v4 + Zustand)"]
    SwiftApp["apps/macos-swift (Phase 4: SwiftUI + AppKit)"]
    CLI["anyone CLI / 浏览器调试端"]
  end

  subgraph Daemon["核心控制面: apps/daemon (Bun + TypeScript 独立常驻守护进程)"]
    WS["Local WebSocket RPC Server (JSON-RPC 2.0 + Token)"]
    Env["macOS Login Shell PATH 水合器 & 单实例锁 (~/.anyone/)"]
    TreeSM["Session Tree & Human-Lock 状态机"]
    Orchestrator["Orchestrator MCP 总线 (Streamable HTTP /mcp + mcp-stdio 桥)"]
    WT["Worktree 全生命周期管理器 (Bootstrap / Diff / Integrate)"]
    DB["SQLite Store (WAL 模式 + 250ms 落库增量聚合)"]
    Pool["Stateful Agent Session Runtime Pool (并发信号量与看门狗)"]
  end

  subgraph Harnesses["本机原生 Agent 服务层 (BYOS 订阅与自家模型路由)"]
    Claude["ClaudeRuntime (Claude Agent SDK / stream-json)"]
    Codex["CodexRuntime (codex app-server --listen stdio://)"]
    Agy["AgyRuntime (agy acp --process-per-session / stream-json)"]
    Pi["PiRuntime (pi --mode rpc -e pi-bridge.mjs)"]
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
  Pool --> Agy
  Pool --> Pi
  Claude -.->|"零污染临时挂载 MCP"| Orchestrator
  Agy -.->|"零污染临时挂载 MCP"| Orchestrator
```

### 核心架构不变式（Invariants）

1. **Daemon 唯一权威**：所有项目配置、父子会话树、子进程池、审批状态、Worktree 生命周期与持久化独占收敛于 `apps/daemon`。UI 层与 Tauri Rust 层保持极薄、无核心业务调度。
2. **职责（Role）与引擎（Provider）正交**：`main`（主控）、`advisor`（只读参谋）、`worker`（隔离执行）三种职责可自由绑定任意本机原生 Agent 服务（`claude`、`codex`、`agy`、`pi`），所有模型（如 Claude Opus/Sonnet、OpenAI Codex、Antigravity Carbon/Neon/Hydrogen 等）均在各自原生 Agent 内调度运行。
3. **零全局配置污染**：编排工具与权限网关仅通过单会话命令行参数、ACP 握手负载或运行时临时 Extension 注入，严禁修改用户本机全局 Agent 配置或在项目 Git 工作树内遗留脏配置文件。
4. **协议语言无关与 Swift-Ready**：客户端与 Daemon 仅通过 Local WebSocket + JSON-RPC 2.0 通信；类型严格受 `packages/protocol`（`@anyone/protocol`）约束，禁用 `any` 与无模式 `unknown`，全部采用扁平判别联合（`type`）与闭合递归类型 `JsonValue`。
5. **可脱离窗口存活（Detachable Lifecycle）**：Daemon 采用单实例锁独立保活，支持客户端热重连与关窗后台续跑。

---

## 2. Monorepo 模块结构规划

```text
anyOne/
├── packages/
│   └── protocol/                   # @anyone/protocol：唯一协议真相源（零平台依赖）
│       ├── src/
│       │   ├── json.ts             # 严格 JsonValue 与基础标量 Schema
│       │   ├── models.ts           # Project / Session / Worktree / TaskBrief / TaskReport
│       │   ├── events.ts           # NormalizedAgentEvent 与 TreeStateEvent 定义
│       │   ├── rpc.ts              # JSON-RPC 2.0 请求、响应、错误码与通知契约
│       │   └── schema-export.ts    # 导出标准 JSON Schema（供 Phase 4 Swift 代码生成）
│       └── package.json
├── apps/
│   ├── daemon/                     # @anyone/daemon：本地控制面守护进程（编译产物 anyone）
│   │   ├── src/
│   │   │   ├── index.ts            # 入口路由（daemon 主服务 | mcp-stdio 桥接 | CLI 控制指令）
│   │   │   ├── bootstrap/          # 单实例文件锁、随机 Token 生成、macOS Login PATH 水合
│   │   │   ├── server/             # WebSocket JSON-RPC 服务 + Streamable HTTP (/mcp, /health)
│   │   │   ├── db/                 # bun:sqlite (WAL)、Schema 迁移、250ms 流式合并写入器
│   │   │   ├── core/               # SessionTreeManager、HumanLock 协调器、并发队列、Watchdog
│   │   │   ├── worktree/           # Git Worktree 创建、Bootstrap 软链、基准 Diff、Integrate/Cleanup
│   │   │   ├── mcp/                # 内置编排 MCP 工具集、深度过滤与 Artifact 归档辅助
│   │   │   └── providers/          # 两层式 Provider & SessionRuntime 实现
│   │   │       ├── types.ts        # AgentProvider 与 AgentSessionRuntime 接口
│   │   │       ├── claude/         # Claude Code 适配（绑定本机 claude + SDK/stream-json）
│   │   │       ├── codex/          # Codex app-server 适配（含 generate-ts 协议对齐）
│   │   │       ├── agy/            # Antigravity 适配（agy acp / stream-json + Carbon/Neon 路由）
│   │   │       ├── pi/             # Pi (--mode rpc) 适配 + 运行时 pi-bridge Extension
│   │   │       └── acp/            # 通用标准 ACP 基类（供 agy 及未来其他 ACP Agent 复用）
│   │   └── package.json
│   ├── desktop/                    # @anyone/desktop：V1 桌面端（Tauri v2 + React 19 + Tailwind v4 + Zustand）
│   │   ├── src-tauri/              # 极薄 Rust：沉浸窗口、全局快捷键、系统通知、Daemon 探测拉起
│   │   └── src/                    # 左侧目录树总控 + 右侧统一流/交互式 Diff/内联审批 + 全键盘流
│   └── macos-swift/                # [Phase 4] 纯原生 macOS 客户端（SwiftUI + AppKit）
```

---

## 3. 守护进程启动、环境水合与安全握手

1. **环境水合（macOS GUI 兼容）**：
   - `anyone` 守护进程启动时若检测到非终端 GUI 环境，执行一次受控 Login Shell 环境快照采集（2s 超时保护），完整继承 `~/.local/bin`、`~/.nvm/versions/node/.../bin`、`/opt/homebrew/bin`、`~/.bun/bin` 等用户路径，确保 `claude`、`codex`、`agy`、`pi` 与 `git` 100% 可寻址。
2. **单实例发现与握手**：
   - 运行态根目录：`~/.anyone/`（目录权限 `0700`，下设 `db/`、`worktrees/`、`artifacts/`、`runtime/`）。
   - 获取 `~/.anyone/daemon.lock` 排他锁，绑定 `127.0.0.1` 动态或指定端口，生成 32 字节随机鉴权 `token`。
   - 原子写入 `~/.anyone/daemon.json`（权限 `0600`）并向 `stdout` 输出单行启动回执：
     ```json
     { "port": 54820, "token": "64-char-hex", "pid": 41920, "version": "0.1.0", "protocolVersion": 1 }
     ```
3. **客户端安全连接**：
   - 客户端读取 `~/.anyone/daemon.json`（若未启动则按需拉起），连接 `ws://127.0.0.1:<port>/ws`，强制校验 `token` 与 `Origin` 白名单，阻断本机浏览器网页跨站连接（CSWSH）。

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
  id                   TEXT PRIMARY KEY,
  name                 TEXT NOT NULL,
  root_path            TEXT NOT NULL UNIQUE,
  default_branch       TEXT NOT NULL DEFAULT 'main',
  worktree_config_json TEXT,                  -- Bootstrap 软链规则（如 .env*）、初始化命令等
  max_concurrent       INTEGER NOT NULL DEFAULT 4,
  created_at           INTEGER NOT NULL,
  updated_at           INTEGER NOT NULL
);

-- 2. 层级会话表（树形状态机核心）
CREATE TABLE sessions (
  id                  TEXT PRIMARY KEY,
  project_id          TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  parent_session_id   TEXT REFERENCES sessions(id) ON DELETE SET NULL,
  forked_from_id      TEXT REFERENCES sessions(id) ON DELETE SET NULL, -- 同源上下文分叉来源
  root_session_id     TEXT NOT NULL,
  depth               INTEGER NOT NULL DEFAULT 0, -- 0=主对话, 1=子对话, 2=受控上限
  sort_order          INTEGER NOT NULL DEFAULT 0,
  role                TEXT NOT NULL,          -- 'main' | 'advisor' | 'worker'
  title               TEXT NOT NULL,
  provider_id         TEXT NOT NULL,          -- 'claude' | 'codex' | 'agy' | 'pi' | 'acp:...'
  model               TEXT,                   -- 如 'claude-opus-4-6' | 'gemini-4-neon-high' 等
  effort              TEXT,                   -- 'low' | 'medium' | 'high' | 'xhigh' | 'max'
  provider_session_id TEXT,                   -- 底层 Harness 原生会话/Thread ID，用于恢复与分叉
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
  task_report_json    TEXT,                   -- 回传给父会话的结构化 TaskReport（含可选 artifact 路径）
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

## 5. 客户端与 Daemon 协议契约（`@anyone/protocol`）

### 5.1 严格 JSON 基础类型（Swift 6 `Codable & Sendable` 友好）

```typescript
export type JsonPrimitive = string | number | boolean | null;
export type JsonValue = JsonPrimitive | JsonValue[] | { readonly [key: string]: JsonValue };
export type JsonObject = { readonly [key: string]: JsonValue };
```

### 5.2 双通道订阅模型

1. **全局轻量树通道（连接鉴权后默认订阅）**：
   - 仅推送节点拓扑与状态位变更：`tree.project_updated`、`tree.session_upserted`、`tree.approval_summary_changed`。后台并发 Agent 吐字期间此通道零文本负载。
2. **焦点会话实时流通道（按需切换订阅）**：
   - 客户端调用 `session.subscribe({ sessionId, afterSeq })`；Daemon 先补齐 `seq > afterSeq` 的落库事件与内存缓冲尾块，随后实时推送 `session.stream_event`。

### 5.3 核心 RPC 方法矩阵

| 领域 | 方法名 | 说明 |
| :--- | :--- | :--- |
| **系统与能力** | `system.handshake` / `provider.list` | 协议版本校验、动态探测 `claude`/`codex`/`agy`/`pi` 可用性、登录态与各家可选模型/Effort 档位 |
| **项目管理** | `project.list` / `project.create` / `project.update` / `project.delete` | 注册本地 Git 仓库、并发池上限与 Worktree Bootstrap 规则 |
| **会话树** | `tree.getSnapshot` / `session.create` / `session.fork` / `session.archive` / `session.abort` | 获取树快照、新建主/子对话、从既有节点同源分叉（Fork）、中断会话（含可选级联终止子会话） |
| **流与交互** | `session.subscribe` / `session.unsubscribe` / `session.getEvents` | 焦点会话增量订阅、向上分页拉取历史块 |
| **输入与接管** | `turn.send` / `session.setHumanLock` / `session.releaseToParent` | 支持 `deliveryMode: 'normal' \| 'steer' \| 'follow_up' \| 'interrupt'`，以及人工接管锁定/交回 |
| **权限审批** | `approval.listPending` / `approval.resolve` | 查询所有冒泡审批、批准或附理由拒绝 |
| **Worktree 闭环** | `worktree.getDiff` / `worktree.integrate` / `worktree.openExternal` / `worktree.cleanup` | 基于 `base_commit` 提取 Diff、执行 Apply/Squash/Merge 合流、在外部终端/编辑器打开、安全清理 |

---

## 6. 父子 Agent 编排总线（Orchestrator MCP）

### 6.1 零污染注入策略

- **网络/进程桥**：Daemon 同时暴露 **Streamable HTTP (`http://127.0.0.1:<port>/mcp`)** 与 **`anyone mcp-stdio --session <id>`** 子模式。
- **按引擎选择零污染挂载点**：
  - `claude`：`--mcp-config` 传入会话专属内联 JSON；
  - `codex`：`-c 'mcp_servers.anyone=...'` 传入会话专属 TOML 覆盖；
  - `agy`：ACP `session/new` 传入 `mcpServers` 或 `--settings` 传入不落盘会话配置；
  - `pi`：`-e ~/.anyone/runtime/pi-bridge.mjs` 动态注册编排工具与权限回调。
- **按会话深度裁剪工具面**：深度 `0`（`main`）挂载全套编排工具；深度 `>= 1`（`advisor` / `worker`）默认仅暴露 `submit_task_report`（防止递归派生风暴）。

### 6.2 核心编排工具定义

1. **`list_available_agents()`**：返回本机就绪的 `claude` / `codex` / `agy` / `pi`、各自可用模型列表（如 `agy` 的 Carbon/Neon/Hydrogen）、推荐适用角色与当前并发余量。
2. **`spawn_subagent(params)`**：
   - 入参：`title`、`role`（`advisor` | `worker`）、`providerId`、`model?`、`effort?`、`worktreeMode`（`advisor` 默认 `shared` + `read_only`；`worker` 默认 `isolated` + `worktree_auto`）、结构化 `brief: TaskBrief`。
   - 立即挂载树节点、初始化隔离 Worktree（记录 `base_commit` 并执行 Bootstrap 软链）、投入并发池启动，秒级返回 `{ childSessionId, branchName, worktreePath }`，支持单轮并发多次调用。
3. **`wait_subagents({ sessionIds, timeoutSec = 90 })`**：
   - 有界阻塞等待 + MCP `notifications/progress` 保活心跳；
   - 若超时或存在 `human_locked === 1` 的人工接管节点，安全返回 `{ allSettled: boolean, settled: TaskReport[], active: ActiveProgressSummary[] }`，零工具超时断连、零半成品误收割。
4. **`get_subagent_status({ sessionId })`**：非阻塞读取子会话进展摘要。
5. **`send_to_subagent({ sessionId, message, deliveryMode? })`**：复用子会话上下文与既有 Worktree 追加追问、纠偏或返工指令。
6. **`inspect_subagent_diff({ sessionId, statOnly? })`**：按需审阅子会话 Worktree 相对 `base_commit` 的变更统计或文件 Diff。

---

## 7. 两层式 Provider & SessionRuntime 适配矩阵

```typescript
export interface AgentProvider {
  readonly id: 'claude' | 'codex' | 'agy' | 'pi' | `acp:${string}`;
  probe(env: Record<string, string>): Promise<ProviderCapabilities>;
  createRuntime(init: SessionRuntimeInit): Promise<AgentSessionRuntime>;
}

export interface AgentSessionRuntime {
  readonly providerSessionId: string | null;
  sendTurn(input: TurnInput, callbacks: RuntimeCallbacks, signal: AbortSignal): Promise<TurnResult>;
  steer(message: string): Promise<void>;
  queueFollowUp(message: string): Promise<void>;
  interrupt(): Promise<void>;
  dispose(): Promise<void>;
}
```

| Provider | 底层通道与协议 | 模型与关键能力映射 |
| :--- | :--- | :--- |
| **`claude`** | `@anthropic-ai/claude-agent-sdk`（绑定本机 `claude`）或 `stream-json` | Opus / Sonnet 系列 + `--effort`；SDK `canUseTool` 对接分级权限；支持 `--restricted` 只读参谋与 `--fork-session` |
| **`codex`** | `codex app-server --listen stdio://`（由 `generate-ts` 生成精确协议类型） | OpenAI 编码模型系列；持久化 Thread/Turn、原生文件 Diff 事件、`requestApproval` 反向审批拦截与 `thread/fork` |
| **`agy`** | `agy acp --stdio --process-per-session`（主） / `stream-json`（备） | 原生承载 **Gemini 4 Carbon / Neon / Argon / Hydrogen** 等全系模型与 `--effort`；`--mode plan --sandbox` 完美契合高阶方案参谋角色 |
| **`pi`** | `pi --mode rpc -e ~/.anyone/runtime/pi-bridge.mjs` | 多模型快速切换 + `--thinking`；原生支持 `steer` / `follow_up` / `abort` 与 `--fork`；Extension 零污染接管编排工具与权限网关 |

---

## 8. 表现层性能指标与交互基线（Tauri v2 + React 19）

- **技术选型**：Tauri v2（macOS `Overlay` 沉浸标题栏）+ React 19 + Vite + Tailwind CSS v4 + Zustand + `@tanstack/react-virtual` + Shiki Web Worker。
- **性能硬指标**：窗口冷启动可见 `< 400ms`；左侧目录树焦点切换 `< 32ms`（无过渡动画）；后台 4~6 个子 Agent 并发吐字时前台维持 `60fps`/`120fps` 稳定帧率。
- **渲染分层**：上方历史已完成消息冻结并走虚拟列表，底部活跃流式块独立挂载并按 `16ms` `rAF` 合并刷新，代码着色与大 Diff 解析全异步 Worker 化。
