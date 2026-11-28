# 系统架构与协议权威规范（v0.5）

> 本文档是 `anyOne` 的**唯一权威技术架构规范**，完整融合 [01-product-vision.md](01-product-vision.md) 四泳道主控编排范式、[02-architecture-review.md](02-architecture-review.md) 深水区定案，以及 [orca-analysis.md](research/orca-analysis.md) 与 [protocol-vs-pty-mux.md](research/protocol-vs-pty-mux.md) 的架构研究成果。已锁定决策与待定项见 [05-open-decisions.md](05-open-decisions.md)。

---

## 1. 系统总体架构（控制面与数据面分离）

```mermaid
flowchart TB
  subgraph Clients["表现层客户端 (无业务状态，聚焦主控单入口 + 全景会话树监控)"]
    Desktop["apps/desktop (V1: Tauri v2 + React 19 + Tailwind v4 + Zustand)"]
    SwiftApp["apps/macos-swift (Phase 4: SwiftUI + AppKit)"]
    CLI["anyone CLI (同构控制命令 / 脚本流水线)"]
  end

  subgraph Daemon["核心控制面: apps/daemon (Bun + TypeScript 独立常驻守护进程)"]
    WS["Local WebSocket RPC Server (JSON-RPC 2.0 + Token)"]
    Env["macOS Login Shell PATH 水合器 & 单实例锁 (~/.anyone/)"]
    Playbook["Orchestration Playbook (角色-模型路由预设 & 轮次护栏)"]
    TreeSM["Session Tree & Milestone 状态机 (含 waiting_decision)"]
    CtrlBus["极简编排控制总线 (Streamable HTTP /mcp + mcp-stdio + CLI IPC)"]
    ArtifactFS["结构化本地产物目录 (~/.anyone/sessions/<root-id>/artifacts/)"]
    WT["两级 Worktree 管理器 (Bootstrap / 特性内自主合流 / PR 流水线)"]
    DB["SQLite Store (WAL 模式 + 250ms 落库增量聚合)"]
    Pool["Stateful Agent Session Runtime Pool (并发信号量与看门狗)"]
  end

  subgraph Harnesses["本机原生 Agent 服务层 (各自调度本家模型，原生读写本地产物文件)"]
    Claude["ClaudeRuntime (主控协调 / 设计稿 / 前端实现 / 集成测试)"]
    Agy["AgyRuntime (Carbon/Neon 独立双盲方案 / 审交互与文案)"]
    Codex["CodexRuntime (Astra 成块后端派活单 / Sol 最多2轮审查)"]
    Pi["PiRuntime (多模型灵活任务 / RPC + pi-bridge)"]
  end

  Desktop <-->|"ws://127.0.0.1:port/ws"| WS
  SwiftApp <-->|"URLSessionWebSocketTask"| WS
  CLI <-->|"Local IPC / WS"| CtrlBus

  WS --> TreeSM
  TreeSM --> Playbook
  TreeSM --> DB
  TreeSM --> WT
  TreeSM --> Pool
  CtrlBus <--> TreeSM
  Pool --> Claude
  Pool --> Agy
  Pool --> Codex
  Pool --> Pi
  Claude -.->|"极简控制信号 (只传路径与元数据)"| CtrlBus
  Claude <-->|"原生 Read/Write 文件交换"| ArtifactFS
  Agy <-->|"原生 Read/Write 文件交换"| ArtifactFS
  Codex <-->|"原生 Read/Write 文件交换"| ArtifactFS
```

### 核心架构不变式（Invariants）

