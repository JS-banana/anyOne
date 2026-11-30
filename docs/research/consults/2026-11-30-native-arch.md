# 2026-11-30 原生架构双盲咨询：Claude 主控 × agy Carbon

> 本文是咨询记录，**不是权威规范**。定案内容以 [03-architecture-spec.md](../../03-architecture-spec.md) 和 [05-open-decisions.md](../../05-open-decisions.md) 为准。

## 方法

- 给 Carbon 的材料只有三份：中立的事实包 `brief.md`（用户已拍板的方向、本机实测事实、Otty 拆包事实、相关库的现状，以及 8 个问题，不含主控的结论）、用户的调用手册 `playbook.md`、原型参考图。三份放在隔离目录 `/tmp/aoc` 中。
- 运行命令：`command agy --dangerously-skip-permissions --model gemini-4-carbon-high -p "$(cat brief.md)" < /dev/null`，用时约 11 分钟。
- 主控草案在 Carbon 运行期间写完并封存（§2），之后才阅读 Carbon 的输出（§3）。
- Carbon 的关键新论断由主控逐条复核：
  - **OSC 7501 已内置**：`claude` 二进制中有 `probe: OSC 7501 reply` 和 `PROGRAM_STATUS:7501`；`agy` 的更新日志写着 "Added terminal status reporting over OSC 7501 … The CLI checks for support first"；`codex` 二进制中有 `]7501;state=`。
  - **libghostty-vt 有键盘编码器**：`vt/key.h`，支持 Kitty 键盘协议。
  - **Codex 有 `--no-daemon`**，且 `daemon_auto_start` 默认为 true。
  - **agy 转录路径**：`~/.gemini/antigravity-cli/brain/<id>/.system_generated/logs/transcript.jsonl`，记录中带 model 和 token。

## 1. 归因合成

| # | 议题 | 主控草案 | Carbon | 结论与理由 |
| :-- | :-- | :-- | :-- | :-- |
| 1 | 进程划分 | 单进程，守护进程以后再加 | 薄 PTY 守护进程 `anyoned`，M2 引入 | **采纳 Carbon**。我们要在 anyOne 里开发 anyOne，每次重编译重启都会杀掉正在干活的 Agent。守护进程只持有 PTY 和原始字节环，协议很少需要改。**主控补充**：重连时先回放字节环，再主动发一次窗口尺寸变化，让 TUI 整屏重绘，弥补字节环覆盖早期模式序列造成的状态缺失。Carbon 称"Otty 也为此拆分了 ottyd"，未核实：ottyd 与远程传输包放在一起，用途不明 |
| 2 | VT 引擎 | `alacritty_terminal` | `libghostty-vt` 1.0 首选，alacritty 备选，不 fork | **采纳 Carbon**。已核实 libghostty-vt 提供键盘与鼠标编码器（含 Kitty 键盘协议），alacritty_terminal 没有；Herdr（Rust）已经 vendor 了 libghostty-vt。S1 限时验证构建链，受阻就退回。**不采纳**预先抽象一个约 15 个方法的 `VtEngine` trait，改为把 VT 调用收在一个模块里，S1 定案后不保留双实现 |
| 3 | FFI | UniFFI 管控制面，C ABI 管渲染 | 只用 cbindgen 生成的 C ABI | **采纳 Carbon**。只用一套机制，构建和调试更简单 |
| 4 | 渲染数据通路 | Rust 把脏行写进 Swift 提供的缓冲 | Rust 直接写共享 `MTLBuffer` 实例数据，图集坐标由 Rust 分配，Swift 只光栅化缺失的字形 | **采纳 Carbon**，作为 M1 的方向，结构细节实现时再定 |
| 5 | 线程 | 每个会话一个读线程 | 单个 kqueue 循环，每个会话每轮最多读 64KB，渲染唤醒 4ms 合并 | **采纳 Carbon**，防止后台大量输出饿死前台回显。**不采纳**指定 tokio，后台任务先用普通线程 |
| 6 | 状态主通道 | 通过 `--settings` 注入单会话 hook | OSC 7501（三家已内置），终端应答探测 | **采纳 Carbon**（主控已复核）。零配置、零启动参数、走带内、毫秒级；hook 降为补充手段 |
| 7 | 配额与费用 | 尾随转录文件 | `--settings` 注入 statusLine，拿 5h/7d 配额和费用；codex 读 rollout | **采纳，放到 M3**。**主控补充**：用户自己在用 statusLine（claude-hud），注入会把它覆盖掉，所以必须串联调用用户原来的命令 |
| 8 | 会话身份 | claude 用 `--session-id`；codex 按 cwd 和时间匹配 | claude 和 pi 启动前指定 ID；codex 和 agy 用 `proc_pidinfo` 反查进程打开的转录文件 | **采纳 Carbon**。同一目录同时开两个会话也不会张冠李戴（S2 验证） |
| 9 | 恢复 | 按需 resume | 守护进程热重连 + 按需 resume + 视口快照 + 零轮会话兜底 | **采纳**热重连、按需 resume 和零轮兜底；**推迟**视口快照，它属于体验，不是核心 |
| 10 | 存储位置 | `~/.anyone` | `~/Library/Application Support/anyOne` | **维持 `~/.anyone`**：D-01 已锁定，路径不含空格，方便命令行和 socket |
| 11 | 启动方式 | 直接 exec 二进制 + 预设；另设 `shell` 会话类型 | 直接 execve + Launch Profiles；不起交互式 shell | 双方一致。**保留主控的 `shell` 会话类型**（Carbon 未提）：几乎零成本，也是尚未适配的 CLI 的兜底 |
| 12 | 跨 Agent 调用 | 观察进程树，按继承的 env 归属，停滞告警 | 同上，另加 fd0 管道检测、日志抽屉、防串台、不进左栏 | **合并采纳**，放到 M3 |
| 13 | worktree | 未涉及 | 按 `git-common-dir` 归并项目；codex 在 linked worktree 中自动加 `--add-dir` | **采纳归并**；**不采纳**自动加参数，因为它会改变用户的启动语义（用户的 codex 默认就是全权限），需要时在预设里配 |
| 14 | codex 共享后台服务 | 未涉及 | 交互会话加 `--no-daemon` | **S2 验证后再定**：确认默认模式下工具进程是否挂在共享服务名下 |
| 15 | 终端细节 | 未涉及 | 图片粘贴路由、拖拽路径转义、DECSET 2026 同步输出、方框和块字符程序化绘制 | **采纳**，列入 M1 验收 |
| 16 | 防休眠 | 未涉及 | 有会话在运行时持有 `IOPMAssertion` | **采纳** |
| 17 | AI 研发看不见画面 | 未涉及 | 离屏渲染出 PNG，给主控看图验收 | **采纳**，在 M0 建立 |
| 18 | 性能预算 | 粗略目标 | 详细预算、压测工具、4 小时浸泡测试 | **采纳为初始目标**，M1 实测后再校准 |
| 19 | 遥测历史 | 未涉及 | 从 M3 起写 `telemetry_hourly` | **不采纳**：各家转录本来就留在本地，做 Dashboard 时可以回填 |
| 20 | 订阅制的等价费用 | 未涉及 | 按单价表折算成 API 等价成本 | **交给用户决定**（05 Q-03） |
| 21 | 许可证 | cmux 记为 GPL | cmux 记为 AGPL | 统一按强 copyleft 处理，不复制代码 |

---

## 2. 主控草案（封存于阅读 Carbon 输出之前）


### 1. 进程与分层
- MVP 单进程：`anyOne.app` = Swift 外壳 + 静态链接的 Rust 核心 `libanyone_core`。PTY 由 Rust 核心在 App 进程内持有。
- 附带一个 Rust 小二进制 `anyone`（随 App 打包）：MVP 只做 `anyone hook <agent> <event>`，把各 CLI 的 hook 事件经 Unix socket（0600）转发给 App；以后扩成用户/Agent 可用的 CLI。
- 不做常驻 PTY 守护进程。核心按"会话管理器 + 消息接口"设计，以后可以整体挪到独立进程。触发条件：App 升级或崩溃打断长任务成为真实痛点，或需要远程/多窗口。
- 重启恢复靠各家 resume：`claude --resume`、`codex resume`、`agy --conversation`。按需恢复（用户点开时才拉起），不一次拉起全部，避免并发烧额度。

### 2. Rust 核心（crates）
- `anyone-core`：pty（portable-pty，每会话独立进程组）、term（alacritty_terminal，每会话一个读线程负责解析）、session（注册表、生命周期、启动规格、恢复）、agents（每家一个小适配：启动参数、hook 注入 JSON、转录定位与增量解析）、signals（hook socket 服务、OSC 标题/通知/BEL、进程退出）、store（rusqlite，存项目、会话、预设）、env（登录 shell 环境水合，带缓存和超时）。
- `anyone-ffi`：控制面用 UniFFI（Swift 绑定、回调事件）；渲染数据面用手写 C ABI，把可见区的脏行写进 Swift 提供的缓冲区。
- `anyone-cli`：二进制 `anyone`。
- 键盘编码放在 Rust（它知道终端模式：应用光标键、bracketed paste、kitty 键盘协议），Swift 只传原始按键、修饰键和文字。

