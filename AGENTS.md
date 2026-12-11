# AGENTS.md — AI 协作与工程约束

本文件是所有参与 `anyOne` 研发的 AI Agent（Claude Code、Codex、Antigravity `agy` 等）的**最高工程准则**。任何代码、重构或文档变更都必须遵守。

---

## 1. 上下文读取顺序

动手前先按需核对权威文档，以当前代码和规范为准，不凭猜测：

1. **架构规范**：[03-architecture-spec.md](docs/03-architecture-spec.md)（v1.0）。接入或启动任何 CLI 前**必读 §9**；改 IO、渲染、git 探测前**必读 §8**。
2. **路线图**：[04-roadmap.md](docs/04-roadmap.md)。只实现当前里程碑明确要求的能力。
3. **决策台账**：[05-open-decisions.md](docs/05-open-decisions.md)。还没确认的事项按推荐默认值推进，但不要写成不可回退的实现。
4. **产品与界面基准**：[01-product-vision.md](docs/01-product-vision.md)，以及[原型参考图](docs/assets/ui-prototype-reference.jpeg)。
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
- **Git**：遵循 Conventional Commits（`<type>(<scope>): <subject>`），原子化提交，严禁 `--no-verify`。`main` 只通过 GitHub PR 合入；推送、开 PR、合并都由主控执行（用户已于 2026-11-30 授权），开发 Agent 只在自己的 `wo/*` 分支上本地提交，**不推送**。

---

## 5. 多 Agent 协作分工（本仓库的研发流程）

> 2026-12-11 起（用户决定）：codex、pi、agy 都可以用，**主力开发用 codex 和 pi 的 GPT 模型**（`gpt-6.2-sol`；两者是不同账号，改动路径不重叠的单可以各派一家并行）；审查仍走 codex `gpt-6.2-astra`，界面单可再请 agy Neon 对照原型图。此前：2026-11-30 至 12-04 开发走 pi、审查走 Neon、咨询走 Carbon；12-04 至 12-10 开发与审查都走 codex，pi 暂停、agy 无额度。当前的派活计划见 [04 §执行计划](docs/04-roadmap.md)。

| 角色 | 承担者 | 职责 |
| :-- | :-- | :-- |
| **主控** | Claude Code | 全局规划、方案定案、写派活单、验收（亲自跑验证命令、审阅 diff、看离屏渲染图）、维护文档和决策台账；亲自做 CLI 行为实测。**不直接写产品代码** |
| **开发** | codex · `gpt-6.2-sol`；pi · `openai-codex/gpt-6.2-sol` | 按派活单实现代码和测试。思考档位默认 `high`；VT、IO、FFI、渲染、守护进程这类并发或性能敏感的切片用 `xhigh`；需要时改用 `gpt-6.2-astra` |
| **审查** | codex · `gpt-6.2-astra`（只读沙盒）；界面可加 agy · `gemini-4-neon-high` | 独立代码审查，同时审交互、界面（对照原型图）、文案和键位；与开发用不同的模型 |
| **方案讨论** | codex · `gpt-6.2-astra` | 出现架构分歧时，做独立评审或对抗式讨论 |
| **界面实测** | codex computer use | 需要真实窗口的验证（前台、遮挡、切换 Space、界面操作）；屏幕解锁时才能用 |

协作规则：

1. **派活单必须自包含**：写明目标、引用的规范章节、范围（允许改动的路径）、验收命令和禁止事项，不能假设对方读过主控的对话。模板见[调用手册 §8](docs/research/agent-cli-invocation-playbook.md)。
2. **一单一个 worktree**：每张派活单都在独立的 worktree `../anyOne-wt/<wo>`（分支 `wo/<wo>`）里完成，主检出不让开发 Agent 碰。
3. **开发 Agent 不在沙盒里跑**（codex 的 `workspace-write` 沙盒不允许写 `/tmp` 和 `TMPDIR`，而测试需要；pi 本来就没有沙盒），所以靠下面三层约束：
   - 派活单写明禁止事项：不写 worktree 以外的位置（构建缓存和临时目录除外）、不推送、不碰任何 CLI 配置、不全局安装软件；
   - 主控在每张单结束后核查：主检出是否干净，CLI 配置文件哈希是否不变，改动是否越出范围；
   - pi 运行时加 `--no-extensions --no-skills`，避开用户安装的扩展；派活单开头注明"不得转派"。
