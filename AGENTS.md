# AGENTS.md — AI 协作与工程约束

anyOne 是原生 macOS 多 Agent 终端工作台：Swift 外壳 + Rust 核心 + `anyoned` PTY 守护进程。本文件是所有参与研发的 AI Agent 的**最高工程准则**，任何代码、重构或文档变更都必须遵守。

---

## 1. 上下文

以当前代码和权威文档为准，不凭猜测。`docs/research/` 下是调研和咨询记录，不是权威规范。

### 仓库地图

| 路径 | 内容 |
| :-- | :-- |
| `crates/anyone-core/` | Rust 核心，全部业务逻辑：VT、IO、工作区状态、存储、进程观察、C ABI。模块见 [03 §2.2](docs/03-architecture-spec.md) |
| `crates/anyoned/` | 守护进程：只持有 PTY、字节环和协议（[03 §1](docs/03-architecture-spec.md)） |
| `crates/anyone/` | `anyone tap`：串联用户的 statusLine，取额度与费用 |
| `apps/macos/` | Swift 外壳（SwiftPM 包）：界面、输入、Metal 渲染。分组见 [CONTRIBUTING §1](CONTRIBUTING.md) |
| `scripts/` | `check.sh`、打包、发布、浸泡等脚本，用法见 [CONTRIBUTING §2](CONTRIBUTING.md) |
| `docs/` | 01 产品构想、03 架构规范、04 路线图、05 决策台账、`adr/`、[发布说明](docs/releasing.md)、`research/` |
| `.github/`、`.githooks/` | CI（PR 跑 quick，`main` 跑完整版和发布草稿）；提交前的格式与提交信息校验 |
| `.tmp/`（不入库） | 本机证据与进度文件 `.tmp/handover/PROGRESS.md` |

### 按任务阅读

| 要做的事 | 先读 |
| :-- | :-- |
| 开始任何工作 | [04 当前进度](docs/04-roadmap.md)：只做用户已批准的范围。[05 决策台账](docs/05-open-decisions.md)：未确认事项按推荐默认值推进，但不写成不可回退的实现 |
| 接入或启动任何 CLI | **必读 [03 §9](docs/03-architecture-spec.md)**；派活与调用参考[调用手册](docs/research/agent-cli-invocation-playbook.md) |
| 改 IO、渲染、git 探测 | **必读 [03 §8](docs/03-architecture-spec.md)** |
| 改界面 | [01 产品构想](docs/01-product-vision.md)与[原型参考图](docs/assets/ui-prototype-reference.jpeg)；侧栏、伙伴、顶栏、结束页、设置和外观参考 [2026-12-14 界面评议](docs/research/consults/2026-12-14-ui-review.md)的效果图。尺寸、行为与文案以 03 §3 为准 |
| 构建、测试、调试、提交 | [CONTRIBUTING.md](CONTRIBUTING.md) |
| 发版与更新 | [docs/releasing.md](docs/releasing.md) |
| 架构背景 | [ADR-0005](docs/adr/0005-native-terminal-host-and-cli-native-delegation.md)、[ADR-0006](docs/adr/0006-swift-shell-rust-core-and-pty-host.md)、[同类产品调研](docs/research/terminal-landscape.md) |

---

## 2. 七条红线

1. **只托管，不编排**：不派活，不拦截或代答 Agent 的审批，不建交付流水线。Agent 之间的调用由它们自己用命令行完成，产品最多只做观察（03 §7）。
2. **不写任何 CLI 配置**：
   - 不修改 `~/.claude`、`~/.codex`、`~/.gemini`、`~/.pi` 下的任何文件，也不在用户仓库里留下文件；
   - 接入只能通过启动参数、环境变量、终端协议应答，以及只读读取转录文件；
   - 用户平时的用法存成 anyOne 自己的启动预设。
3. **职责边界**：
   - 业务逻辑只放在 Rust 核心（`crates/anyone-core`）；
   - Swift（`apps/macos`）只做界面、输入和渲染；
   - `anyoned` 只持有 PTY 和字节环，不做 VT 解析、状态判断、SQLite、git。