### 3. Swift 外壳
- AppKit 窗口；侧栏、设置等用 SwiftUI；终端视图是 NSView + CAMetalLayer，实现 NSTextInputClient 以支持中文输入法的 marked text。
- Metal 渲染：CoreText 光栅化 + 字形图集；画背景、字形、光标、选区；宽字符与 CJK 回退字体。
- 只渲染可见的终端视图，并且只在有脏数据时渲染（显示刷新驱动）。
- 后台会话状态变为"等你"或"完成"时，发 UNUserNotificationCenter 通知。

### 4. 状态感知（不写配置文件）
- L0 进程：PTY 子进程退出（附退出码）。
- L1 单会话 hook（通过启动参数注入，不写配置）：Claude 用 `--settings` 挂 UserPromptSubmit / Stop / Notification（区分 permission 和 idle）/ SessionStart；agy 用 `--settings`（需验证是否支持 hooks）；Codex 用 `-c` 挂 hooks 或 `notify`（需验证）。hook 命令是 `anyone hook`，带环境变量 `ANYONE_SESSION` 和令牌。Agent 内部嵌套调用的 `claude -p` 不带这些参数，不会误报（需验证）。
- L2 终端信号：OSC 0/2 标题、OSC 9/777 通知、BEL。设置一个终端识别环境变量（类似 Otty 伪装 WEZTERM_VERSION），让 codex 发 OSC 通知（需验证）。
- L3 转录尾随（只读）：标题、模型、token；在没有 hook 时作为状态兜底。Claude 用 `--session-id` 精确定位；Codex 监听当天的 sessions 目录，用 `session_meta.cwd` + 启动时间 + hook 载荷里的 id 匹配；agy 待查。
- 禁止屏幕正则抓取。
- 状态机：starting → running ⇄ waiting(permission|question) ⇄ idle → exited | error；另加"未读完成"标记。

### 5. 启动方式
- 直接 exec 绝对路径的二进制，使用缓存的水合环境（绕过 shell 的 alias 和函数，参数由我们决定）。
- "预设"记录用户平时怎么跑：模型、思考档位、额外参数（例如 agy 的 `--dangerously-skip-permissions`、codex 的 `-m`）。
- 额外提供 `shell` 会话类型（`$SHELL -l`），几乎零成本，同时作为尚未适配的 CLI（pi、kimi）的通用兜底。

### 6. 跨 Agent 调用可见性（Phase 2，只看不管）
- 扫描会话进程树，识别 `codex exec`、`agy -p`、`pi -p`、`claude -p`，作为子项显示：模型（从 argv 取）、cwd、时长、CPU、存活状态。
- 后台进程被重新挂到 launchd 下时，用 KERN_PROCARGS2 读进程 env 里继承的 `ANYONE_SESSION` 归属回会话（需验证）。
- 长时间零 CPU、零输出就告警（对应手册里卡在 stdin 的坑）；检测 `usage limit`。

### 7. 性能纪律与预算（预算是待实测的目标）
- 每会话一个读线程（阻塞读 + 解析），UI 线程只渲染；后台会话只解析不绘制；回滚上限默认 5k～10k 行。
- 所有信号事件驱动：socket、文件监听、waitpid；进程树采样只在功能开启时 1Hz。
- 目标：20 个空闲会话时 App 自身 CPU < 1%；可见窗格按键到上屏 p95 < 10ms；后台会话 `cat` 50MB 时前台保持 60fps；每会话宿主内存典型值 < 20MB；冷启动到可交互 < 300ms（环境水合异步）。

### 8. MVP 核心（必须打通）
1. 终端内核：PTY + VT + Metal + 键盘/IME + 粘贴 + 缩放 + 回滚 + 选择复制，能完美跑三家 TUI。
2. 会话管理：项目 → 会话，按 Agent + 预设新建，切换，多会话并发。
3. 状态：运行中/等你/空闲/退出 + 后台通知。
4. 持久化与恢复。
5. 侧栏显示标题和模型。
- 推迟：Files & Diff、Dashboard（token/费用/配额）、Matrix、分屏、嵌套调用可见性、pi/kimi 适配、空闲时排队消息、worktree 辅助、主题与设置界面、守护进程、远程、`anyone` 用户命令。

### 9. 路线
- Phase 0 spike：S1 终端栈（Swift + Rust + Metal 跑三家 TUI、IME、键位、粘贴、性能）；S2 hook 注入（三家、零配置写入、嵌套调用不误报）；S3 会话身份与恢复。
- Phase 1 核心纵切（第 8 节）。
- Phase 2 遥测与观察（转录元数据、配额、嵌套调用、Files & Diff）。
- Phase 3 体验打磨（Matrix、分屏、排队消息、主题、pi/kimi、CLI）。
- 以后：PTY 守护进程、远程。

### 10. 仓库与工具链
- 根目录 Cargo workspace（`crates/*`）+ `apps/macos`（Xcode 工程）。Xcode 的构建阶段调用脚本编译 Rust staticlib，并生成 UniFFI 绑定。
- 工具链：cargo fmt / clippy / test；swift-format；xcodebuild test。删除 Bun / Biome / TS。

---

## 3. Carbon 原文（gemini-4-carbon-high；只把标题降了一级，并删掉了指向临时目录的文件链接）

以下方案基于对本目录三份材料、本机五个 Agent CLI 二进制与 `--help` 的只读实测核查，以及上游开源库（截至 2026-11）现状独立给出。全文严格区分**【已核实事实】**、**【架构推断】**与**【待验证】**，每一节均先给核心结论，再展开可执行设计。

---

### 一、整体架构

**核心结论**：采用「**极薄 PTY 宿主守护进程（`anyoned`）+ 主进程内嵌 Rust 核心（`libanyone_core.a`）+ AppKit/Metal 原生外壳（局部 SwiftUI 面板）**」的双进程架构；VT 引擎优先选用 **`libghostty-vt` 1.0（MIT）** 并用内部 Trait 隔离；FFI 采用 **`cbindgen` 生成的纯 C ABI 分层双通道**（渲染热路径利用 Apple Silicon 统一内存直写 `MTLBuffer` 零拷贝，控制面走合并事件快照），不使用 UniFFI 承载高频数据。

### 1.1 进程划分：为什么必须是「UI 主进程 + 极薄 `anyoned`」，而不是单进程或重型守护进程

**方案选择**：拆为两个进程——`anyOne.app`（Swift UI + Metal + Rust 核心状态机）与 `anyoned`（约 800 行 Rust 的无状态 PTY 文件描述符持有者与字节流中继，监听 `~/Library/Application Support/anyOne/run/anyoned.sock`，权限 `0600`）。

**选择理由**：

**支撑 AI 自举研发与日常热更新**：项目由 Claude Code 规划、Codex 编码，自举阶段每天会重编译重启 `anyOne.app` 数十次。若采用纯单进程，`anyOne.app` 退出、升级或因 UI 缺陷崩溃时，内核会关闭全部 PTY master fd 并向子进程组发送 `SIGHUP`，直接打断正在执行工具调用、跑单测或调子代理的多个 Agent TUI（【已核实事实】：Otty 同样为此拆分了 `Resources/ottyd`）。

**防御 macOS App Nap 管道反压死锁**：【架构推断】当窗口被完全遮挡时，单进程 GUI 若触发 App Nap 延迟排空 PTY 缓冲，内核 PTY 缓冲区（macOS 默认数 KB 量级）写满后，后台高吞吐输出日志的 Agent 会直接卡死在 `write(stdout)` 系统调用上；独立无界面的 `anyoned` 不受窗口遮挡型 App Nap 影响，可持续排空 PTY 并写入内存环形缓冲。

**为什么不把 VT 终端状态机也放进 `anyoned`**：如果把 VT 解析、主题、Git、SQLite 全塞进守护进程，每次改业务逻辑都得重启 `anyoned`，保活意义归零。把 `anyoned` 严格收敛为只管 `forkpty`、持有子进程 PID、维护每个会话 **4 MB 原始字节环形缓冲（Ring Buffer）**、转发 `stdin/stdout/winsize/SIGCHLD`，就能让 `anyoned` 协议几个月不变；`anyOne.app` 重启重连后，从 `anyoned` 拉取活跃会话的 4 MB 原始流喂回主进程内的 VT 引擎，Apple Silicon 单核可在 `< 5 ms/会话` 内重算出完整 TUI 画面（含 Alternate Screen 状态）。

**代价与折中**：多一次本地 `AF_UNIX` 转发（macOS 单次拷贝延迟约 `15~30 µs`，相对 120Hz 的 `8.33 ms` 帧预算可忽略）以及每个活跃会话最多 4 MB 的按需环形缓冲内存。工程上可在 Rust 内定义 `PtyBackend` Trait，M1 先用进程内 `InProcessPty` 跑通渲染，M2 无缝切换到 `DaemonPty`。

### 1.2 Rust 核心与 Swift 外壳职责边界，以及 VT 引擎选型

**Swift 外壳职责（`AppKit` 为主骨架，`SwiftUI` 仅做边缘叶节点）**：

