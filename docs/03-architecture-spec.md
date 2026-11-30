# 系统架构规范（v1.0）

> 本文是 anyOne 架构与实现约束的唯一权威来源。方向依据：[ADR-0005](adr/0005-native-terminal-host-and-cli-native-delegation.md)（原生终端宿主，跨 Agent 调用交给各家 CLI）和 [ADR-0006](adr/0006-swift-shell-rust-core-and-pty-host.md)（Swift 外壳 + Rust 核心 + 薄 PTY 守护进程）。推导过程见 [2026-11-30 双盲咨询](research/consults/2026-11-30-native-arch.md)。
> 标注约定：【待验证】表示需要 spike 实测（编号见 [04](04-roadmap.md)）；【目标】表示性能预算的初值，M1 实测后校准。

---

## 0. 定位与原则

anyOne 是一个 macOS 原生的多 Agent 终端工作台：主区直接运行 `claude`、`codex`、`agy` 的原生 TUI，产品负责按项目组织会话、显示状态、发通知、恢复会话和汇总遥测。

1. **只托管，不编排**：不派活，不拦截审批，不替 Agent 按键。Agent 之间的调用由它们自己通过命令行完成（[调用手册](research/agent-cli-invocation-playbook.md)），产品最多只做观察（§7）。
2. **不写任何 CLI 配置**：只通过启动参数、环境变量、终端协议应答，以及只读读取转录文件来接入。
3. **业务逻辑在 Rust 核心**：Swift 只负责界面、输入和渲染；守护进程只负责持有 PTY。
4. **核心优先**：终端质量、会话管理、状态、恢复先打通；其余体验后续再磨。
5. **性能纪律优先于功能**（§8）。

---

## 1. 进程拓扑

```text
anyOne.app ── Swift 外壳（AppKit / Metal）+ libanyone_core（Rust 静态库）
    │ Unix socket ~/.anyone/run/anyoned.sock（0600，校验同一 uid）
anyoned ── 薄 PTY 宿主（Rust）
    │ PTY master
    ├── claude   （会话 A，独立会话与进程组）
    ├── codex    （会话 B）
    └── agy      （会话 C）── codex exec …（由 Agent 自己发起；产品只观察）
```

- **M1** 先由核心在 App 进程内持有 PTY，把终端质量做好；**M2** 再把 PTY 迁到 `anyoned`，然后开始在 anyOne 里开发 anyOne（自举）。
- **`anyoned` 只做这些**：fork PTY 并 exec 指定程序；持有 master fd 和子进程；为每个会话维护原始输出字节环（默认 4MB）；转发输入、窗口尺寸、信号；用 kqueue `NOTE_EXIT` 上报退出码；列出存活的会话。
- **`anyoned` 不做这些**：VT 解析、状态判断、SQLite、git、遥测。这样它的协议很少需要改，App 可以随意重启。
- **守护进程协议**：Unix socket 上的长度前缀二进制帧。请求有 `hello{version}`、`spawn{spec}`、`attach{id, from}`、`input`、`resize`、`signal`、`list`；事件有 `output{bytes}`、`exit{code}`。
- **守护进程的生命周期**：App 发现 socket 不存在时，以脱离会话的方式拉起 `anyoned`。没有会话、也没有客户端满 10 分钟后，它自行退出。版本不一致时，如果没有存活会话就直接替换；如果有，就继续使用旧版本，直到会话结束。
- **App 重连**：拉取每个存活会话的字节环，回放给 VT，再发一次窗口尺寸变化，让 TUI 整屏重绘。这样即使字节环已经覆盖掉早期的模式序列，屏幕也能恢复正确。【待验证，作为 M2 验收项】

---

## 2. Rust 核心

### 2.1 仓库布局（在 M0 建立）

```text
crates/
├── anyone-core/   # lib + staticlib，cbindgen 生成 include/anyone_core.h
└── anyoned/       # bin + 小型 lib（只放协议帧定义）。不依赖 anyone-core
apps/macos/        # Xcode 工程：Swift 外壳。构建阶段调用 scripts/ 编译 Rust 并生成头文件
```

