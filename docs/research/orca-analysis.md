# 竞品深度解剖：Orca (`stablyai/orca`) 架构调研与启示

> **调研基准**：基于 GitHub 开源仓库 `stablyai/orca`（MIT 协议，v1.4.x）一手源码、官方文档与社区 Issues 交叉核验整理。

---

## 一、项目定位与真实技术栈（含社区误传澄清）

- **项目背景**：由 YC W22 团队 **Stably AI**（创始人来自前 Chrome 与 Uber 工程团队）推出的开源 **Agent Development Environment (ADE)**，主打在独立桌面工作台中并行运行和编排多路 CLI Coding Agent（BYOS 复用本地订阅）。
- **同名项目甄别**：不同于单兵 CLI `echoVic/orca-agent` 或强化学习项目 `Orca-Agent-RL`，社区热议的多 Agent 工作台特指 **`stablyai/orca`**（官网 `orca.dev`）。
- **真实技术栈（源码 `package.json` 实查）**：
  - **桌面宿主与 UI**：**Electron (`45.x`)** + React 19 + TypeScript + Tailwind CSS v4 + Zustand + `@tanstack/react-virtual` + Monaco Editor + Tiptap。
  - **终端层澄清（证伪 `libghostty` 传言）**：部分二手分享误称 Orca 内嵌了 `libghostty` 渲染引擎；实查源码确认其终端渲染仍基于 **`@xterm/xterm` (`6.1.0-beta` + WebGL addon) + `node-pty`**，仓库内的 `src/main/ghostty/` 仅用于**解析导入本机 Ghostty 的配色与字体配置**。
  - **守护进程（`orcad`）**：基于 Node.js + WebSocket (`ws`) 的本地/远端会话守护服务，通过原子级 Unix Socket 文件锁管理所有权，支持桌面拉起与无头 `orca serve`。

---

## 二、核心产品机制拆解

### 1. 工程化极致的 Git Worktree 生命周期
Orca 将侧边栏核心单元建立在 `Project → Worktree（支持父子嵌套）` 之上，解决了并行 Worktree 的几个关键脏活：
- **三层未跟踪文件/依赖继承**：
  1. `orca.yaml` 中的 `worktree.sharedDirectories`（如 `node_modules`、缓存目录）：强制采用 **Symlink / Junction** 共享，零重复安装开销；
  2. `.worktreeinclude`（类 `.gitignore` 语法声明如 `.env*`）：在 macOS 上优先采用 **APFS Copy-on-Write（`cp -c` 克隆拷贝）**，既瞬间完成、不占双倍磁盘，又保证单个 Worktree 修改环境变量不会反向污染主仓库；
  3. 个人全局共享路径配置。
- **未合并分支挽救保护**：批量清理 Worktree 时若检测到未合并提交，拒绝静默强删分支并弹出待审阅分支列表供二次确认。
- **空闲会话休眠（Agent Hibernation）**：为缓解多开内存压力，后台已完成且闲置满 30 分钟（无活跃子任务与未结算派单）的会话自动销毁底层 PTY 进程；用户切回时按原参数 + `--resume <id>` 自动唤醒。

### 2. 双轨混合接入：结构化协议 Chat ↔ PTY + Hooks + `OSC 7501`
Orca 在演进中也走上了“优先结构化协议、兜底 PTY 终端”的双轨路线：
- **结构化协议轨道（Structured Chat）**：
  - **Claude Code**：走 `@anthropic-ai/claude-agent-sdk` 与双向 `stream-json` 连接；
  - **Codex**：走 `codex app-server` JSONL-RPC 长连接；
  - **其他支持 ACP 的引擎**：通过 `src/main/acp/` 对接 ACP Registry 并为各家编写方言适配（`acp-dialects/`）。
- **终端 PTY 轨道（Managed Hooks + `OSC 7501` 双重感知）**：
  - **主感知层（22 种 Agent Hook 安装器）**：向用户本机各 CLI 配置注入生命周期 Hook，POST 事件到本地 HTTP Hook Server 以获取 prompt、tool name/input 与 `session_id`；但源码文档明确坦承：**22 个引擎中仅 POSIX 下的 Claude Code `PreToolUse` 支持同步阻塞返回审批决策（最长 8s），其余 21 个引擎均为异步旁路观察、无法拦截**。
  - **兜底状态层（`OSC 7501`）**：当 Hooks 未启用、跨 SSH 或静默超时时，解析终端字节流中的 `OSC 7501` 状态序列更新侧栏徽标。