**窗口与终端宿主视图必须用纯 `AppKit`（硬约束）**：主窗口、`NSSplitViewController`、焦点管理（First Responder）及终端视图 `TerminalNSView`（实现 `NSTextInputClient` + 宿主 `CAMetalLayer`）必须用 AppKit，**严禁用 SwiftUI 直接包终端输入层**。【架构推断】macOS 上拼音输入法预编辑（`setMarkedText` / `firstRect` 候选词窗跟随）、快捷键抢占（`performKeyEquivalent` 区分应用级 `⌘O`/`⌘⇧M` 与终端级 `Ctrl+O`/`Shift+Enter`/`Esc`）、触控板动量滚动（`NSEvent.phase`）以及图片粘贴板拦截，在 SwiftUI 焦点树下极易产生吞键和候选框漂移。

**CoreText 字形光栅化与 Metal 渲染管线放在 Swift 层**：Swift 直接调用原生 `CoreText` 将等宽主字体（如 JetBrains Mono / SF Mono）、中文回退字体（PingFang SC）、Nerd Fonts 图标与 Apple Color Emoji 光栅化进两张 Metal 纹理图集（`R8Unorm` 灰阶文字图集 + `BGRA8Unorm_sRGB` 彩色 Emoji 图集），免去在 Rust 侧跨 FFI 桥接 CoreFoundation 的繁琐胶水代码。

**SwiftUI 适用边界**：仅用于非 120Hz 敏感的周边界面——左栏「项目 → 会话」列表、顶栏配额与系统遥测胶囊、设置面板，以及后续的 Dashboard 视图，数据源统一订阅按 `≤ 4~10 Hz` 节流后的只读 ViewModel。

**Rust 核心职责（`anyone-core` 静态库）**：

负责会话注册表与生命周期状态机、干净环境变量与启动命令组装、VT 屏幕状态引擎、前置流式 `OSC` 协议拦截器、转录文件增量尾随器（JSONL Tailer）、本地 Hook/StatusLine Unix Socket 接收器、Git 工作区状态摘要、`libproc` 进程树资源采样，以及 SQLite 持久化。

**VT 引擎独立选型判断（`libghostty-vt` 1.0 vs `alacritty_terminal`）**：

【已核实事实】经检索核实，`libghostty-vt` 1.0（MIT 许可证，稳定 C ABI，零外部重依赖）已内置 `grid_introspection`、`render_state`、`formatter`、`selection`、`kitty_graphics`，且自带 **`input_encode`（`ghostty_key_event_*` / `ghostty_mouse_event_*`）键盘与鼠标转义编码器**；而 `alacritty_terminal`（Apache-2.0）只含终端网格与解析器，**不含键盘事件转义编码器**（Alacritty 的按键编码位于 GPL-3.0 的主程序包内，Zed 等嵌入方均被迫自行重写 Kitty 键盘协议编码，极易在 `Shift+Enter`、`Option+方向键` 上踩坑）。

**建议决策**：在 Rust 核心内封装 `VtEngine` Trait（约 15 个方法），**首选内嵌 `libghostty-vt` 1.0 静态库**，将官方 C 头文件直接检入仓库 `vendor/libghostty-vt/include/` 供 Codex 编码时精确对齐签名；若 Spike 1 中 Zig 交叉/静态构建链路在本地出现预期外阻力，备选退回 `alacritty_terminal` + 独立自写 ~300 行 Kitty Keyboard Protocol 编码器。**无论选哪一个，都绝不 fork 上游 VT 库**（规避 Otty 长期背负私有 `alacritty-vt`/`vte` fork 的维护债）。

### 1.3 FFI 方式与渲染数据零拷贝通路

**FFI 选择**：统一使用 **`cbindgen` 自动导出纯 C ABI（`anyone_ffi.h`）**，拆分为「零拷贝渲染平面」与「合并事件快照平面」两条通道，**不用 UniFFI**。

**理由与代价**：UniFFI 每次跨边界调用都会将结构体序列化进字节缓冲并触发堆分配，不适合 120Hz 渲染循环；若同时混用 UniFFI（冷路径）+ `cbindgen`（热路径），Xcode 构建脚本与符号调试复杂度翻倍，AI 编码也更容易在两套宏体系间出错。纯 C ABI 在热路径直传指针，在低频控制路径传递 `#[repr(C)]` 扁平结构体或单通道二进制/JSON 快照缓冲，编译链最稳、零运行时黑盒。

**Rust → Swift Metal 渲染数据零拷贝设计（针对 Apple Silicon 统一内存优化）**：

Apple Silicon 的 CPU 与 GPU 共享同一块物理内存。Swift 为当前可见终端预分配 **3 块循环复用的 `MTLBuffer`（`storageMode: .shared`）**。按单屏 `200 列 × 60 行 = 12,000 格`、每格 `32 字节` 计算，单帧实例缓冲仅 **384 KB**，三缓冲合计仅 **1.15 MB**。

定义 `#[repr(C)]` 32 字节对齐的实例结构 `GpuCellInstance`：
- `col: u16, row: u16`（4B，网格坐标）
- `glyph_or_cluster_id: u32`（4B，高位 `0` 表示单 Unicode 码点，高位 `1` 索引当帧旁路小表中的多码点组合字形如 ZWJ Emoji）
- `fg_rgba: u32, bg_rgba: u32, deco_rgba: u32`（12B，Rust 侧已完成调色板与反色/Dim 计算的最终颜色）
- `atlas_x: u16, atlas_y: u16, atlas_w: u16, atlas_h: u16`（8B，由 Rust 侧 Shelf-Packer 维护的纹理图集 UV 像素坐标）
- `flags: u32`（4B，宽字符、粗斜体、单/双/波浪下划线、删除线、超链接悬停位）

**单帧提交流程**：
1. 当帧需要绘制时，Swift 拿到空闲槽位的 `MTLBuffer.contents()` 裸指针传给 `anyone_build_render_frame(session_id, cell_ptr, capacity, missing_glyphs_ptr, &mut frame_meta)`。
2. 若该会话自上一帧后无脏区（`damage == Clean`）且光标未闪烁翻转，函数在 **`< 1 µs`** 内直接返回 `Unchanged`，Swift 跳过整个 Metal 编码提交。
3. 若有更新，Rust 短暂持锁（`30~80 µs`）直接把可见行写入 `MTLBuffer` 物理内存；遇到首次出现、尚未入图集的字形，Rust 先在 Shelf-Packer 里分配好图集坐标写入实例缓冲，同时把待光栅化的 `(codepoint, style, rect)` 填入 `missing_glyphs` 小数组（通常只有首次出现的几个字，稳态帧为 0 个）。
4. Swift 若发现 `missing_glyphs_count > 0`，调 CoreText 光栅化并 `MTLTexture.replace(region:)` 补齐纹理；随后**仅用 2 次 GPU Instanced Draw Call**（Pass 1 绘制非默认背景块与选区，Pass 2 绘制全部字形、Emoji、光标与下划线）提交 `MTLCommandBuffer`。全程零 FFI 拷贝、零 Swift 逐格循环、稳态帧零堆分配。

### 1.4 线程模型

**1. Swift 主线程（`@MainActor`，`.userInteractive`）**：独占 AppKit 事件循环（键盘、IME、鼠标、菜单）与左栏/顶栏 UI 状态绑定。**铁律**：主线程绝不执行文件 I/O、Git、SQLite 或进程拉起；调用 Rust 输入编码接口耗时严格 `< 100 µs`。

**2. Metal 渲染调度线程（高优专用 `DispatchQueue` + 按需唤醒的 `CADisplayLink`）**：默认休眠（0 FPS）；仅当 Rust 通过原子脏位图 + `CFRunLoopSource` / `DispatchSourceUserDataOr` 发出可见会话脏信号，或聚焦会话光标闪烁定时器触发时才唤醒取帧；通过容量为 3 的信号量与 GPU `addCompletedHandler` 同步三缓冲。

**3. Rust PTY & VT 实时线程（独立 `kqueue`/`mio` 循环线程，`.userInitiated` QoS）**：**绝不与磁盘/Git 任务共用线程池**。单线程非阻塞轮询与 `anyoned` 的流套接字及各活跃 VT 状态机；每个会话每轮最多消费 `64 KB` 字节片（防止后台日志洪泛饿死前台回显），并以 `4 ms` 时间窗（或收到 `DECSET 2026` 同步输出结束符 `CSI ? 2026 l` 时立即）合并触发渲染唤醒。

**4. Rust 后台遥测与存储运行时（`tokio` 双工作线程，显式设为 `QOS_CLASS_UTILITY`）**：由 macOS 自动调度至 Apple Silicon **能效核（E-Cores）**，负责 JSONL 转录文件尾随、Hook/StatusLine 套接字解析、`libproc` 进程树采样、Git Diff 统计与 SQLite WAL 异步批量落盘。

---

### 二、会话状态感知（严守「不写任何 CLI 配置文件」）