`anyone-core` 依赖 `anyoned` 的协议模块，依赖方向不能反过来。`anyone` 命令行工具（用于 statusLine 串联、hook 上报，以及以后的用户命令）在 M3 用到时再建。

### 2.2 核心模块（都在 `anyone-core` 里，按职责分模块，不预先拆 crate）

| 模块 | 职责 |
| :-- | :-- |
| `vt` | 唯一接触 VT 引擎的地方：首选 `libghostty-vt` 1.0（解析、网格、渲染状态、键盘和鼠标编码），S1 受阻时退回 `alacritty_terminal` 并自写键盘编码。不 fork，不对外暴露引擎类型 |
| `io` | 单个 kqueue 事件循环线程：读写全部 PTY 流（M1 是本地 fd，M2 是守护进程 socket）；每个会话每轮最多读 64KB；渲染唤醒在 4ms 内合并，收到同步输出结束（`CSI ? 2026 l`）时立即唤醒 |
| `osc` | 字节流进入 VT 之前做预扫描：应答并解析 OSC 7501（§5），并识别 OSC 0/2 标题、OSC 9/777 通知、BEL 和 OSC 52 |
| `session` | 会话注册表、状态机（§5.1）、启动规格拼装（§4）、恢复（§6） |
| `agents` | 每家 CLI 一张小表：可执行文件、参数拼装、恢复命令、转录定位与增量解析。事实见 §9 |
| `env` | 登录 shell 的环境水合，带缓存和超时（§4.3） |
| `store` | `rusqlite`：WAL 模式，`foreign_keys=ON`（§6.3） |
| `observe` | 进程退出、进程树、打开的文件句柄（libproc）（§6.1、§7） |
| `git` | 仓库归并与 `+/-` 统计（M3），遵守 §8 的 git 纪律 |
| `ffi` | C ABI 导出（§2.3） |

### 2.3 FFI 约定（只用 cbindgen 生成的 C ABI）

- **控制面**：创建、列出、关闭会话；切换焦点会话；输入（按键事件、文字、粘贴）；改变尺寸。参数和返回值用 `#[repr(C)]` 扁平结构，字符串一律是 UTF-8 的指针加长度。
- **事件**：Swift 注册一个回调函数指针和上下文。核心在后台线程调用这个回调，传入合并后的会话摘要快照（≤ 4Hz）；Swift 自己切回主线程。
- **渲染**：`anyone_render_frame(session, buf, capacity, missing_glyphs, meta) -> Unchanged | Drawn | Error`（名称以实现为准），见 §3.2。
- **内存所有权**：`MTLBuffer` 归 Swift 所有，Rust 不在调用之外保留任何指针；Rust 分配的对象必须提供配对的释放函数。

---

## 3. Swift 外壳与渲染

### 3.1 窗口与输入

- 使用 AppKit：`NSSplitViewController`（左栏 | 终端），加一条顶栏。SwiftUI 只用在侧栏、顶栏、设置这类不受帧率约束的视图里。
- `TerminalView`：`NSView` + `CAMetalLayer`，实现 `NSTextInputClient`。
  - 中文输入法的预编辑文字绘制在光标处，候选窗跟随 `firstRect`；
  - `performKeyEquivalent` 先截取应用级快捷键，其余按键交给核心的键盘编码器。编码器按终端当前模式（应用光标键、Kitty 键盘协议、modifyOtherKeys）编码后写入 PTY；
  - 必须正确处理：`Shift+Enter`、`⌥+Enter`、`Esc`、`Ctrl+C/O`、方向键、触控板惯性滚动，以及 TUI 开启鼠标上报时的鼠标事件。
- **粘贴**：
  - 文本按终端的 bracketed paste 模式包裹后发送；
  - 剪贴板里只有图片时，按 CLI 自己的图片粘贴方式路由【待验证 S3】；
  - 拖入的文件路径做 POSIX 转义，再按 bracketed paste 发送。
- **其他**：选择与复制、在回滚历史中滚动、窗口失焦时停止光标闪烁。

### 3.2 渲染管线