4. **状态只来自协议和进程**：
   - 来源只有四种：OSC 7501、进程退出、只读的转录文件、单会话注入；
   - **禁止屏幕正则识别**；
   - **禁止为了应答 Agent 的提示而合成按键**。
5. **进程安全**：
   - 每个会话独立成为一个会话和进程组；
   - 关闭会话时依次发 SIGHUP、SIGTERM、SIGKILL；
   - 恢复会话只按需进行，绝不一次拉起全部；
   - 守护进程的 socket 权限 0600，并校验连接方是同一个 uid；
   - 任何令牌都不出现在子进程的 argv 里。
6. **许可证**：学习思路，不复制代码。cmux、Zed 的 `terminal` 和 `terminal_view`、Alacritty 主程序（GPL 或 AGPL）以及 Otty（闭源）的代码，一律不复制、不改写。
7. **实测优先**：凡是关于 CLI 参数、协议行为和库能力的结论，都要附 `--help`、`strings`、文档链接或实验输出作为证据；CLI 升级后先复核 03 §9。

---

## 3. 性能硬约束（细则见 03 §8）

- 主线程不做 I/O、git、SQLite，也不拉起进程。
- 只渲染可见的终端，静止时 0 FPS；后台会话只推进 VT，不构建渲染帧。
- 所有 PTY 流由单个 IO 线程负责，每个会话每轮最多读 64KB；推给侧栏和顶栏的摘要不超过 4Hz。
- 转录文件按 `(inode, offset)` 增量读取。
- git 探测一律加 `--no-optional-locks`，并且去抖、限制并发、设置超时。
- 整个 App 不用 WebView。

---

## 4. 编码、文档与提交

- **最小完整实现**：优先用标准库、系统能力和已有模块。不为未来阶段提前写没有调用方的抽象、空 crate 或配置项。
- **文档单一真相源**：
  - 改了架构，同步更新 03；目录或模块变了，同步本文的仓库地图和 03 §2.2；
  - 重大变更新增或修订 `docs/adr/`；
  - 需要用户拍板的事项写进 05；
  - 同样的细节不在多处复制。
- **交付前验证**（命令细节见 CONTRIBUTING）：
  - 日常：`scripts/check.sh --quick`，即格式、Clippy、Rust 测试、C 头校验、Swift 构建与测试。PR 上的 CI `check` 跑的也是它。
  - 完整：`scripts/check.sh`，在 quick 基础上加打包、LaunchServices、启动保护和签名分发冒烟。推到 `main` 后 CI 自动跑完整版；改打包、更新、守护进程启动或发布流程时，本地也跑完整版。
  - 界面改动附离屏截图（`--snapshot-ui`，终端内容用 `--render-fixture`），主控看图验收。逐像素比对只在要求“外观不变”的重构里做。
- **测试隔离**：
  - 测试不能读写真实的 `~/.anyone` 或任何 CLI 配置，运行态目录用 `ANYONE_HOME` 指向临时目录；
  - macOS 的 socket 路径上限是 104 字节，所以测试目录要短；
  - 实测真实 CLI 前后，用主检出的 `.tmp/coord/cfghash.sh` 比对 CLI 配置哈希。
- **Git**：遵循 Conventional Commits（`<type>(<scope>): <subject>`），原子化提交，严禁 `--no-verify`。`main` 只通过 GitHub PR 合入；推送、开 PR 与合并的权限见 §5。

---

## 5. 研发分工与合入

**主控**由用户在对话中指定，负责规划、实现或委派开发、验收、文档和合入，方案有疑问可咨询另一家模型。产品决定、红线或 ADR 变更、超出批准范围的事项交给用户。用户在对话里另有安排时，以用户为准。

### 每个切片

开发阶段默认走**常规流程**，目标是小步快合；遇到下列情况切到**严格流程**：发版前或里程碑收尾、只改结构且要求行为不变的重构、用户点名要求。