4. **派活前先冒烟**：先用一条最小命令确认账号和模型可用（手册 §3.3）。后台运行时关闭 stdin，以进程退出作为完成的依据；在日志里匹配 `usage limit`（手册 §9）。开发单默认**串行执行**；改动路径互不重叠的单（例如只改 `anyoned` 与只改 Swift）可以并行，各用自己的 worktree。
5. **审查**：
   - 审查者（astra）在被审 SHA 的 detached worktree 中做只读审查（`--sandbox read-only`），**最多 2 轮**；问题越来越边缘时，由主控按风险决定是否收敛；
   - 涉及界面的改动，把离屏 PNG 和[原型图](docs/assets/ui-prototype-reference.jpeg)一起交给审查者。
6. **咨询双盲进行**：
   - 只给中立的事实包，不给主控的结论；
   - 主控先封存自己的草案，再读咨询结果；
   - 归因合成写进咨询记录（例如 [2026-11-30 咨询](docs/research/consults/2026-11-30-native-arch.md) §1）。
7. **验收与合流**：
   - 主控亲自执行 §4 的验证命令，并审阅关键 diff；不通过的项写成返工单，同一个开发会话继续处理（codex 用 `exec resume <thread_id>`）；
   - 通过后，主控推送 `wo/<wo>` 并开 PR（`gh pr create`），正文写明目标、验证结果和审查结论；用 merge commit 合并（`gh pr merge --merge --delete-branch`），然后同步本地 `main`；
   - 开发 Agent 只在自己的分支上做本地提交，**不推送、不开 PR**。

参考调用（用 `command` 跳过 shell 里同名的函数和 alias）：

```bash
# 派活统一用 agent-dispatch 的脚本：stdin 传派活单、结果与日志分开、按进程退出判完成、错误关键字与停滞告警
# 派活单放主检出的 .dispatch/（已被忽略），结果写在单子旁边：<slug>.<agent>.{result.md,log,session,exit}
RUN=~/.claude/skills/agent-dispatch/scripts/run-agent.sh
WO=m4-a; WT=$PWD/../anyOne-wt/$WO; D=$PWD/.dispatch

# 开发（codex sol 或 pi sol）：一单一个 worktree
git worktree add -b "wo/$WO" "$WT" main
$RUN codex "$WT" "$D/$WO.md" gpt-6.2-sol xhigh --timeout 300
$RUN pi "$WT" "$D/$WO.md" openai-codex/gpt-6.2-sol xhigh --timeout 300
# 返工：续接同一个会话（脚本按上一轮的 .session 续接，要求同一工作目录）
$RUN codex "$WT" "$D/$WO-r2.md" gpt-6.2-sol xhigh --continue "$D/$WO.md"

# 审查（codex astra，只读沙盒）：在被审 SHA 的 detached worktree 里
git worktree add --detach "/tmp/anyone-review-$WO" <sha>
$RUN codex "/tmp/anyone-review-$WO" "$D/$WO-review.md" gpt-6.2-astra xhigh -- --sandbox read-only
# 第二轮：在原审查 worktree 里 git checkout --detach <修复 sha>，续接审查会话；exec resume 不接受 --sandbox，改传 -c
$RUN codex "/tmp/anyone-review-$WO" "$D/$WO-review-r2.md" gpt-6.2-astra xhigh --continue "$D/$WO-review.md" -- -c 'sandbox_mode="read-only"'
```