**核心结论**：完全不需要修改 `~/.claude`、`~/.codex`、`~/.gemini`、`~/.pi` 下的任何配置文件，也无需依赖脆弱的屏幕字符正则。本机只读核查实锤了一个关键事实——**`claude 2.1.330`、`codex 0.172.0`、`agy 1.5.20` 三大主力 CLI 的本机二进制均已原生内置 `OSC 7501`（Program Status Protocol）终端状态上报协议**，且 `claude` 与 `agy` 均支持不落盘的 `--settings <inline-json>` 会话级 `statusLine` 注入。据此构建「**L1 带内 OSC 7501 协议 + L2 命令行单次内存注入 + L3 转录 JSONL 增量尾随 + L4 内核进程树兜底**」四层融合方案。

### 2.1 本机核查到的关键新事实（`brief.md` 未覆盖部分）

1. **【已核实事实】三大主力 CLI 已内置 OSC 7501 状态协议**：
   - `strings ~/.local/share/claude/versions/2.1.330` 检出常量表 `PROGRAM_STATUS:7501` 及握手逻辑 `probe: OSC 7501 reply` / `probe: no reply to OSC 7501`——`claude` 启动时会向终端发送探测序列 `ESC ] 7501 ; ? ST`，收到终端应答后即原生上报状态（`idle` / `working` / `blocked` + `kind=permission|question|auth` / `done` / `error`）。
   - `strings ~/.local/bin/agy` 检出内置更新记录原文：`Added terminal status reporting over OSC 7501: in terminals that support it, the tab or window shows whether the CLI is working, waiting for your input, done, or failed... Set AGY_CLI_OSC7501=on for a terminal that supports it but doesn't answer the check`，并已修复等待后台子代理期间误报 `done` 的问题。
   - `strings` 检查本机 `codex 0.172.0` Mach-O 二进制，检出 `]7501;state=`。
   - `strings ~/.kimi-code/bin/kimi` 未检出 OSC 7501 实现。
2. **【已核实事实】不落盘获取 5h / 7d 配额与费用的原生通道已就绪**：
   - **Claude Code**：`claude --help` 证实 `--settings <file-or-json>` 接受内联 JSON 字符串；官方文档与本机二进制字符串（`five_hour`、`seven_day`、`statusLine`）证实，`statusLine` 命令通过 `stdin` 接收实时 JSON，内含 `model`、`context_window`、`cost.total_cost_usd`，以及订阅账号的 `rate_limits.five_hour.{used_percentage, resets_at}` 与 `rate_limits.seven_day.{used_percentage, resets_at}`。
   - **Antigravity (`agy`)**：`agy --help` 原文声明 `--settings` 为 `"Settings for this session only, never saved: a JSON object of settings.json keys, inline or as a file path"`；本机 `agy` 二进制字符串证实其内置 `statusLine` 外部命令机制（含 `stack_with_default` 叠加开关、`used_percentage`、`reset_time`、`thinking_tokens`，且在超过 1 分钟的长回合流式输出中会周期性刷新配额推送给 `statusLine`！）。
   - **Codex**：本机 `codex` 二进制字符串检出 `rate_limits`、`primary`、`secondary`、`resets_at`、`token_usage_record`；结合文档核实，Codex 在会话 Rollout JSONL 与内部状态中维护双窗口配额——`primary`（300 分钟 = **5h 窗口**）与 `secondary`（10080 分钟 = **7d 窗口**），且传 `-c` 参数时会走 `codex.tui.embedded_start` 独立实例而非复用旧配置守护进程。
   - **pi**：`pi --help` 证实支持 `-e, --extension <path>` 按次加载外部扩展文件，无需修改 `~/.pi`。

### 2.2 四层状态与遥测融合设计

统一内部状态枚举：`Starting` → `Ready`（空闲等输入） / `Running`（思考、生成、执行工具或等自身子代理） / `WaitingApproval`（等工具权限、提问回答或登录确认） / `Exited(0)` / `Error(reason)`。

