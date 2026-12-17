# AGENTS.md — AI 协作与工程约束

本文件是所有参与 `anyOne` 研发的 AI Agent（Claude Code、Codex、Antigravity `agy` 等）的**最高工程准则**。任何代码、重构或文档变更都必须遵守。

---

## 1. 上下文读取顺序

动手前先按需核对权威文档，以当前代码和规范为准，不凭猜测：

1. **架构规范**：[03-architecture-spec.md](docs/03-architecture-spec.md)（v1.0）。接入或启动任何 CLI 前**必读 §9**；改 IO、渲染、git 探测前**必读 §8**。
2. **路线图**：[04-roadmap.md](docs/04-roadmap.md)。只实现当前里程碑明确要求的能力。
3. **决策台账**：[05-open-decisions.md](docs/05-open-decisions.md)。还没确认的事项按推荐默认值推进，但不要写成不可回退的实现。
4. **产品与界面基准**：[01-product-vision.md](docs/01-product-vision.md)、[原型参考图](docs/assets/ui-prototype-reference.jpeg)。侧栏、伙伴、顶栏、结束页、设置和外观参考 [2026-12-14 界面评议](docs/research/consults/2026-12-14-ui-review.md)的效果图，尺寸、行为与文案以 03 为准。
5. **背景**：[ADR-0005](docs/adr/0005-native-terminal-host-and-cli-native-delegation.md)、[ADR-0006](docs/adr/0006-swift-shell-rust-core-and-pty-host.md)、[同类产品与终端技术栈调研](docs/research/terminal-landscape.md)、[Agent CLI 调用手册](docs/research/agent-cli-invocation-playbook.md)。`docs/research/consults/` 下是咨询记录，不是权威规范。
6. **工程规范**：[CONTRIBUTING.md](CONTRIBUTING.md)。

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
  - 改了架构，同步更新 03；
  - 重大变更新增或修订 `docs/adr/`；
  - 需要用户拍板的事项写进 05；
  - 同样的细节不在多处复制。
- **交付前验证**（M0 建立工程后必须跑；命令以 CONTRIBUTING 为准）：
  ```bash
  cargo fmt --all --check
  cargo clippy --all-targets -- -D warnings
  cargo test
  scripts/check.sh   # M0 建立：以上三条 + swift format lint、swift build/test、打包 anyOne.app
  ```
  涉及渲染或布局的改动，还要附上离屏 PNG（界面用 `--snapshot-ui`，终端内容用 M1-b 起的 `--render-fixture`），由主控看图验收。
- **测试隔离**：
  - 测试不能读写真实的 `~/.anyone` 或任何 CLI 配置，运行态目录用 `ANYONE_HOME` 指向临时目录；
  - macOS 的 socket 路径上限是 104 字节，所以测试目录要短；
  - 实测 CLI 前后，要对 CLI 配置目录做哈希比对。
- **Git**：遵循 Conventional Commits（`<type>(<scope>): <subject>`），原子化提交，严禁 `--no-verify`。`main` 只通过 GitHub PR 合入；推送、开 PR 与合并的权限见 §5。

---

## 5. 研发分工与合入

**主控**由用户指定，负责规划、实现或委派开发、验收、文档和合入；当前主控见 [04 执行计划](docs/04-roadmap.md)。主控按 04 串行推进已批准的切片，方案有疑问可咨询另一家模型。产品决定、红线或 ADR 变更、超出批准范围的事项交给用户。用户在对话里另有安排时，以用户为准。

### 每个切片

1. 从最新 `main` 建独立工作树 `../anyOne-wt/<slice>`，分支 `wo/<slice>`。在里面开发、测试和提交，保留主检出及其他人的改动。
2. 主控亲自执行 §4 验证、核对 diff 与 CLI 配置哈希。实测前后用主检出的 `.tmp/coord/cfghash.sh` 比对，清单包括 `~/.claude.json`。涉及界面还要对照原型看离屏图，在独立的 `ANYONE_HOME` 做前台检查。只操作截图中有标识的测试窗口。结束前核对 PID 和 `ANYONE_HOME`，守护进程用 `lsof -t "$ANYONE_HOME/run/anyoned.sock"` 定位。禁止按进程名或 bundle ID 操作实例。真实 CLI 只在已信任的测试目录运行，输入前看清提示，不代答信任、升级或登录。
3. 用**不同于开发者的模型**（优先 codex `gpt-6.3-astra`，开发者用它时改用 `gpt-6.2-sol`）在被审 SHA 的 detached worktree 独立只读审查，最多两轮。第二轮之后再有修复，主控续接审查方做一次只看这次修复差异的定向复核，不用问用户；定向复核只做一次，复核仍报阻断问题或之后又有改动，停下交用户。界面改动同时审离屏图、原型与效果图、交互、文案和键位。返工续接原会话，主控复核修复。同步文档，合入最新 `main` 后重跑 `scripts/check.sh`。提交变化要重验受影响项，审查覆盖最终提交。
4. 记录目标、范围、验收、审查结论与剩余风险，按下列授权提 PR。合入后删除远端分支、同步本地 `main`，核实工作树干净再清理。更新本机进度文件 `.tmp/handover/CODEX-PROGRESS.md`（沿用原名）后继续下一片。

### 主控授权（含文档）

仅主控可以推送自己的 `wo/*`、开 PR。**禁止直推 `main`，授权不下放给子代理**。只有以下条件全部成立，主控才能用 **merge commit** 自行合并。

- 范围属于用户已批准的切片。
- 本地验收完整，含离屏图和涉及界面时的隔离前台检查。
- 已按上文完成另一模型的独立只读审查，无未解决的阻断问题。
- PR 的 CI `check` 和 `commits` 均通过。
- PR 最新提交的 SHA 与验收版本一致。

任一项不满足，停在 PR 并通知用户。可先做不依赖它的切片。

CLI 配置哈希变化时，记录时间和变动路径，核对测试进程、工作目录与配置目录。仅有哈希变化时继续推进，不自动回滚或覆盖用户配置。若发现测试可能写入真实配置或影响日常实例，立即停止相关操作并报告。

### 委派与咨询

- 需要委派时，派活单写明目标、规范、允许路径、验收命令、禁止事项和不得转派（[模板 §8](docs/research/agent-cli-invocation-playbook.md)）。开发子代理只在指定工作树内本地提交，不写外部文件（构建缓存和临时目录除外），不碰 CLI 配置，不全局安装软件，不推送、开 PR 或合并。主控核对主检出、配置哈希和变更范围。
- CLI 派活前先冒烟。派活单放主检出 `.dispatch/`，用 `~/.claude/skills/agent-dispatch/scripts/run-agent.sh` 从 stdin 传单，后台关闭 stdin，检查 `usage limit`，按进程退出判定完成。续接在同一工作目录加 `--continue <原单>`。
- Claude Code 主控时，边界清楚、有测试兜底的切片可交给内置子代理（如 Sonnet）在指定工作树开发；并发、FFI、输入与焦点时序等高风险切片由主控亲自做。同时最多一个开发子代理。
- CLI 开发单沿用非沙盒方式（测试需写临时目录），可用 Codex 或 pi 的 `gpt-6.2-sol`（通常 high，并发或性能敏感用 xhigh），pi 加 `--no-extensions --no-skills`。Codex CLI 审查加 `--sandbox read-only`，续审用 `-c 'sandbox_mode="read-only"'`。界面可加 agy Neon 对照原型，前台检查用 Computer Use。
- 双盲咨询只给中立事实包，主控先封存草案再读回复，归因写进咨询记录（[示例](docs/research/consults/2026-11-30-native-arch.md)）。