1. **Daemon 唯一权威**：所有项目配置、编排画像（Playbook）、父子会话树、子进程池、审查轮次计数、Worktree 生命周期与 SQLite 持久化独占收敛于 `apps/daemon`。UI 层与 Tauri Rust 层保持零业务状态。
2. **控制流与数据流彻底分离**：跨 Agent 编排控制信号走极简 MCP / 同构 CLI（总 Schema `< 400 tokens`）；长篇上下文、双盲方案、设计稿、派活单与回执**一律走本地结构化文件系统（`artifacts/`）**，零 JSON 大包转义、零主对话上下文污染。
3. **职责（Role）与引擎（Provider）正交**：内置 `main`（主控协调）、`advisor`（双盲方案/交互文案参谋）、`worker`（派活单编码执行）、`reviewer`（合并前有界轮次代码审查）四类标准角色，通过可配置 **Orchestration Playbook** 映射至本机原生 `claude`、`codex`、`agy`、`pi` 及对应旗舰模型。
4. **零全局配置污染**：所有 MCP / Extension 与沙盒约束仅通过单会话启动参数临时挂载，绝不改动用户全局配置文件或污染项目仓库 `git status`。
5. **Swift-Ready 严格协议契约**：客户端与 Daemon 通信严格受 `@anyone/protocol` 约束，禁用 `any` 与裸 `unknown`，采用扁平判别联合（`type`）与闭合递归类型 `JsonValue`。

---

## 2. Monorepo 模块与运行态文件布局

### 2.1 代码仓库结构（Phase 0 起按阶段创建）

```text
anyOne/
├── packages/
│   └── protocol/                   # @anyone/protocol：唯一协议真相源（零平台依赖）
│       ├── src/
│       │   ├── json.ts             # 严格 JsonValue 与基础标量 Schema
│       │   ├── playbook.ts         # 角色分工画像、交付策略 (auto_ship | gate_before_prod) 模型
│       │   ├── models.ts           # Project / Session / WorkOrder / WorkReceipt / ReviewState
│       │   ├── events.ts           # NormalizedAgentEvent 与 TreeStateEvent 定义
│       │   ├── rpc.ts              # JSON-RPC 2.0 请求、响应与订阅契约
│       │   └── schema-export.ts    # 标准 JSON Schema 导出（供 Phase 4 Swift 代码生成）
│       └── package.json
├── apps/
│   ├── daemon/                     # @anyone/daemon：本地常驻控制面（编译单文件二进制 anyone）
│   │   ├── src/
│   │   │   ├── index.ts            # 入口路由（daemon 守护服务 | mcp-stdio 桥 | CLI 控制命令）
│   │   │   ├── bootstrap/          # 单实例锁、随机 Token 生成、macOS Login PATH 水合
│   │   │   ├── server/             # WebSocket JSON-RPC 服务 + Streamable HTTP (/mcp, /health)
│   │   │   ├── db/                 # bun:sqlite (WAL)、迁移、250ms 流式增量合并写入器
│   │   │   ├── core/               # SessionTreeManager、PlaybookEngine、ReviewRoundGuard、Watchdog
│   │   │   ├── artifacts/          # 会话树本地共享产物目录初始化与索引监听
│   │   │   ├── worktree/           # 两级 Worktree 管理（Bootstrap 软链 / 特性内合流 / PR 辅助）
│   │   │   ├── control/            # 极简编排原语实现（同时暴露给 MCP 与 anyone CLI）
│   │   │   └── providers/          # 四大主力引擎有状态 Runtime 适配（claude / codex / agy / pi）
│   │   └── package.json
│   ├── desktop/                    # @anyone/desktop：Tauri v2 + React 19 + Tailwind v4 + Zustand
│   │   ├── src-tauri/              # 极薄 Rust：沉浸标题栏、快捷键、系统通知、Daemon 按需拉起
│   │   └── src/                    # 左侧会话树监控台 + 右侧主控对话/方案对比/Diff 视图
│   └── macos-swift/                # [Phase 4] 纯原生 macOS 客户端（SwiftUI + AppKit）
```

### 2.2 本地运行态与跨 Agent 产物交换目录（`~/.anyone/`）