- **按需驱动**：只有当前可见的终端视图才渲染，而且只在核心发出脏信号或光标翻转时才唤醒 `CADisplayLink`，静止时 0 FPS。
- **三缓冲**：3 块 `storageMode: .shared` 的 `MTLBuffer` 轮流使用，用信号量与 GPU 完成回调同步。
- **每一帧**：
  1. Swift 把空闲缓冲的指针传给核心。
  2. 没有脏区时，核心立即返回 `Unchanged`。
  3. 否则核心短暂持锁，把可见格子写成实例数据：坐标、字形或簇 ID、最终颜色、图集坐标、样式位。字形的图集坐标由核心分配，首次出现的字形放进 `missing_glyphs` 返回。
  4. Swift 用 CoreText 光栅化缺失的字形，补进两张图集（灰度文字图集、彩色 Emoji 图集）。
  5. 两次实例化绘制完成整帧：第一次画背景和选区，第二次画字形、光标和装饰线。
- **字体**：等宽主字体 + 中文回退（PingFang SC）+ Nerd Font 图标 + Apple Color Emoji。宽字符占两格，适配 Retina 缩放。
- **方框与块字符**（U+2500–U+259F）不依赖字体，按格子像素程序化绘制，保证 TUI 边框和像素画没有缝隙。
- **离屏渲染**：`anyOne --render-fixture <bytes> --cols N --rows M --out x.png` 走同一条 Metal 管线，输出 PNG。这是主控看图验收渲染效果的手段（在 M0/M1 建立）。

### 3.3 系统集成

- 后台会话变为"等你处理"，或者从"运行中"变为"就绪"时，发 `UNUserNotificationCenter` 通知。
- 只要有会话在运行，就持有 `IOPMAssertion`（`PreventUserIdleSystemSleep`），防止系统空闲休眠打断长任务；全部空闲后立即释放。

---

## 4. 会话模型与启动

### 4.1 项目与会话

- **项目**按 `git rev-parse --git-common-dir` 归并：同一个仓库派生的 linked worktree 都归到一个项目下，会话行上标出各自的分支或 worktree。非 git 目录也可以作为项目。
- **会话**属于某个项目的某个工作目录。会话类型在 M2 支持 `claude`、`codex`、`agy`、`pi` 和 `shell`（`$SHELL -l`，也是尚未适配的 CLI 的通用兜底）；`kimi` 以后再加。
- Agent 在命令行里发起的一次性调用（`codex exec`、`agy -p` 等）**不会**变成左栏的会话行（§7）。

### 4.2 启动预设（Launch Profile）

预设记录"我平时怎么跑这个 Agent"：Agent 类型、模型、思考档位、额外参数、额外环境变量。预设存在 anyOne 自己的库里，**不改 CLI 配置**。首次运行时，按用户的手册预置默认值：

| Agent | 默认参数（用户可改） |
| :-- | :-- |
| claude | 无 |
| codex | `-m gpt-6.2-sol -c model_reasoning_effort="high"`；是否加 `--no-daemon` 待 S2 决定 |
| agy | `--model gemini-4-neon-high --dangerously-skip-permissions` |
| pi | `--model openai-codex/gpt-6.2-sol --thinking high` |

### 4.3 拉起进程

- **执行方式**：由 PTY 宿主直接 exec 可执行文件的绝对路径，**不先起交互式 shell 再敲命令**。这样会绕过用户 shell 里的 alias 和函数（例如 Otty 包的 `codex()`），参数完全由预设决定。
- **argv**：预设参数加上会话身份参数（§6.1）。
- **env**：
  - 以水合后的环境为基础，去掉 `OTTY_*`、`WEZTERM_VERSION` 这类别家终端的标记；
  - 设置 `TERM=xterm-256color`、`COLORTERM=truecolor`、`ANYONE_SESSION_ID=<id>`；
  - `TERM_PROGRAM` 设成什么值，取决于 codex 通知方式的实测结果【待验证 S2】。
- **环境水合**：
  - 启动时先读缓存 `~/.anyone/env-cache.json`；
  - 后台执行 `$SHELL -lc 'env -0'` 刷新缓存，5 秒超时，不加 `-i`。实测 `-lc` 已经能解析出全部 CLI，`-i` 还会多花 1.6 秒；
  - `codex` 是 Node 脚本，水合后的 PATH 里必须能找到 `node`。