1. 从最新 `main` 建独立工作树 `../anyOne-wt/<slice>`，分支 `wo/<slice>`。在里面开发、测试和提交，保留主检出及其他人的改动。
2. 主控按 §4 验证，自己读一遍 diff。界面改动看离屏截图，需要时请用户试用。前台检查只在独立 `ANYONE_HOME` 的测试实例里做：只操作有测试标识的窗口，守护进程用 `lsof -t "$ANYONE_HOME/run/anyoned.sock"` 定位，禁止按进程名或 bundle ID 操作实例。真实 CLI 只在已信任的测试目录运行，输入前看清提示，不代答信任、升级或登录。
3. **审查**：涉及并发与 IO 线程、守护进程协议、FFI 或快照布局、存储迁移、进程与信号、安全与隐私的改动，用**不同于开发者的模型**（见下方委派）在被审 SHA 的 detached worktree 只读审查一轮，只修阻断问题，修复由主控核实。其余改动主控自审即可。
4. PR 正文简要写目标、改动、验证和剩余风险。合入后删除远端分支、同步本地 `main`，核实工作树干净再清理，更新进度文件 `.tmp/handover/PROGRESS.md` 后继续下一片。

**严格流程**在常规流程上增加：完整 `scripts/check.sh`；离屏图与改动前逐像素比对；审查最多两轮，之后再有修复做一次只看修复差异的定向复核，复核仍报阻断就停下交用户；界面改动加隔离实例的前台检查清单；每次全量前后比对 CLI 配置哈希（清单包括 `~/.claude.json`）。

**偶发失败**：与本次改动无关、单跑能过的测试失败，记进进度文件，不阻塞合入；CI 因此失败时重跑一次，仍失败按真实失败处理。积累几条后单独开一片集中修。

### 主控授权

仅主控可以推送自己的 `wo/*`、开 PR。**禁止直推 `main`，授权不下放给子代理**。只有以下条件全部成立，主控才能用 **merge commit** 自行合并：

- 范围属于用户已批准的工作。
- 本地已按所走流程完成验证。
- 需要审查的改动已审查，无未解决的阻断问题。
- PR 的 CI `check` 和 `commits` 均通过。
- PR 最新提交的 SHA 与验收版本一致。

任一项不满足，停在 PR 并通知用户，可先做不依赖它的切片。

CLI 配置哈希变化时，记录时间和变动路径，核对测试进程、工作目录与配置目录。仅有哈希变化时继续推进，不自动回滚或覆盖用户配置。若发现测试可能写入真实配置或影响日常实例，立即停止相关操作并报告。

### 委派与咨询

- 派活单写明目标、规范、允许路径、验收命令、禁止事项和不得转派（[模板](docs/research/agent-cli-invocation-playbook.md)）。开发子代理只在指定工作树内本地提交，不写外部文件（构建缓存和临时目录除外），不碰 CLI 配置，不全局安装软件，不推送、开 PR 或合并。主控核对主检出、配置哈希和变更范围。
- 同时最多一个开发子代理。并发、FFI、输入与焦点时序等高风险切片由主控亲自做；边界清楚、有测试兜底的切片可以委派。
- **模型**：审查默认 codex `gpt-6.3-astra`，开发者用它时改用 `gpt-6.2-sol`，一律只读沙盒。CLI 开发用 Codex 或 pi 的 `gpt-6.2-sol`（通常 high，并发或性能敏感用 xhigh）。
- **CLI 派活**：派活单放主检出 `.dispatch/`，用 agent-dispatch skill 的 `run-agent.sh` 从 stdin 传单；先冒烟，后台关闭 stdin，检查 `usage limit`，按进程退出判定完成，续接加 `--continue <原单>`。具体参数以 skill 为准。
- 双盲咨询只给中立事实包，主控先封存草案再读回复，归因写进咨询记录（[示例](docs/research/consults/2026-11-30-native-arch.md)）。
