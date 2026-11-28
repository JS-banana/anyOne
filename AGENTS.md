# AGENTS.md — AI 协作与工程强约束守则

本文件是所有参与 `anyOne` 研发的 AI Agent（Antigravity、Claude Code、Codex、Gemini CLI、Pi 等）的**最高工程准则**。任何代码实现、重构或文档变更均须严格遵循以下边界。

---

## 1. 上下文读取优先级

动手修改前必须按需核对权威文档，以当前代码与权威规范为准，不凭猜测搭脚手架：

1. **架构与协议边界**：必读 [03-architecture-spec.md](docs/03-architecture-spec.md)
2. **阶段目标与范围**：核对 [04-roadmap.md](docs/04-roadmap.md)，只实现当前阶段明确要求的能力
3. **产品场景与取舍背景**：查阅 [01-product-vision.md](docs/01-product-vision.md) 与 [02-architecture-review.md](docs/02-architecture-review.md)
4. **决策台账与深度调研参考**：核对 [05-open-decisions.md](docs/05-open-decisions.md) 及 [orca-analysis.md](docs/research/orca-analysis.md)、[protocol-vs-pty-mux.md](docs/research/protocol-vs-pty-mux.md)
5. **工程与提交规范**：遵守 [CONTRIBUTING.md](CONTRIBUTING.md)

---

## 2. 五条不可违背的架构红线（Architectural Invariants）

1. **Daemon 独占全部业务状态**：
   - 项目、父子会话树、Agent 子进程生命周期、MCP 编排、Git Worktree、审批队列与 SQLite 持久化**只允许存在于 `apps/daemon`**。
   - `apps/desktop`（React 前端与 Tauri Rust 层）及未来的 `apps/macos-swift` 严禁写入任何业务调度或状态持久化逻辑。
2. **绕开 Tauri IPC 传输业务数据流**：
   - Tauri `src-tauri` 仅负责原生窗口管理、沉浸式标题栏、系统通知、全局快捷键与按需守护进程拉起。
   - 所有业务指令与流式事件统一走 `apps/daemon` 暴露的受 Token 保护的本地 WebSocket JSON-RPC 2.0，确保 Web 调试端与未来原生 Swift 客户端（`URLSessionWebSocketTask`）100% 对等复用。
3. **协议层严格 Swift-Ready（零动态无模式逃逸）**：
   - `packages/protocol` 为唯一协议真相源；严禁在协议与业务边界使用 `any` 或无约束 `unknown`，动态 JSON 负载统一使用显式递归类型 `JsonValue`。
   - 所有联合枚举必须采用扁平判别字段（如 `type`），时间戳统一为 Unix 毫秒整数（`number`），禁止依赖 `null` 与 `undefined` 的语义区分（已开启 `exactOptionalPropertyTypes`）。
4. **有状态进程与打包环境安全**：
   - 接入 Agent Harness 必须区分会话级长连接（`SessionRuntime`）与单轮执行（`TurnExecution`），严禁每轮对话盲目冷启动重建子进程。
   - 桌面包内运行 Daemon 时，必须显式探测并继承用户 Login Shell `PATH`，调用外部 CLI 或 SDK 原生二进制时禁止依赖 `$bunfs` 内部虚拟路径。
5. **编排安全护栏与权限不放大**：
   - 子会话派生必须受 `maxDepth` 与并发池上限约束，默认不为普通执行 Worker 递归注入 `spawn_subagent`。
   - 子会话的权限级别不得高于父会话授权上限；清理 Git Worktree 前必须校验未合并提交状态，防止代码丢失。

---

## 3. 性能硬约束

- **双通道订阅隔离**：全局树通道只推状态位、标题与审批计数变更；仅当前聚焦节点订阅增量内容流（`session.subscribe` + `afterSeq` 游标）。
- **流式落库与渲染节流**：Daemon 侧实时事件走内存总线低延迟分发，SQLite（WAL 模式）按时间窗或消息块合并写入；UI 侧采用 `requestAnimationFrame`（16ms）帧聚合刷新、历史块冻结、尾块增量解析与长列表虚拟滚动。

---

## 4. 编码、文档与提交流程

- **最小完整实现**：优先复用标准库、Bun 原生能力（如 `bun:sqlite`）与既有模块；不为未来阶段提前创建无调用方的抽象层、空包或冗余配置。
- **文档单一真相源**：架构协议改了同步更新 `docs/03-architecture-spec.md`；重大架构变更在 `docs/adr/` 新增或修订 ADR；不在多处复制相同细节。
- **交付前强制验证**：
  ```bash
  bun run check:ci
  bun run typecheck   # 存在 TS 子包时必跑
  bun test            # 存在测试套件时必跑
  ```
- **Git 提交**：遵循 Conventional Commits（`<type>(<scope>): <subject>`），原子化提交，严禁使用 `--no-verify` 绕过 `.githooks` 检查。