### 3. 去 PTY 盲注的同构 CLI 编排（`orca orchestration`）
- 抽象出 `Run`（命名空间）→ `Task`（支持 DAG 依赖边）→ `Dispatch`（单次执行派单）→ `Message`（异步邮箱）→ `Decision Gate`（协调者阻塞决策门）。
- **关键工程克制**：官方文档明确规定 `orca orchestration send` **绝不向正在运行的终端 Agent PTY 强行模拟键入文本**，而是写入协调邮箱由目标主动拉取或待当前轮结束后续跑，彻底规避终端输入竞态；且 `worker-stop` 必须拿到 OS 级进程退出证明才标记销毁。

### 4. 面向人类审阅的高效交互
- **Annotate AI Diff（行级批注打包回传）**：支持在 Diff 任意变更行旁添加多条行内批注，**攒齐后一键打包发给对应 Agent 一次性修改**，大幅减少碎对话往返。
- **Design Mode**：内置浏览器面板点选 DOM 元素，自动提取截图 + outerHTML + 计算样式 + 源码行号送入对话。

---

## 三、真实短板与社区高频痛点

1. **内存与进程膨胀严重**：Electron 多渲染层 + 多个常驻 `xterm.js` WebGL 画布 + 多路 Agent CLI 及其各自拉起的 MCP 子进程叠加，重度并发时常吃满 32GB~48GB 内存，且偶发后台 `orcad` 孤儿进程驻留。
2. **默认全权限（Yolo）与全局配置入侵**：因 PTY 模式下绝大多数 Agent 无法优雅做 RPC 权限挂起，默认注入 `--dangerously-skip-permissions` 等跳过审批参数；同时向用户本机 20+ CLI 全局目录写入 hooks/skills，社区甚至专门衍生出清理工具 `orca-agent-cleanup`。
3. **30+ CLI 方言维护泥潭**：试图全包市面上 30 余种快速变动的 CLI 工具及其用量爬虫、账号切换与 transcript 解析，导致仓库体量与回归缺陷激增（Open Issues 破万）。
4. **无节制 Fan-out 易撞 429 限流**：多路同厂商 Agent 并发轰炸极易触发订阅配额限流。

---

## 四、对 `anyOne` 的取舍结论（学什么 vs 不碰什么）

### 吸收进 `anyOne` 架构的 4 项高价值实践
1. **macOS APFS Copy-on-Write（`cp -c`）+ 共享目录软链**：升级 `WorktreeManager` Bootstrap 机制——对 `node_modules` 等大目录用软链共享，对 `.env*` 等需隔离但需初始值的配置用 `.worktreeinclude` + APFS `cp -c` 克隆（非 APFS 回退普通拷贝），兼顾秒级启动与环境隔离。
2. **空闲会话子进程休眠（Idle Runtime Hibernation）**：即便 `anyOne` 走轻量的无头协议进程，也将引入闲置超时休眠（如 `idle` 满 20 分钟自动 `dispose()` 子进程，保留 SQLite `provider_session_id`，下次调用透明 `resume`），把常驻内存压到极致。
3. **Diff 与方案文档的「行级多点批注打包回传」**：纳入右侧审阅区交互规划——无论是在「方案拍板」阶段批注合成方案，还是异常审阅代码 Diff，均支持多处行内批注后一键批量提交给主控处理。
4. **严格的进程退出证明与未合并分支保护**：子进程回收以真实 PID 退出为准，清理 Worktree 前强校验未合并提交。

### `anyOne` 坚决规避的 3 个反模式
1. **不做重型全包 IDE 与 30+ CLI 适配泥潭**：聚焦你日常最核心的四大原生服务（`claude` / `codex` / `agy` / `pi`）+ 标准 `ACP` 扩展口，把四泳道主控编排与审阅交付打磨到极致。
2. **坚守「100% 零全局配置污染」红线**：绝不向 `~/.claude`、`~/.codex`、`~/.gemini` 写入持久全局 Hook 脚本。
3. **拒绝默认 `--dangerously-skip-permissions` 裸奔**：依靠协议级双向审批回调 + `worktree_auto` 路径与白名单沙盒，同时兼顾零打扰与宿主机安全。