```text
~/.anyone/
├── daemon.lock                     # 单实例排他锁
├── daemon.json                     # 0600 握手凭证 { port, token, pid, version }
├── db/anyone.db                    # SQLite WAL 主数据库
├── runtime/pi-bridge.mjs           # 供 Pi (-e) 零污染动态挂载的内置轻量扩展
├── worktrees/<project-id>/         # 特性主工作区与子派活单隔离 Git Worktrees
└── sessions/<root-session-id>/
    └── artifacts/                  # 跨 Agent 本地文件交换区（各 Agent 原生 Read/Write 直连）
        ├── 00-context-pack.md      # 主控采集的中立事实背景（供双盲独立出方案）
        ├── proposals/              # claude-proposal.md / neon-proposal.md / synthesized-plan.md
        ├── designs/                # ui-design-draft.md / neon-ux-copy-review.md
        ├── orders/                 # order-<id>.md (接口契约与验收标准派活单)
        ├── receipts/               # receipt-<id>.md (子任务改动与自测回执)
        └── reviews/                # pr-review-round-1.md / pr-review-round-2.md
```

---

## 3. 核心数据模型（SQLite WAL Schema）

```sql
-- 1. 项目工作区与编排策略表
CREATE TABLE projects (
  id                   TEXT PRIMARY KEY,
  name                 TEXT NOT NULL,
  root_path            TEXT NOT NULL UNIQUE,
  default_branch       TEXT NOT NULL DEFAULT 'main',
  delivery_policy      TEXT NOT NULL DEFAULT 'auto_ship', -- 'auto_ship' | 'gate_before_prod'
  playbook_json        TEXT,                  -- 角色路由预设（main/advisor/worker/reviewer 对应 provider+model+maxRounds）
  worktree_config_json TEXT,                  -- Bootstrap 软链规则（如 .env*）、初始化命令
  max_concurrent       INTEGER NOT NULL DEFAULT 4,
  created_at           INTEGER NOT NULL,
  updated_at           INTEGER NOT NULL
);

-- 2. 层级会话表（支持双盲参谋、派活单执行与有界轮次审查）
CREATE TABLE sessions (
  id                  TEXT PRIMARY KEY,
  project_id          TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  parent_session_id   TEXT REFERENCES sessions(id) ON DELETE SET NULL,
  forked_from_id      TEXT REFERENCES sessions(id) ON DELETE SET NULL,
  root_session_id     TEXT NOT NULL,
  depth               INTEGER NOT NULL DEFAULT 0, -- 0=主控会话, 1=阶段子会话, 2=受控上限
  sort_order          INTEGER NOT NULL DEFAULT 0,
  role                TEXT NOT NULL,          -- 'main' | 'advisor' | 'worker' | 'reviewer'
  stage_tag           TEXT,                   -- 如 'blind_proposal' | 'ux_review' | 'backend_order' | 'pr_review'
  title               TEXT NOT NULL,
  provider_id         TEXT NOT NULL,          -- 'claude' | 'codex' | 'agy' | 'pi' | 'acp:...'
  model               TEXT,                   -- 如 'claude-opus-4-6' | 'gemini-4-neon-high' | 'gpt-6.2-astra' | 'gpt-6.2-sol'
  effort              TEXT,                   -- 'low' | 'medium' | 'high' | 'xhigh' | 'max'
  provider_session_id TEXT,
  permission_mode     TEXT NOT NULL,          -- 'read_only' | 'worktree_auto' | 'supervised'
  status              TEXT NOT NULL,          -- 'queued' | 'idle' | 'running' | 'waiting_decision' | 'waiting_approval' | 'completed' | 'integrated' | 'error' | 'aborted'
  human_locked        INTEGER NOT NULL DEFAULT 0,
  review_round        INTEGER NOT NULL DEFAULT 0, -- reviewer 角色当前轮次
  max_review_rounds   INTEGER NOT NULL DEFAULT 2, -- 硬性轮次上限（防死循环拉锯）
  worktree_mode       TEXT NOT NULL,          -- 'shared' | 'isolated'
  worktree_path       TEXT NOT NULL,
  base_branch         TEXT,
  base_commit         TEXT,
  branch_name         TEXT,
  integration_status  TEXT,                   -- 'none' | 'pending_integrate' | 'integrated' | 'conflict' | 'discarded'
  input_artifact_path TEXT,                   -- 输入文件路径（如 context-pack.md 或 order-1.md）
  output_artifact_path TEXT,                  -- 产出文件路径（如 neon-proposal.md 或 receipt-1.md）
  summary_excerpt     TEXT,                   -- 精炼回执摘要（< 500 字）
  usage_input_tokens  INTEGER NOT NULL DEFAULT 0,
  usage_output_tokens INTEGER NOT NULL DEFAULT 0,
  created_at          INTEGER NOT NULL,
  updated_at          INTEGER NOT NULL,
  archived_at         INTEGER
);
CREATE INDEX idx_sessions_project_root ON sessions(project_id, root_session_id, sort_order);
CREATE INDEX idx_sessions_parent ON sessions(parent_session_id);

-- 3. 标准化会话事件流表（250ms/块边界合并写入，按 seq 游标重放）
CREATE TABLE session_events (
  seq                 INTEGER PRIMARY KEY AUTOINCREMENT,
  session_id          TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
  turn_id             TEXT,
  event_type          TEXT NOT NULL,
  payload_json        TEXT NOT NULL,
  created_at          INTEGER NOT NULL
);
CREATE INDEX idx_events_session_seq ON session_events(session_id, seq);

-- 4. 待决权限审批表（仅越界高危操作触发）
CREATE TABLE pending_approvals (
  id                  TEXT PRIMARY KEY,
  session_id          TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
  call_id             TEXT,
  risk_category       TEXT NOT NULL,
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

## 4. 极简编排控制原语（MCP 与 `anyone` CLI 同构）

为保证主控（如 `claude`）调度零负担、零上下文浪费，控制面仅暴露 **5 个原子原语**（既作为深度 `0` 主控节点的临时 MCP 工具注入，也作为 `anyone <subcommand>` CLI 暴露）：

1. **`dispatch_agent`（派发参谋 / 派活单 / 独立审查）**
   - 入参：`role`（`advisor` | `worker` | `reviewer`）、`stageTag?`、`title`、`providerId?` & `model?`（省略时自动按项目 Playbook 路由，如 `advisor` 自动路由 `agy` + `gemini-4-neon-high`）、`inputFile`（如 `00-context-pack.md` 或 `orders/backend-billing.md`）、`outputFile`（约定子会话写入目标路径）、`instruction`（一句简明任务指令）。
   - 行为：
     - `advisor` / `reviewer`：强制挂载 `read_only` 权限态；若为 `reviewer`，自动校验 `review_round < max_review_rounds`（超限拒绝继续套娃并返回升级人工提示）；
     - `worker`：自动基于主控当前特性分支创建隔离子 Worktree、执行 Bootstrap 软链、挂载 `worktree_auto` 权限态；
     - 立即异步启动并秒回 `{ childSessionId, outputFile, worktreePath }`——支持主控在发起 `agy (Neon)` 后台写独立方案的同时，自己并行撰写主控方案，真正做到**无偏双盲并行**。
2. **`wait_agents`（有界等待完成回执）**
   - 入参：`sessionIds: string[]`、`timeoutSec = 90`。
   - 行为：带 MCP 进度心跳等待；返回 `{ allSettled, settled: [{ sessionId, status, summaryExcerpt, outputFile, changedFilesStat }], active }`。主控收到后直接用自身原生 `Read` 工具读取 `outputFile`。
3. **`followup_agent`（返工追问或开启第 2 轮审查）**
   - 入参：`sessionId`、`message`、`inputFile?`。复用子会话完整上下文与既有 Worktree 继续推进（用于打回返工或第 2 轮复审确认）。
4. **`integrate_worktree`（特性内自主合流）**
   - 入参：`childSessionId`、`strategy`（`'merge'` | `'squash'` | `'apply'`）。
   - 行为：主控读完子会话改动（可直接读子 Worktree 文件或调 `git diff base_commit..branch`）后，将子任务改动干净合入主控当前特性工作区，子会话状态更新为 `integrated`。
5. **`request_human_decision`（请求人类拍板）**
   - 入参：`summary`、`proposalFile`、`options?`。
   - 行为：将主控会话状态置为醒目的 **`waiting_decision`**，触发系统桌面通知提醒用户审阅合成方案并拍板。

---

## 5. 默认角色编排画像示例（Orchestration Playbook）

开箱内置契合四泳道工作流的默认角色映射（用户可在项目设置或全局配置中自由调整）：

```json
{
  "coordinator": {
    "providerId": "claude",
    "model": "claude-opus-4-6",
    "effort": "high",
    "isolateFeatureWorktree": true
  },
  "roles": {
    "blind_proposal": {
      "providerId": "agy",
      "model": "gemini-4-neon-high",
      "permissionMode": "read_only"
    },
    "ux_copy_review": {
      "providerId": "agy",
      "model": "gemini-4-neon-high",
      "permissionMode": "read_only"
    },
    "backend_worker": {
      "providerId": "codex",
      "model": "gpt-6.2-astra",
      "permissionMode": "worktree_auto",
      "worktreeMode": "isolated"
    },
    "pr_reviewer": {
      "providerId": "codex",
      "model": "gpt-6.2-sol",
      "permissionMode": "read_only",
      "maxRounds": 2
    }
  },
  "deliveryPolicy": "auto_ship"
}
```

---

## 6. Worktree 资源克隆、空闲进程休眠与退避治理

吸收行业头部多 Agent 工具实践，在 `apps/daemon` 内置三项高并发工程保障：

1. **分级 Worktree Bootstrap（Symlink + APFS CoW 克隆）**：
   - `sharedDirectories`（如 `node_modules`、语言级全局缓存）：采用符号链接共享，零重复安装耗时；
   - `.worktreeinclude`（如 `.env*` 等需隔离但依赖初始状态的文件）：在 macOS APFS 分区优先使用 **`cp -c`（Copy-on-Write 写时复制克隆）**，瞬间完成、零双倍磁盘占用且单 Worktree 修改不污染主仓库；
   - **清理防丢保护**：销毁 Worktree 前强校验 `base_commit..HEAD` 是否已合入目标分支，未合入分支强制保留并提示二次确认。
2. **有状态进程池空闲休眠（Idle Runtime Hibernation）**：
   - 处于 `idle` / `completed` / `integrated` 且无活跃子任务与未决审批的会话，闲置满默认阈值（如 `20min`）后自动 `dispose()` 回收底层 Agent 子进程及附属 MCP 进程（严格等待 OS PID 退出证明）；
   - 当后续触发 `followup_agent` 或用户再次追问时，依据 SQLite 中的 `provider_session_id` 自动通过 `--resume` / `session/load` / `thread/resume` 透明热唤醒，兼顾长连接性能与极低常驻内存。
3. **订阅限流（429）退避与严禁静默降档**：
   - 遭遇短时速率限制时按 `retry-after` 指数退避排队；遭遇配额耗尽时显式标记告警并按 Playbook 同档位备选提示，严禁后台静默切换为低阶小模型。

---

## 7. 客户端协议与表现层性能基线

- **Swift-Ready 协议（`@anyone/protocol`）**：延续双通道订阅隔离（全局轻量树状态通道 + 焦点会话 `afterSeq` 游标增量流），新增 `session.decision_requested`、`artifact.updated` 事件与能力描述位（`capabilities`），支持右侧直接渲染双盲方案对比卡片与行级多点批注打包回传。
- **前端技术栈与性能指标**：Tauri v2 + React 19 + Vite + Tailwind CSS v4 + Zustand；窗口冷启动 `< 400ms`、目录树切换 `< 32ms`、`16ms` rAF 帧合并、冻结历史虚拟列表 + 底部独立活跃流容器 + Shiki Web Worker 异步高亮。