- **进程组**：子进程是 PTY 会话的首进程，自成一个进程组。关闭会话时先发 SIGHUP，宽限期后依次发 SIGTERM、SIGKILL。

---

## 5. 状态感知

### 5.1 状态机

```text
Starting → Running ⇄ WaitingInput(permission | question | auth) ⇄ Ready → Exited(code) | Error(reason)
```

另有一个**未读**标记：会话在没有聚焦时进入了 `Ready` 或 `WaitingInput`。左栏显示状态与未读标记，底部显示运行中的会话数。

### 5.2 信号来源（按优先级）

| 层 | 来源 | 内容 | 阶段 |
| :-- | :-- | :-- | :-- |
| L1 | **OSC 7501**（三家内置，§9） | `osc` 模块收到探测 `ESC ] 7501 ; ? ST`，就按相同的终止符应答 `ESC ] 7501 ; ? : states=idle,working,done,blocked,error : kinds=permission,question,auth ST`；收到上报后映射：`working` → Running，`blocked` + kind → WaitingInput，`idle` 或 `done` → Ready，`error` → Error，`clear` → 清除。支持层级 `id` | M2 |
| L2 | 进程 | 守护进程上报的退出码 → Exited 或 Error | M2 |
| L3 | 转录文件（只读） | 标题（第一条真实用户消息）在 M2；模型、token 在 M3 | M2/M3 |
| L4 | 单会话注入（不写配置） | claude 和 agy 通过 `--settings` 挂一个 statusLine，指向 `anyone tap`，拿 5h/7d 配额、费用和上下文占用。`anyone tap` **必须串联调用用户自己配置的 statusLine 命令**，只读读取用户设置来找到它，并原样输出它的结果，不能让用户自己的状态栏消失。codex 用 `-c notify=[…]` 作为一轮结束的兜底信号，配额从 rollout 读取 | M3 |

- **禁止**：屏幕正则识别；写配置；为了"应答"Agent 的提示而合成按键。
- **防串台**：状态只认会话自己 PTY 上的 OSC 7501。Agent 在 Bash 里发起的 `-p` / `exec` 调用一般拿不到这个 TTY【待验证 S2】；L4 事件要核对 `ANYONE_SESSION_ID` 和会话的根进程。
- 某家 CLI 不应答探测时的兜底：agy 可以设置 `AGY_CLI_OSC7501=on`；codex 的行为【待验证 S2】。

---

## 6. 会话身份、持久化与恢复

### 6.1 身份

- **anyOne 主键**：`session_id`（UUID）。
- **厂商会话 ID**：
  - **claude / pi**：启动时传 `--session-id <session_id>`，转录路径因此确定（pi 在 ID 不存在时会新建会话）。
  - **codex / agy**：进程拉起后，按 200ms、500ms、1500ms 退避，用 `proc_pidinfo(PROC_PIDLISTFDS)` 加 `PROC_PIDFDVNODEPATHINFO` 反查进程以写模式打开的转录文件，从中拿到 ID（codex 要看 Node 包装脚本下面的子进程）【待验证 S2】。兜底办法是找"启动之后创建、cwd 一致"的转录文件，并且只在结果唯一时才认定。

### 6.2 恢复

- **App 重启，守护进程还在**：热重连（§1），Agent 不受影响。
- **守护进程不在了**（重启机器或守护进程崩溃）：会话显示为"休眠"。**按需恢复**：用户聚焦某个会话时，才用"恢复命令 + 预设参数"拉起它，绝不一次性拉起全部。
  - claude：`--resume <id>`
  - codex：`resume <id>`
  - agy：`--resume <id>`
  - pi：`--session <id>`
- **零轮会话**：如果会话没有转录文件或厂商 ID，直接用原预设新开一个会话。

### 6.3 存储

- 位置：`~/.anyone/anyone.db`；运行态在 `~/.anyone/run/`（socket、pid）。测试用 `ANYONE_HOME` 指向临时目录；macOS 的 socket 路径不能超过 104 字节。
- M2 的表：
  - `projects`（id、name、root_path、git_common_dir、sort_order）
  - `launch_profiles`（id、agent_kind、name、model、effort、extra_args_json、extra_env_json、is_default）
  - `sessions`（id、project_id、cwd、agent_kind、profile_id、vendor_session_id、transcript_path、title、title_is_manual、state、last_exit_code、created_at、last_active_at、archived_at）