**第一层（L1，主状态源，毫秒级）：前置流式 `OSC` 拦截器**
- 在字节流进入 VT 解析器前，Rust 零拷贝扫描器拦截 `ESC ] 7501 ; ... ST`（兼容 `BEL` 与 `ESC \` 两种终止符）：
  - 收到能力探测 `ESC ] 7501 ; ? ST` 时，立即向该会话的 PTY master fd 回写同终止符应答：
    `ESC ] 7501 ; ? : states=idle,working,done,blocked,error : kinds=permission,question,auth ST`。
  - 解析上报帧：`state=working` → `Running`；`state=blocked`（结合 `kind=permission|question|auth` 与 base64 `msg`）→ `WaitingApproval`（左栏高亮提醒用户介入！）；`state=idle|done` → `Ready`；`state=error` → `Error`。
  - **防子进程串台过滤**：记录当前会话的根 Agent 类型（如 `claude`），若收到 `app=` 字段不匹配根 Agent（例如 Claude 在 Bash 中拉起的子任务未重定向 stderr 吐出的序列），归入子调用观测器，不覆盖父会话主状态。

**第二层（L2，配额/实时上下文与二次校验）：命令行单次内存注入（零文件写入）**
- 每个会话启动时注入环境变量 `ANYONE_SESSION_ID=<uuid>`、`ANYONE_ROOT_PID`、`ANYONE_SOCK=<unix_sock>`，并通过 CLI 参数把数据导向随 `anyOne.app` 分发的内置极小二进制 `anyone-tap`（纯 Rust 写 Socket，耗时 `< 1ms`，绝不写任何用户配置）：
  - **Claude Code**：传 `--settings <inline-json>` 挂载会话级 `hooks`（`UserPromptSubmit` / `PermissionRequest` / `Stop` 等，在 `anyone-tap` 内校验 `getppid() == root_claude_pid` 彻底滤除子进程 `claude -p` 干扰）与 `statusLine` 采集器，实时拿到 `5h/7d` 配额、费用与上下文占比。
  - **agy**：传环境变量 `AGY_CLI_OSC7501=on`，并传 `--settings <inline-json>` 挂载 `statusLine` 指向 `anyone-tap`（开启 `stack_with_default: true` 且 `anyone-tap` 向 stdout 输出空串，从而既拿到流式配额/模型/思考档位，又保留 `prototype.jpeg` 中 `agy` 原生底栏）。
  - **Codex**：传 `-c 'notify=[".../anyone-tap","codex-turn-done"]'` 作为回合结束保底信号。
  - **pi**：传 `-e <AppBundle>/Contents/Resources/anyone-pi-ext.mjs` 上报生命周期、模型与 token。

**第三层（L3，标题、Token、等价费用与生成速度 `t/s`）：转录文件 `kqueue` 增量尾随**
- 使用 `kqueue`（`EVFILT_VNODE`：`NOTE_WRITE | NOTE_EXTEND`）只读监听各会话关联的本地 `.jsonl` 文件，仅 `pread()` 新增尾部字节：
  - **会话标题**：提取第一条真实用户消息，剥离系统包裹标签与首尾空白，截断至约 28 个汉字（除非用户已在 `anyOne` 内手动重命名）。
  - **Token 与等价费用（`$0.53`）**：【架构推断】观察 `prototype.jpeg` 可知，即使账号是订阅制（图中为 `Google AI Ultra`），顶栏依然显示 `$0.53`。做法是：若 CLI 原生给出 `total_cost_usd`（如 Claude Code）则直接采用；若为订阅制未返回美元金额（如 agy / Codex Pro / pi Plus），用转录流累计的 `(input_uncached, input_cached, output, reasoning)` token 数乘以 `anyOne` 内置可更新的模型单价表算出「API 等价成本」。
  - **生成速度（`94.4 t/s`）**：在 `Running` 期间按流式文本/思维块字节增量做 3 秒指数滑动平均实时估算，每步/每回合 usage 落盘后用 `(output_tokens + thinking_tokens) / step_api_duration_s` 校准锁定。

**第四层（L4，秒级退出感知与无协议 CLI 兜底）：内核进程事件与资源采样**
- 对根 PID 注册 `kqueue` `EVFILT_PROC`（`NOTE_EXIT`），进程退出 `< 1ms` 立即捕获退出码切换至 `Exited` 或 `Error`（结合尾部日志匹配 `usage limit`、`not supported`、`unauthorized` 给出明确错误标签）。
- 对暂不支持 `OSC 7501` 且无内联 Hook 的 CLI（如 **`kimi 2.0.2`**），组合 `kimi session list --cwd <dir> --json` 元数据 + 子进程树活跃度 + PTY 输出静默窗口（400ms 内有输出或子进程 CPU `> 1%` 判为 `Running`，前台进程阻塞读 TTY 且静默判为 `Ready`）。

### 2.3 开工前必须实测验证的点（见第六节 Spike 2）

1. 【待验证】`claude 2.1.330`、`codex 0.172.0`、`agy 1.5.20` 在交互模式下发出的 `OSC 7501` 精确键值格式（尤其 Codex 是否也需先收到 `?` 探测应答才激活，或受 `TERM_PROGRAM` 环境变量门控）。
2. 【待验证】当用户原本已在 `~/.claude/settings.json` 或 `~/.gemini` 中自定义了个人 `statusLine` 时，`--settings` 内联 `statusLine` 会覆盖原命令；需验证由 `anyone-tap` 只读检测并串联调用原命令的透明代理方案。
3. 【待验证】`agy 1.5.20` 的 `statusLine` stdin JSON 中 5h 与 7d 配额窗口的精确字段层级（二进制已检出 `used_percentage`、`reset_time`、`cycle_mode`、`total_remaining`）。

---

### 三、会话身份、持久化与恢复

**核心结论**：采用「**`anyOne` 自有主键 `session_id` + 外部 `vendor_session_id` 双层映射**」；支持预指定 ID 的 CLI 启动前直接注入 UUID，不支持预指定的 CLI 用 **macOS `proc_pidinfo(PROC_PIDLISTFDS)` 反查进程打开的会话文件句柄** 实现零竞态毫秒级绑定；存储采用 **SQLite（WAL 模式）+ 按会话独立的压缩视口快照文件**；恢复分「`anyoned` 热重连无缝续跑」与「跨重启 `--resume` 懒加载恢复」两级。

### 3.1 会话身份与转录文件绑定（解决同目录并发创建的竞态难题）

- **Claude Code & pi（启动前预绑定，确定性 100%）**：
  - 【已核实事实】两者分别支持 `claude --session-id <uuid>` 与 `pi --session-id <uuid>`。
  - `anyOne` 创建会话时先生成 UUID `U` 写入 SQLite，直接作为 `--session-id <U>` 传入，转录文件路径自启动第 0 毫秒即确定（Claude 为 `~/.claude/projects/<cwd-slug>/<U>.jsonl`，pi 位于 `~/.pi/agent/sessions/--<cwd-slug>--/` 下含 `<U>` 的文件）。

- **Codex、agy、kimi（启动后毫秒级反查句柄绑定，零竞态）**：
  - 【已核实事实】`codex`、`agy`、`kimi` 的 `--help` 中，新建会话均无 `--session-id` 参数（仅恢复时有 `codex resume <id>`、`agy --resume <id>`、`kimi --session <id>`）。
  - **关键踩坑预警**：如果只靠监听 `~/.codex/sessions/YYYY/MM/DD/` 或 `~/.gemini/antigravity-cli/brain/` 目录新建文件并比对 `cwd`，当用户在**同一个项目目录下几乎同时点开两个 Codex 或两个 agy 会话**时，仅凭目录与时间戳会发生张冠李戴！
  - **确定性解法**：会话进程拉起后（200ms / 500ms / 1500ms 退避检查，或收到首条 `statusLine` 回调时），Rust 调用 macOS 原生 `libproc` 的 `proc_pidinfo(pid, PROC_PIDLISTFDS, ...)` + `PROC_PIDFDVNODEPATHINFO`（对 Codex 同时扫描其 Node 包装脚本拉起的子进程 Rust `codex` 二进制 PID），直接读取**该精确 PID 当前以写模式打开的文件路径**：
    - **Codex**：直接命中 `~/.codex/sessions/YYYY/MM/DD/rollout-<ts>-<id>.jsonl`，读取首行 `session_meta` 拿到精确 `vendor_session_id`。
    - **agy**：命中 `~/.gemini/antigravity-cli/brain/<conv-id>/...` 路径（同时由 `statusLine` 通道带回 `ANYONE_SESSION_ID` + `conversation_id` 双重互证），绑定转录路径 `<appDataDir>/brain/<conv-id>/.system_generated/logs/transcript.jsonl`（【已核实事实】：本机 `agy` 二进制内嵌字符串已确认该精确路径）。
    - **kimi**：结合 `PROC_PIDLISTFDS` 与启动前后 `kimi session list --cwd <dir> --limit 5 --json` 差集锁定 `sessionId`。

### 3.2 应用崩溃、升级与整机重启后的两级恢复

**第一级：UI 进程热重连（`anyOne.app` 重启/崩溃，`anyoned` 存活）**
- `anyOne.app` 启动后连接 `anyoned.sock` 获取活跃 `daemon_pty_id` 列表，与 SQLite 中的活跃会话对齐，拉取每个会话的 4 MB 原始输出环形缓冲重放进 VT 引擎并续订实时流。所有正在跑的 Agent 进程不收信号、不断网、不丢 TUI 界面。

**第二级：整机重启或历史会话冷恢复（`anyoned` 已不在）**
- **严禁开机同时自动拉起全部历史会话**：若用户有 20 个历史会话，启动时一口气并发 spawn 20 个 Node/Bun/Go/Rust CLI 会瞬间吃掉数 GB 内存并卡死磁盘。
- **「视口快照秒显 + 点击时懒恢复（Lazy `--resume`）」机制**：
  1. 会话正常变为空闲或关闭窗口前，Rust 将当前可见屏幕通过 VT Formatter 导出为约 `4~16 KB` 的 zstd 压缩 ANSI 快照（`snapshots/<id>.vt.zst`）。
  2. 冷启动后，左栏立即展示全部项目与会话（状态置为 `Ready (休眠)`）；当前选中的会话先在 `< 5ms` 内渲染出上次保存的静态屏幕快照，或按需立即执行对应恢复命令：
     - Claude：`claude --resume <vendor_id> --model ... --effort ... --settings ...`
     - Codex：`command codex resume <vendor_id> -m <model> -c model_reasoning_effort=...`
     - agy：`command agy --resume <vendor_id> --model ... --effort ... --mode ... --settings ...`
     - pi：`pi --session <vendor_id> -e ...`
     - kimi：`kimi --session <vendor_id> -m ...`
  3. **零轮空会话兜底**：若用户在某新建会话里还没发过第一句话就重启了电脑（此时 `vendor_session_id` 为空或对应 `.jsonl` 不存在），检测到 `turn_count == 0` 时直接按原模型参数拉起全新会话，避免 CLI 报 `Session not found` 退出。

### 3.3 持久化内容与存储选型

选用单库 **`rusqlite`（开启 `WAL` 日志模式、`synchronous = NORMAL`、`foreign_keys = ON`）**，存放于 `~/Library/Application Support/anyOne/anyone.db`，配合理性分离的 `snapshots/*.vt.zst` 小文件目录。核心表结构如下：

- **`projects`**：`id`、`name`、`root_path`、`git_common_dir`（关联主仓库 `.git`，用于归拢同一仓库的多个 linked worktrees）、`pinned`、`sort_order`、`default_profile_id`。
- **`launch_profiles`**：`id`、`agent_kind`、`model`、`effort`、`extra_flags_json`（存放 `--dangerously-skip-permissions` 等应用内启动预设，替代改写 CLI 配置文件）。
- **`sessions`**：`id`、`project_id`、`worktree_path`、`branch_cache`、`agent_kind`、`vendor_session_id`、`transcript_path`、`transcript_read_offset` + `transcript_inode`（支持重启后 O(1) 断点续读几十 MB 的 JSONL！）、`title`、`title_is_manual`、`model`、`effort`、`state`、`last_exit_code`、`daemon_pty_id`、`input_tokens`、`cached_tokens`、`output_tokens`、`thinking_tokens`、`cost_usd`、`created_at`、`last_active_at`、`archived_at`。
- **`quota_windows`**：`account_scope`、`window_5h_pct`、`window_5h_reset_ts`、`window_7d_pct`、`window_7d_reset_ts`、`sampled_at`。
- **`telemetry_hourly`**：按 `(hour_bucket, project_id, agent_kind, model)` 聚合的 token 与费用流水，保证日后点开 Dashboard 秒出图表，绝不全盘重扫历史 JSONL。

---

### 四、多 Agent 并发时的性能

**核心结论**：性能上限由架构纪律决定，必须执行五条硬纪律——**隐藏会话只推进状态不构建渲染帧、静止绝对 0 FPS 按需驱动、单会话 PTY 64KB 时间片防洪泛、JSONL 严格按偏移量增量 `pread`、Git 状态合并去抖并强制打入 E-Core 且带 `--no-optional-locks`**。

### 4.1 五条核心设计纪律

1. **不可见会话零渲染开销**：15 个会话中有 6 个在后台并发流式输出时，后台会话仅在 Rust 内存里更新各自的 VT 网格（保证点击切换时 `< 4ms` 秒切），**完全不触发字形查找、不写 `MTLBuffer`、不通知 Metal**；推给左栏和顶栏的遥测摘要在 Rust 侧按 **最高 4 Hz（250ms 窗口）** 合并去重后再通知 SwiftUI。
2. **完全事件驱动渲染（Idle 0 FPS）**：禁止让 `MTKView` 空转跑满 120Hz。无脏行且光标未翻转时不编码任何 GPU 帧；窗口失焦超过 10 秒自动暂停光标闪烁定时器，使后台挂机能耗降为 0。
3. **单 PTY 公平时间片与背压（防日志洪泛）**：当后台某个 Agent 跑编译或 `cat` 大文件产生 `50 MB/s` 输出时，VT 线程每轮事件循环对单个 PTY 最多读取 `64 KB` 即让出给其他会话（特别是当前聚焦会话的键盘回显），渲染脏通知按 `4 ms` 合并。
4. **O(Delta) 转录读取与有界回滚行**：JSONL 尾随器严格按 `(inode, offset)` 只读新增字节，单行超长（如超大 `tool_result`）采用流式字段提取或跳过大字段正文；每个活跃会话 VT 回滚历史上限设为 `10,000` 行，超出部分环形淘汰。
5. **Git 仓库监控的「不抢锁 + 限并发 + 能效核隔离」**：
   - 【踩坑预警】见 `prototype.jpeg` 中 `js-motion` 有 `1104` 个变更文件！若每次文件变动都全速跑 `git status` / `git diff`，不仅吃满 CPU，**而且 `git status` 默认顺手刷新索引写 `.git/index.lock`，会导致正在该仓库提交代码的 Agent 撞上 `index.lock File exists` 报错失败！**
   - **强制规范**：所有 Git 探针必须加 **`git --no-optional-locks`**；基于 FSEvents 按仓库做 `800ms` 静默去抖 + 最短 `3s` 冷却间隔（忽略 `node_modules`、`target`、`.git/objects`）；全局最多并发 2 个 Git 子任务，线程与子进程显式绑定 `QOS_CLASS_UTILITY`（跑在 Apple Silicon E-Core 上），单次超时 2 秒熔断。

### 4.2 可度量的性能预算（仅计 `anyOne.app` + `anyoned` 自身，不含各 CLI 子进程）

目标硬件基准：Apple Silicon（M1~M4），macOS 15+，120Hz ProMotion 屏幕。

- **全空闲挂机预算**（打开 6 个项目、15 个会话，全部 `Ready`，窗口静置 > 10s）：
  - CPU 占用：`< 0.3%`（单核 100% 口径）；GPU 占用：`0.0%`；磁盘读写：`0 B/s`。
- **高并发负载预算**（15 个驻留会话，其中 **6 个会话同时以 100 token/s 流式输出** + 1 个后台会话以 `20 MB/s` 刷构建日志，前台单会话 120Hz 交互）：
  - `anyOne.app` + `anyoned` 合计 CPU：`< 25%`（其中 P-Core `< 12%`）。
  - 物理内存占用（`phys_footprint`，与活动监视器「内存」列一致）：单会话启动 `< 65 MB`；每增加 1 个活跃会话增量 `≤ 6 MB`；15 个并发活跃会话总计 **`< 150 MB`**。
- **关键交互延迟预算**：
  - Finder 冷启动至主界面与左栏可交互：**P95 `< 250 ms`**（绝不同步等待 2.49s 的 `zsh -lc`）。
  - 左栏点击切换已驻留会话至首帧上屏：**P95 `< 4 ms`**（无白屏闪烁）。
  - 聚焦终端按键 `keyDown` 至本地 PTY 回显帧上屏：**P95 `< 8.3 ms`**（1 个 120Hz 帧周期内）。

### 4.3 怎么测（自动化基准与门禁）

1. **内置压测套件 `anyone-bench`**：用 Rust 编写伪 Agent 发生器，同时拉起 6 个回放真实 `claude`/`codex`/`agy` 录制流（含 `DECSET 2026` 同步块、CJK、真彩色、OSC 7501 与高速 JSONL 追加）的子进程 + 1 个 `vtebench` 洪泛流 + 1 个按键回环探针（记录 `write(master)` 到 Metal `addCompletedHandler` 的 `CACurrentMediaTime()` 差值分布），每次改渲染或 VT 代码自动跑 60 秒并断言 P95 延迟与峰值内存。
2. **4 小时浸泡泄漏测试（Soak Test）**：利用 `task_info(TASK_VM_INFO)` 每分钟记录 `phys_footprint`，连续切换会话与重放输出 4 小时，要求稳态后内存增长率 `< 5%`（拦截 FFI 未释放缓冲、Metal 纹理泄漏与 SQLite 未归还连接）。

---

### 五、跨 Agent 调用的可见性

**核心结论**：严格恪守「**只做被动可观测与防污染隔离，绝不做编排、拦截或代管**」的边界。结合 `playbook.md` 的实战痛点，产品最该做的是两件事：**① 彻底隔离父子 Agent 状态防止串台；② 基于内核进程树与打开句柄，在父会话下提供一个零侵入的「后台子调用只读观测条」**，自动识别 `playbook.md` 里的「未关 stdin 挂起」、「配额耗尽秒退」与实时日志，但不介入主控 Agent 的任何控制流。

### 5.1 必须做的底线：防串台与防侧栏污染

- **状态隔离**：当主控 Claude 在面板内通过 Bash 执行 `codex exec ...`、`agy -p ...` 或 `claude -p ...` 时，子调用继承的环境变量中含父会话的 `ANYONE_ROOT_PID`。所有 Hook/Tap 与 OSC 7501 解析器严格比对根 PID 与根 Agent 类型——子调用结束或报错绝不把正在汇总复核的父会话改成 `Ready` 或覆盖父会话的模型、标题与会话 ID。
- **不自动塞入左栏主列表**：非交互一次性调用（带 `exec`、`-p`、`--print` 参数）绝不自动生成左栏平级会话行，防止一轮多切片派活把左栏冲出几十条已退出的临时记录。

### 5.2 该做且性价比极高的能力：父会话下的「子调用观测抽屉（只读）」

完全不需要用户改写 `playbook.md` 里的命令或套壳脚本，仅凭 macOS `kqueue`（监听父会话进程树的 `NOTE_FORK | NOTE_EXEC | NOTE_EXIT`）+ `sysctl KERN_PROCARGS2`（读取子进程命令行参数）+ `proc_pidinfo(PROC_PIDLISTFDS)`（读取子进程 `cwd` 与 `fd 0/1/2` 重定向目标路径），即可零侵入提取全部关键现场：

1. **左栏与顶栏微提示**：当检测到某会话树下挂有活跃的 `codex exec` / `agy -p` / `pi -p` 子进程时，在父会话卡片下展示紧凑摘要行，例如：`↳ 2 子调用运行中 (codex · gpt-6.2-sol 4m, agy · neon 1m)`。
2. **精准命中 `playbook.md` 踩坑 1（stdin 未关闭空等告警）**：【架构推断】若检测到子进程含 `codex exec` 或 `pi -p`，其 `fd 0` 类型为匿名管道（`PROX_FDTYPE_PIPE` 而非 `/dev/null` 或普通文件），且启动满 45 秒后子进程累计 CPU 时间 `< 0.2s`、输出日志文件为 0 字节，立即在摘要行亮起黄色告警徽标：`⚠ 疑似等待未关闭的 stdin 管道`！
3. **精准命中 `playbook.md` 踩坑 2/3/4（只读日志尾随与配额报错高亮）**：直接定位子进程 `fd 1`/`fd 2` 及 `-o` 指向的 `/tmp/wo/*.log` 文件，点击子调用胶囊即可在右侧滑出只读抽屉实时滚动查看日志；一旦日志匹配到 `usage limit`、`not supported`、`unauthorized` 或退出码非 0，立即标红提示（严格以进程退出判定完成，不因输出文件非空误报完成）。

### 5.3 明确不做的边界

- 不提供派活单图形化表单，不替主控创建或清理 git worktree；
- 不拦截、不改写主控 Agent 执行的 shell 命令；
- 不提供自动重试、不替主控 `kill` 子进程（倘若用户在抽屉里想要手动终止失控子进程，最多只放一个需二次确认的手动 `SIGTERM` 按钮，绝不自动干预）。

---

### 六、最小核心范围与实施路线

**核心结论**：开工前先花 **1.5~2 天完成 4 个技术验证（Spikes）** 消除全部【待验证】项并录好真实回放夹具；随后按 **M0（工程骨架与秒开环境）→ M1（单会话 120Hz 原生终端）→ M2（`anyoned` 保活 + 多项目会话管理与恢复，达成自举）→ M3（无配置状态/配额顶栏 + Git Diff 摘要 + 子调用观测）** 四步交付核心。Matrix、Dashboard 图表、内置文件查看器与消息排队全部推迟到自举稳定之后。

### 6.1 开工前必做的 4 个技术验证（Spikes）

**Spike 1：`libghostty-vt` 1.0 静态链接与输入/渲染快照验证（0.5 天）**
- **验证内容**：在 Rust 测试包中静态链接 `libghostty-vt` 1.0，跑通字节喂入、网格读取、CJK 宽字符折行，以及 `input_encode` 对 `Shift+Enter`、`Ctrl+O`、`Esc`、滚轮与 Bracketed Paste 的编码输出。
- **通过标准**：`cargo test` 全绿；100 MB 真实 ANSI 流解析耗时 `< 250 ms`；输出序列经核对与 `claude`/`codex`/`agy` 预期按键完全一致（若静态编译受阻超 4 小时，立即切 `alacritty_terminal` 备选方案）。

**Spike 2：三大 CLI 无配置状态协议（OSC 7501）与 `--settings` 遥测实测（0.5 天）**
- **验证内容**：在独立临时测试目录下各跑一次交互式 `claude`、`codex`、`agy` 与 `pi`：① 验证应答 `ESC ] 7501 ; ? ST` 后三家吐出的完整状态帧；② 验证 `claude --settings` 与 `agy --settings` 注入 `statusLine`/hooks 拿到的完整 stdin JSON 字段（特别是 5h/7d 配额字段），以及与用户既有配置的合并行为；③ 验证 `codex -c notify=...`（及 `--no-daemon`）下的进程树结构与 `rollout-*.jsonl` 配额字段。
- **通过标准**：保存三家真实 PTY 字节流与 JSONL 样本作为后续自动化测试 Fixture；实测前后对 `~/.claude`、`~/.codex`、`~/.gemini`、`~/.pi` 做目录树哈希校验，确认 **0 字节改动**。

**Spike 3：AppKit 中文输入法（IME）+ Metal 双图集 + 剪贴板贴图验证（0.5 天）**
- **验证内容**：最小 `TerminalNSView` Demo，验证拼音输入法下划线与候选词框坐标映射，以及截屏入系统剪贴板后在 `claude`、`codex`、`agy` 内粘贴图片所需的按键/粘贴板交互方式（【已核实事实】：`prototype.jpeg` 明确展示了 `1 image(s) (47 KB)` 贴图场景）。
- **通过标准**：中文输入无吞字、候选框紧贴光标；系统截图后在终端内粘贴可成功被三家 CLI 识别为图片附件。

**Spike 4：Finder 冷启动非阻塞 Shell 环境提取验证（0.25 天）**
- **验证内容**：模拟 `launchd` 空环境启动 App，验证「首屏先读本地缓存秒开 + 后台跑非交互 `/bin/zsh -lc 'env -0'`（不带 `-i`，避开 4.10s 耗时与 `.zshrc` 里的 Otty `codex` 包装函数）更新 PATH 快照」。
- **通过标准**：Finder 双击首屏 `< 200 ms`；准确解析出 nvm 下的 `codex` 及 `~/.local/bin` 下的 `claude`、`agy`、`pi`、`kimi`，且环境干净无 `OTTY_*` / `WEZTERM_VERSION` 残留。

### 6.2 核心实施路线与每步验收标准

**第 1 步（M0）：跨语言工程骨架、离屏视觉自检与环境加载器（约 2 天）**
- **内容**：搭建 Cargo Workspace + Xcode/SwiftPM 工程、`cbindgen` 自动生成头文件、SQLite WAL 初始化、环境快照加载器，以及 **`--headless-render-test` 离屏导出 PNG 工具**（供主控 Claude Code 后续直接看图验收渲染质量，见第八节）。
- **验收标准**：单条脚本完成 Rust + Swift 全量构建与测试；Finder 启动空壳 `< 200 ms` 并正确识别本机 5 个 CLI。

**第 2 步（M1）：单会话 120Hz 原生 Metal 终端全闭环（约 4~5 天）**
- **内容**：接入 VT 引擎、前置 `OSC` 扫描器（`7501`、`8`、`52`）、`MTLBuffer` 零拷贝实例写入、CoreText 灰阶+Emoji 双图集、AppKit 键盘/IME/选区复制/智能贴图。
- **验收标准**：在单窗口中流畅交互运行 `claude`、`codex`、`agy`；真彩色像素画、中英文混排对齐、`Shift+Enter` 换行、`Esc` 取消、粘贴截图全部正常；静止 0% GPU，`anyone-bench` 达到第四节延迟预算；离屏渲染截图经主控视觉复核无错位。

**第 3 步（M2）：`anyoned` 守护进程保活 + 左栏「项目 → 会话」管理与恢复（约 4 天）**
- **内容**：落成 `anyoned` Unix Socket 与 4 MB 环形缓冲热重连；实现左栏项目分组、启动预设（模型/思考档位/权限参数）、Worktree 路径关联、`session_id` 与外部会话 ID 绑定、视口压缩快照与冷启动懒 `--resume`。
- **验收标准**：并发跑起 3 个项目共 6 个不同 Agent 会话；流式生成中途 `kill -9` 杀掉 `anyOne.app` 再重开，6 个会话零中断恢复画面；杀掉 `anyoned` 模拟重启后点选任意历史会话可准确 `--resume` 接续原对话。**至此达成自举里程碑：后续全部切片改在 `anyOne` 内部运行 Claude Code 与 Codex 开发！**

**第 4 步（M3）：无配置四层状态机、顶栏配额/遥测胶囊、Git Diff 与子调用观测（约 4 天）**
- **内容**：合入 `OSC 7501` + `--settings` `statusLine`/hooks 内存通道 + JSONL 尾随器；完成左栏实时状态徽标（Ready / Running / WaitingApproval / Error）、首问自动标题、底部运行中计数、`Files & Diff (+N -M [K])` 异步监控；完成顶栏模型/档位、5h/7d 配额圆环、Token/等价费用/`t/s`、系统 CPU/内存曲线；完成跨 Agent 子调用只读观测条与防空闲休眠开关。
- **验收标准**：6 会话并发压测下满足第四节全部 CPU/内存/延迟指标；全程 `~/.claude`、`~/.codex`、`~/.gemini`、`~/.pi` 零文件改动；人工制造未关 stdin 的 `codex exec` 与超限报错能准确弹出告警。

### 6.3 明确推迟清单与重启条件

- **Matrix 网格总览（`⌘⇧M`）**：推迟至 M3 自举稳定运行 **至少 1 周且零渲染崩溃** 后启动；届时直接复用 `GpuCellInstance` 缩略视口并限制非聚焦格 `10~15 FPS`。
- **Dashboard 遥测图表页**：推迟至 Matrix 之后；但 M3 阶段必须把 `telemetry_hourly` 聚合写入 SQLite，保证自举第一天起统计数据完整沉淀。
- **内置 Files & Diff 查看器（`⌘O`）**：推迟至 M4；M3 阶段左栏先展示精准的 `+1887 -909 [12]` 统计，点击可先呼出快速只读 `git diff` 弹层或跳外部编辑器，不在早期陷入自研代码编辑器泥潭。
- **Agent 忙时排队消息自动投递**：推迟至 M4，且重启前提是 **会话 `Ready` 与 `WaitingApproval` 区分准确率在真实自举中零误判**（防止把排队提示词误敲进危险命令确认框；Codex 可优先对接其原生 `codex queue --thread <id>` 子命令）。
- **远程主机（SSH/QUIC）与内置 WebKit 浏览器**：一期明确不做。

---

### 七、向现有标杆产品与开源项目学习什么

**核心结论**：学习 Ghostty 的「**纯状态 VT 核心 + 原生平台外壳 + OSC 7501 带内协议**」与 Alacritty 的「**双 Pass 实例渲染 + 架式图集**」，吸收 Otty 的「**`ottyd` 保活与 PID 防串台意识**」但坚决摒弃其「篡改全局 CLI 配置与 `.zshrc`」的做法；严格把控开源许可证红线。

### 7.1 许可证合规红线（AI 编码派活单必须写死）

- **`libghostty-vt` 1.0 / Ghostty（MIT）** 与 **`alacritty_terminal`（Apache-2.0）**：商业与闭源均友好，可合法直接链接使用并参考其公开协议设计。
- **`cmux`（`manaflow-ai/cmux`，经检索确认为 AGPL-3.0）**、**`Zed` 主工程及 `crates/terminal`（GPL-3.0）**、**`Alacritty` 主程序二进制层（GPL-3.0）**：具强传染性，**严禁复制、改写或让编码 Agent 参考其源码文件**，仅从公开架构文章与黑盒交互层面借鉴思路。
- **`Otty`（闭源专有）**：仅从公开特性说明与本机外部集成脚本行为总结经验教训，绝不逆向或抄袭着色器与二进制逻辑。

### 7.2 具体借鉴点与反面规避

**向 Ghostty 学「协议先行」与「边界克制」**：Ghostty 将跨平台部分严格限制在无 UI 的 `libghostty-vt`，把输入法、字体和窗口完全交给 AppKit；同时推动 `OSC 7501` 让 Agent 自己上报 `working / blocked(permission) / idle`，彻底终结了终端靠正则猜屏幕文字的历史。`anyOne` 应原生支持 `OSC 7501`、`DECSET 2026`（同步输出防闪烁）与 Kitty 键盘协议。

**向 Alacritty 学「极简 GPU 批处理」与「脏区锁粒度」**：两轮 Instanced Quad Draw Call 画完全屏背景与文字，配合增量脏行追踪（`Damage`），让 Rust 与渲染线程之间的持锁窗口压缩到几十微秒。

**向 Zed 学「后台工作区快照去抖」**：多仓库并行改动时，所有 FSEvents 与 Git 计算在后台低优先级队列中合并成不可变快照再一次性推给 UI，绝不让文件风暴卡顿主线程。

**以 Otty 为鉴（取其精华，去其糟粕）**：
- **学它的两处工程实战**：一是拆出 `ottyd` 守护进程 + `vt_dump` 终端快照解决重开恢复；二是敏锐发现面板内再调 `claude -p` 会产生 Hook PID 串台并加以上报父进程校验。
- **坚决抛弃它的两处败笔**：一是往用户 `~/.claude/settings.json` 写死脚本、往 `.zshrc` 注入 `codex()` 函数并伪造 `WEZTERM_VERSION`（直接导致用户在 `playbook.md` 里跑命令还得写 `command codex` 绕过污染！）；二是在单一二进制里堆砌 QUIC、HTTP 栈、Markdown、语法高亮与 WebKit，导致体积膨胀和焦点变重。

**以 cmux 为鉴**：借鉴其「左栏垂直工作区 + 后台待介入会话高亮提醒环 + 暴露本地控制 Socket 供脚本查询」的清爽体验；但**绝不效仿其 fork Ghostty 未稳定内部渲染接口 `ghostty.h` 的做法**，自握 ~600 行可控的 Swift Metal 网格渲染器，升级主动权永远在自己手里。

---

### 八、风险、遗漏和更好的做法（独立诊断）

**核心结论**：当前方向整体非常扎实（「原生 + 直接跑原生 TUI + 不做编排层 + 不写 CLI 配置」四个判断全部正确，没有方向性硬伤），但 `brief.md` 存在 **6 个极易在落地时踩出大坑的架构遗漏与风险**，必须在设计期补齐。

### 8.1 遗漏一：「不写 CLI 配置」与「用户强依赖的别名/默认参数」之间的断层

**事实依据**：`brief.md` 3.2 与 `playbook.md` 显示，用户日常敲 `agy` 实际依赖 zsh alias 自带的 `--dangerously-skip-permissions`；而 `~/.codex/config.toml` 默认模型是不想用的 `astra`，每次都必须显式传 `-m gpt-6.2-sol -c model_reasoning_effort=...`；同时 GUI 从 Finder 启动既拿不到 `.zshrc` 里的交互式 alias，跑 `zsh -ilc` 又要白等 4.10 秒且会引出 Otty 的壳函数污染。

**更好的做法**：
1. **绝不在 PTY 里先起交互式 `zsh` 再发命令字符串**，而是由 `anyoned` 直接 `execve` 目标 Agent 可执行文件——新建会话从 4.1 秒降到 `< 50 ms`，且天然免疫 `.zshrc` 里 Otty 的函数劫持。
2. 在 `anyOne` 自有数据库里内建 **「Agent 启动预设（Launch Profiles）」**（对应 `prototype.jpeg` 左栏的 `[• 默认]` 标记）：把 `codex` 默认模型 `gpt-6.2-sol` + `high`、`agy` 默认 `--dangerously-skip-permissions` + `gemini-4-neon-high` 等参数保存在 `anyOne` 内部配置中，启动会话时自动拼接到命令行参数上——**既 100% 不碰任何 CLI 配置文件，又比 shell alias 更透明可控**。

### 8.2 遗漏二：Git Worktree 在「项目 → 会话」树中的建模，以及 Codex 沙盒死锁

**事实依据**：`playbook.md` 核心铁律是「每个并行 Agent 一个 git worktree」；而 `brief.md` 3.2 已实测发现：**Codex 在 `workspace-write` 沙盒下，在 linked worktree 里执行 `git add` 会因写不了主仓库 `.git` 目录而失败**。

**踩坑后果**：若左栏把每个目录路径当成独立「项目」，开 3 个 worktree 就会把左栏拆散成 3 个孤立项目；若进 linked worktree 跑 Codex 忘了加主仓库 `.git` 可写权限，Agent 改完代码最后一步提交必挂。

**更好的做法**：
1. **以 `git rev-parse --git-common-dir` 归并项目**：同一个主仓库派生的所有 linked worktree 自动归入左栏同一个项目名下，在会话行展示各自的分支/worktree 小标签，并支持新建会话时一键勾选「在新分支 Worktree 中启动」。
2. **自动补齐 Linked Worktree 沙盒参数**：当 `anyOne` 检测到目标会话目录是 linked worktree（`.git` 是文件而非目录）且启动的是非 `danger-full-access` 的 `codex` 时，自动在命令行追加 `--add-dir <主仓库 .git 绝对路径>`（纯命令行传参，零配置写入），彻底根治该死锁。

### 8.3 遗漏三：Codex `0.172.0` 默认共享后台 `app-server` 守护进程的隐蔽副作用

**事实依据**：本机实测 `codex --help` 与 `codex features list` 发现，`codex 0.172.0` 已默认开启 `daemon_auto_start = true` 与 `tui_app_server = true`，并新增了 `--no-daemon` 参数；同时二进制字符串显示传入 `-c` 等命令行覆盖参数时会走 `codex.tui.embedded_start`。

**风险分析**：若某个 Codex TUI 会话复用了后台共享 `app-server` 守护进程，实际发起网络请求和拉起子命令的父进程会变成全局 `app-server` 而非当前面板 PTY 下的子进程，导致按会话统计 CPU/内存与追踪跨 Agent 子调用失效，且单点 daemon 异常会波及全部会话。

**更好的做法**：对 `anyOne` 拉起的交互式 Codex 会话显式附加 `--no-daemon`（同时本身也会传 `-c` 覆盖参数），强制每个会话自包含运行，保证进程树归属、环境变量与生命周期隔离 100% 干净（另外后续可评估只读调用 `codex app-server` 的配额查询接口作为补充）。

### 8.4 遗漏四：剪贴板截图粘贴、拖拽转义与 TUI 同步输出防闪烁

**事实依据**：`prototype.jpeg` 主区第一条消息就挂着图片附件 `1 image(s) (47 KB)`；且 `claude`（Ink）、`codex`（Ratatui）、`agy`（BubbleTea）全都是高频局部重绘的现代 TUI。

**容易踩的坑**：① 自研 macOS 终端处理 `⌘V` 时若只读 `NSPasteboard` 的 `.string` 类型，用户截图后按粘贴会毫无反应；② 拖入带空格/中文路径的文件未做 shell 转义；③ 漏实现 `DECSET 2026`（Synchronized Output）导致 Agent 思考动画高速刷新时文字上下撕裂闪烁。

**更好的做法**：把 **`DECSET 2026` 帧原子提交**、**`⌘V` 图文智能粘贴路由**（剪贴板仅含图片时自动转换为对应 CLI 的贴图按键或落盘临时 PNG 注入路径）、**拖拽文件自动 POSIX 转义 + Bracketed Paste** 列入 M1 必过验收项，绝不当成后期边角体验。

### 8.5 遗漏五：macOS 自动休眠导致多 Agent 后台长任务集体断线

**事实依据**：Otty 安装包里专门带了 `otty-sleep-helper`；`playbook.md` 中一轮并行开发与盲评动辄运行 10~30 分钟。

**更好的做法**：无需单独做 helper 二进制，直接在 `anyOne`（或 `anyoned`）内调用 macOS IOKit 原生接口 `IOPMAssertionCreateWithName(kIOPMAssertionTypePreventUserIdleSystemSleep, ...)`——只要当前存在 `>= 1` 个会话处于 `Running` 状态，就自动持有防空闲休眠锁（屏幕仍可正常熄屏省电，但系统不断网不挂起 CPU）；所有会话回到 `Ready` / `Exited` 后立即释放锁。

### 8.6 风险六：AI Agent（Claude Code + Codex）研发跨语言 GPU 应用的「盲写」风险

**风险分析**：Codex 擅长写逻辑清晰的 Rust 与 Swift 代码，但在无头命令行里看不见 Metal 渲染画面，遇到「Retina `contentsScale` 2x 缩放发虚、CJK 基线偏高 3px、真彩色半块字符 `▀`/`▄` 留出 1px 缝隙（`prototype.jpeg` 里彩虹 Logo 的经典渲染坑！块字符必须用几何像素填充而不能直接走字体字形，否则行高留白会把像素画切成条纹！）」等问题时，单靠编译通过无法发现。

**更好的做法（强烈建议纳入 M0）**：
1. **Box Drawing 与 Block Elements（`U+2500..U+259F`）程序化像素绘制**：在着色器或图集生成器中按精确单元格像素宽高程序化生成框线与半块字符（`▀` `▄` `█`），绝不依赖字体文件自带字形，一次性保证 `prototype.jpeg` 中的 TUI 边框与彩虹像素 Logo 严丝合缝。
2. **给主控 Claude Code 配备「离屏渲染看图验收闭环」**：M0 即提供命令行入口 `anyOne --render-fixture <vt_file> --out /tmp/check.png`，直接用正式的 Metal 管线离屏渲染出 2x Retina PNG。每次 Codex 改完渲染或布局代码，主控 Claude Code 跑测试生成 PNG 并亲自读图比对基线与 `prototype.jpeg`，把「盲写 GUI」变成确定性的闭环工程。

---


### 参考来源
- Ghostty 官方文档与 `libghostty-vt` 1.0 发布说明（ghostty.org / mitchellh.com）
- OSC 7501 Program Status Protocol 规范说明（2026-10，mitchellh.com）
- Claude Code 官方文档：`settings.json` 层级合并、`hooks` 与 `statusLine` JSON 结构（claude.com）
- OpenAI Codex CLI 配置与双窗口 `rate_limits`（`primary` / `secondary`）及 `hooks` 说明（openai.com）
- cmux 仓库与许可证信息（`manaflow-ai/cmux`，AGPL-3.0）
- Kimi Code CLI 官方文档：https://moonshotai.github.io/kimi-code/