- M3 增加：转录读取位置（`transcript_inode`、`transcript_offset`）、token 列和配额表。
- 对话正文以各家的转录文件为准，anyOne 只存索引。

---

## 7. 跨 Agent 调用观察（M3，只看不管）

- **识别**：会话进程树里出现 `codex exec`、`agy -p/--print`、`pi -p`、`claude -p/--print` 时，用 `KERN_PROCARGS2` 读出 argv。如果进程被重新挂到了 launchd 下，就靠它继承的 `ANYONE_SESSION_ID` 归属回原会话。只在观察面板可见时才采样（≤ 1Hz）或监听。
- **展示**：在父会话下显示紧凑的摘要行，例如 `↳ 2 个子调用运行中（codex · sol 4m，agy · neon 1m）`，包含模型（从 argv 取）、cwd、时长、CPU、存活状态。点开后，以只读抽屉的形式尾随它的输出日志（fd1/fd2 重定向的文件或 `-o` 指定的文件）。
- **告警**（对应手册里踩过的坑）：
  - fd0 是管道，启动 45 秒后 CPU 时间仍 < 0.2 秒，而且没有输出 → "疑似在等 stdin"；
  - 日志里出现 `usage limit`、`not supported`、`unauthorized` → 标红；
  - 以进程退出作为完成的依据，不看输出文件是否非空。
- **不做**：不在左栏为这类调用加会话行；不自动 kill（最多提供一个需要二次确认的手动 SIGTERM）；不改写命令；不建 worktree。

---

## 8. 性能纪律与预算

### 8.1 纪律（硬约束）

1. 主线程不做文件 I/O、git、SQLite，也不拉起进程；调用一次键盘编码不超过 100µs。
2. 不可见的会话只推进 VT 状态，不构建渲染帧；静止时 0 FPS。
3. 所有 PTY 流由单个 IO 线程负责；每个会话每轮最多读 64KB；渲染唤醒在 4ms 内合并。
4. 推给侧栏和顶栏的摘要合并到 ≤ 4Hz。
5. 回滚历史默认 10,000 行，可以配置，超出部分环形淘汰。
6. 转录文件按 `(inode, offset)` 增量读取，遇到超长行时跳过大字段。
7. git 探测一律加 `--no-optional-locks`（否则会和 Agent 的提交争 `index.lock`）；FSEvents 按仓库去抖 800ms，冷却 3 秒，最多 2 个并发，2 秒超时，使用 utility QoS。
8. 后台线程使用 utility QoS；整个 App 不用 WebView。

### 8.2 预算【目标】

以下预算只算 App 与守护进程自身，不含各家 CLI 进程；硬件为 Apple Silicon。

| 场景 | 预算 |
| :-- | :-- |
| 15 个会话全部空闲，窗口静置 10 秒以上 | CPU < 0.3%，GPU 0，磁盘 0 |
| 6 个会话流式输出，另有 1 个会话以 20MB/s 刷日志 | CPU < 25% |
| 15 个活跃会话的总内存（phys_footprint） | < 150MB（M1 按回滚上限实测后校准） |
| Finder 冷启动到可交互 | P95 < 250ms |
| 切换到已驻留会话的首帧 | P95 < 4ms |
| 按键到回显上屏 | P95 < 8.3ms |

**怎么测**：S2 录下三家真实的 PTY 字节流作为回放夹具，由压测程序并发回放，并用按键回环探针测量延迟。改动渲染或 VT 时跑 60 秒基准；里程碑验收时跑 4 小时浸泡测试，记录 `phys_footprint`，稳态后增长率应 < 5%。

---

## 9. 各 CLI 接入事实（实测于 2026-11-30；CLI 升级后先复核本节）

| 项 | claude 2.1.330 | codex 0.172.0 | agy 1.5.20 |
| :-- | :-- | :-- | :-- |
| 可执行文件 | `~/.local/bin/claude` → `~/.local/share/claude/versions/<ver>` | nvm 下的 Node 脚本 → 包内 Rust 二进制，PATH 里需要 `node` | `~/.local/bin/agy`（Mach-O） |
| 启动时指定 ID | `--session-id <uuid>` | 无 | 无 |
| 恢复 | `--resume <id>`（跨 cwd 也能命中）；`--continue` | `codex resume <id>`、`codex fork` | `--resume` / `--conversation <id>`；`--continue` |
| 转录 | `~/.claude/projects/<cwd-slug>/<id>.jsonl`，实时追加 | `~/.codex/sessions/YYYY/MM/DD/rollout-<ts>-<id>.jsonl`；首行 `session_meta` 含 id 和 cwd；有 `task_started` / `task_complete` | `~/.gemini/antigravity-cli/brain/<id>/.system_generated/logs/transcript.jsonl`；按步记录，含 model 和 token |
| OSC 7501 | 内置；先探测（二进制中有 `probe: OSC 7501 reply`） | 二进制中有 `]7501;state=`；是否先探测【待验证】 | 内置，先探测；`AGY_CLI_OSC7501=on/off` |
| 单会话设置 | `--settings <file-or-json>`；与用户设置如何合并【待验证】 | `-c key=value` 按次覆盖；`hooks` 功能为 stable（事件名与 Claude 同类，含 `PermissionRequest`） | `--settings`："for this session only, never saved" |
| 配额与费用 | statusLine 的输入含 `rate_limits.five_hour/seven_day`、`cost.total_cost_usd` | rollout 和二进制中有 `rate_limits` primary（5h）/ secondary（7d）【待验证】 | statusLine 含 `used_percentage`、`reset_time`，支持 `stack_with_default` |
| 其他 | 一轮进行中收到 stdin EOF 时，会把这一轮跑完再退出 | `--no-daemon`；`daemon_auto_start` 默认 true；通过 `WEZTERM_VERSION`、`TERM_PROGRAM` 等识别终端并选择 `notification_method`；有 `codex queue`。用户全局默认是 astra + danger-full-access + never，所以要显式传 `-m` | `--mode plan` 只出计划、不直接作答；用户的 alias 自带 `--dangerously-skip-permissions` |

- **pi 1.7.0**：会话在 `~/.pi/agent/sessions/--<cwd-slug>--/`；`--session-id <id>` 在 ID 不存在时新建会话，所以启动时就能确定 ID；**内置 OSC 7501**（CHANGELOG 记录了 working、blocked 上报，对话框可以带 permission、question、auth 类型）；`-e <ext>` 按次加载扩展；`--no-extensions` 会关闭全局扩展（用户目录里有 Orca 装的 `orca-*.ts` 扩展）；没有系统沙盒。
- **kimi 2.0.2**（以后再接）：据 Carbon 的 strings 核查，没有 OSC 7501（主控未复核）；有 `kimi session list --json`。
- **git**：同一个分支不能被两个 worktree 同时检出；codex 在 `workspace-write` 沙盒下，在 linked worktree 里执行 `git add` 会失败（写不了主仓库的 `.git`）。
- **环境**：在 `env -i` 下，`zsh -lc` 耗时 2.49 秒，`zsh -ilc` 耗时 4.10 秒，两者都能解析出全部 CLI。

---

## 10. 安全与边界

- 不写 `~/.claude`、`~/.codex`、`~/.gemini`、`~/.pi` 和用户仓库。读取是允许的，例如为了串联 statusLine 而读取用户设置。
- 守护进程的 socket 权限为 0600，并用 `getpeereid` 校验连接方与自己是同一个 uid。
- 任何令牌和密钥都不放进子进程的 argv。
- 不为了应答 Agent 的提示而合成按键。以后做"空闲时排队消息"时，只在 OSC 7501 报告 Ready 时，用 bracketed paste 投递。
- OSC 52：允许程序写剪贴板，拒绝读剪贴板。
- 不复制 GPL、AGPL 或闭源代码（cmux、Zed 的 terminal、Alacritty 主程序、Otty），只学习思路（[调研](research/terminal-landscape.md)）。
