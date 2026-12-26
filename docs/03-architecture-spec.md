# 系统架构规范（v2.0）

> 本文记录 anyOne 的架构与必须遵守的实现约束，细节以代码和测试为准。方向依据 [ADR-0005](adr/0005-native-terminal-host-and-cli-native-delegation.md)（原生终端宿主，跨 Agent 调用交给各家 CLI）与 [ADR-0006](adr/0006-swift-shell-rust-core-and-pty-host.md)（Swift 外壳 + Rust 核心 + 薄 PTY 守护进程）。2026-12-18 由 v1.0 压缩而来，逐次实测记录见 git 历史。

---

## 0. 定位与原则

anyOne 是 macOS 原生终端：普通 Shell 与各家 Agent 的原生 TUI 共用同一工作区，按项目组织会话，显示状态、通知、调用关系和用量，按需恢复会话。

1. **只托管，不编排**：不派活，不拦截审批，不替 Agent 按键。Agent 之间的调用由它们自己用命令行完成，产品最多只做观察（§7）。
2. **不写任何 CLI 配置**：只通过启动参数、环境变量、终端协议应答和只读读取转录文件接入。
3. **业务逻辑在 Rust 核心**：Swift 只负责界面、输入和渲染；守护进程只负责持有 PTY。
4. **性能纪律优先于功能**（§8）。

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

- **`anyoned` 只做**：拉起 PTY 子进程并取得控制终端（§4.3）；持有 master fd 与子进程；为每个会话维护原始输出字节环（1MiB）；转发输入与窗口尺寸；按 §4.3 关闭会话；上报退出码；列出会话。**不做** VT 解析、状态判断、SQLite、git、遥测，所以协议很少需要改，App 可以随意重启。
- **协议 v1**：u32 小端长度 + u8 类型 + 载荷，单帧 ≤ 1MiB，`input`/`output` 每帧 ≤ 64KiB；请求带 `request_id`，非法帧只断开该客户端。`hello` 只按协议号判断兼容，`hello` 与 `shutdown` 的帧布局永久冻结。请求有 `spawn`、`attach{from}`、`detach`、`input`、`resize`、`restore`、`close`、`list`、`shutdown`，以及仅释放已结束会话的 `reserveExited`/`resolveExited`（能力在握手里协商）；事件有 `attached`、`output{offset}`、`input_flushed`、`lagged`、`detached`、`exit`、`sessions`。
- **回放与发送**：环内位置是会话内单调递增的 u64 偏移。`attach{from}` 在环内时原样回放；已被覆盖时先给“模式恢复字节”再从环头回放并标记 `truncated`。每个挂接会话只有一个读游标，回放与实时共用；慢客户端被覆盖时发 `lagged` 并解除挂接。
- **背压**：有挂接方时按它的消费速度读 PTY（落后达 `min(512KiB, 环/2)` 暂停，降到一半恢复）；没有挂接方时照常读空，App 不在时子进程永不阻塞。
- **独占挂接**：同一会话同时只能有一个客户端，否则多个 VT 会重复应答终端查询，乱码打进 Agent 输入框。
- **存活与关闭**：根进程未回收或进程组未清空即视为存活，无法确认时保守按存活处理。`close` 按 §4.3 升级直到进程组清空；关闭中的会话拒绝新的挂接。
- **版本与更新**：`daemon_version` 带可执行文件身份。与 App 期望不一致时，没有存活会话就自动替换；有会话只提示，由用户确认后用握手时取得的审计令牌发 SIGTERM（不升级为 SIGKILL），会话转休眠，点开时按原对话恢复。
- **生命周期**：守护进程是所有 Agent 的宿主，只有显式 `shutdown`、SIGTERM 或空闲 10 分钟（无会话无客户端）才能停服；端点故障只记日志、退避重试。打包后是 `Contents/Helpers/anyoned.app`（`LSBackgroundOnly`），经 `/usr/bin/open -g -j -n` 由 LaunchServices 启动，不作为 App 的子进程，否则 App 退出后 Dock 指示灯不灭、强制退出会连带结束全部 Agent。`run/anyoned.lock` 全程 `flock`，任何路径都不删；不修改 `umask`（会被子进程继承）。
- **App 重连**：列出会话，逐个 `attach` 并把回放喂给 VT；到达 `attached.end` 之前丢弃引擎的查询应答与通知、BEL、OSC 52 等副作用，暂存用户输入，到达后按恢复出的真实模式编码。只对可见且处于备用屏的会话做整屏重绘：列数减 1，25ms 后恢复（两次改尺寸必须有间隔，SIGWINCH 不排队）。列出和挂接不拉起守护进程，只有新建会话才拉起。
- **模式恢复字节**：模式变化时（≤ 4Hz）核心用引擎 formatter 生成当前模式（备用屏、键盘协议、鼠标、bracketed paste 等）加光标形状、标题与 OSC 7501 状态，经 `restore` 交给守护进程保存，只在环被覆盖时使用。

---

## 2. Rust 核心

### 2.1 仓库布局

目录与各部分职责见 [AGENTS.md 仓库地图](../AGENTS.md#仓库地图)。

外壳用 SwiftPM 加打包脚本，不用 Xcode 工程：清单全是文本，Agent 能直接改，diff 可读。`anyone-core` 依赖 `anyoned` 的 lib（正常构建只用 `protocol`，测试可内嵌 `server`），依赖方向不能反过来；`anyone` 命令行只依赖 serde_json 与 libc。

### 2.2 核心模块

| 模块 | 职责 |
| :-- | :-- |
| `vt` | 唯一接触 VT 引擎的地方：`libghostty-vt` 1.0.2 官方 xcframework 静态库（固定版本与 sha256，不 fork，不对外暴露引擎类型）。每个会话的句柄放在一把锁里，`io` 线程每次持锁喂 ≤ 64KB，渲染与键盘编码只短暂持锁。**终端效果全部走引擎回调**：查询应答经 `WRITE_PTY` 写回、OSC 7501（引擎内置探测应答与解析）、标题、OSC 9/777 通知、BEL、OSC 52 只写不读、同步输出。回调里只拷贝数据、不重入引擎、不 panic。XTVERSION 如实回 `anyOne <版本>`；Kitty 图形协议在渲染器支持前关闭 |
| `io` | 单个 kqueue 事件循环线程，经守护进程 socket 读写全部 PTY 流；每会话每轮 ≤ 64KB；渲染唤醒只发给可见会话（前沿立即，之后每 4ms 至多一次，同步输出期间不发）；状态、标题、通知合并成会话摘要 ≤ 4Hz |
| `state` | 运行在独立的 `state` 线程，独占 SQLite 连接：工作区与会话注册表、状态机（§5）、启动规格（§4）、恢复与对账（§6）、子调用观察（§7）、转录读取、伙伴事件，并向 Swift 推送工作区快照。SQLite、libproc、转录与 git 都不能放在 `io` 线程；耗时的环境水合和 git 探测在短命后台线程执行，结果交回 `state` |
| `agents` | 每家 CLI 一张小表：可执行文件、参数拼装（`launch_args`）、恢复命令、转录定位与增量解析（事实见 §9） |
| `profile` | 启动预设的字段校验、参数分词、“将运行”预览、缺省预设回退与模型、档位建议，纯函数，不访问运行时 |
| `env` | 登录 shell 的环境水合，带缓存与超时（§4.3） |
| `store` | `rusqlite`，WAL，`foreign_keys=ON`（§6.3） |
| `observe` | 进程退出、进程树、打开的文件句柄（libproc）、系统指标 |
| `git` | 仓库归并与 `+/-` 统计，遵守 §8 的 git 纪律 |
| `ffi` | C ABI 导出（§2.3） |
| `diag` | 写入系统日志的诊断（§10） |

### 2.3 FFI 约定（只用 cbindgen 生成的 C ABI）

- **控制面**：参数与返回值用 `#[repr(C)]` 扁平结构，字符串一律 UTF-8 指针加长度。控制动作（新建、添加项目、恢复、改预设）一律是非阻塞的命令入队，结果经事件返回，主线程不等待。允许同步调用的只有纯计算和有界只读查询（预设校验与预览、启动建议、Option-as-Alt 判定等）。
- **事件**：Swift 注册回调函数指针，核心在后台线程调用。工作区快照是一块自包含的 `#[repr(C)]` 数据，Swift 在回调里一次性拷成值类型、当场结束借用再交给主线程；用户操作立即推送，后台变化合并到 ≤ 4Hz。
- **渲染**：`anyone_render_frame` 返回 `Unchanged | Drawn | Error`（§3.2）。
- **内存所有权**：`MTLBuffer` 归 Swift，Rust 不在调用之外保留任何指针；Rust 分配的对象必须提供配对的释放函数。C 头变化后 Swift 增量构建必须按新布局重编（`CAnyoneCore` 的 module map 不标 `[system]`）。

---

## 3. Swift 外壳与渲染

### 3.1 窗口与输入

- AppKit 为骨架（`NSSplitViewController`：侧栏 | 终端，加顶栏、底栏）；SwiftUI 只用于侧栏、顶栏、设置等不受帧率约束的视图。界面颜色取自语义色，支持深浅色。界面的具体布局、文案与交互以当前实现为准。
- `TerminalView`：`NSView` + `CAMetalLayer`，实现 `NSTextInputClient`；输入法预编辑画在光标处，候选窗跟随 `firstRect`。
- **切换输入**：工作区选中已挂接的会话时，主线程按快照里的核心 ID 同步换输入句柄，渲染队列单独按绑定代际提交首帧。旧按键释放和失焦、新端获焦与首键依次入队。组字期间不切换，未取得核心 ID 时显示正在连接，不补发按键。
- **目录与焦点**：⌘T、⌘N、⇧⌘N 沿用当前会话的启动目录。添加已有项目下的另一处目录时保留当前输入目标，在项目卡片单列新目录入口。没有选中会话时采用刚选的路径。⌥ 点项目加号可另选目录。
- **键盘**：`performKeyEquivalent` 先截取应用级快捷键，其余交给核心编码器。编码器每次先从终端同步当前模式（应用光标键、Kitty 键盘协议、modifyOtherKeys），再套用预设的 Option-as-Alt（默认开）。四家都会开启增强键盘，`Shift+Enter`、`⌥+Enter`、`Esc`、`Ctrl+C/O` 必须按当前模式编码；claude 与 codex 开了焦点上报（1004）。
- **输入反馈**：提交被拒时立即反馈；已经排队后才发生的编码错误和守护进程拒收，通过会话摘要的单次标记提示。只传状态，不记录或重发正文。
- **粘贴**：文本走引擎的粘贴编码（bracketed paste），拖入文件路径按 POSIX 转义。不安全的多行粘贴或 ESC 先提示行数与风险，默认取消。确认只对原绑定与原载荷有效。纯图片目前把 `⌘V` 转为 `Ctrl+V` 交 CLI 自行读取，Shell 的临时图片路径尚未接入。
- **鼠标与选区**：引擎**实际生效**的鼠标上报开着且没按 Shift 时上报给 TUI，否则走本地选区；每个按键从按下到松开归属不变。滚动：开着上报 → 滚轮事件；备用屏且开了 1007 → 方向键序列；否则滚回滚历史。复制用引擎 formatter 在后台导出选区，上限 32MiB。
- **查找**：`⌘F` 用引擎的 `search.h` 查当前屏及其回滚，不向 PTY 写入，分步执行并在步间释放终端锁。
- **测试实例**：显式设置 `ANYONE_HOME` 时为隔离实例，界面标明“测试实例”与 PID，偏好只存内存，不接系统通知、不读写系统文件面板的上次目录。

### 3.2 渲染管线

- **按需驱动**：只有可见的终端渲染，只在核心发出脏信号或光标翻转时唤醒 `CADisplayLink`，静止 0 FPS。
- **三缓冲**：3 块 `.shared` 的 `MTLBuffer` 轮换，信号量与 GPU 完成回调同步。
- **每一帧**：核心在网格与合成状态都没变时立即返回 `Unchanged`；否则短暂持锁，把 CPU 侧稠密格子缓存（每格 16 字节，按脏行增量更新）整份拷进缓冲。字形槽位由核心按（字形簇、粗斜体、宽度）分配并全运行时共享，首次出现的字形放进缺失列表；Swift 用 CoreText 光栅化后补进一张 RGBA8 图集（满了先重置、再翻倍到 8192²）。两次实例化绘制完成整帧：背景与选区，字形、光标与装饰线。稳定状态下每帧不分配内存。
- **字体**：默认 SF Mono，中文回退 PingFang SC，宽字符占两格；字体在进程内按名字只解析一次，缺字回退查询按簇缓存并串行执行（并发首查会让 fontd 的 XPC 卡死）。只有 VS16 或 Emoji_Presentation 的簇按彩色 emoji，其余回退时跳过彩色字体。全局字号 9–32 磅，默认 14。
- **方框与块字符**（U+2500–U+259F、Powerline U+E0B0–E0B3）按像素程序化绘制，保证 TUI 边框无缝。
- **选区**只换底色、保留原前景色（对比度不足时改用默认前景色）。
- **主题**：核心按当前主题设置默认前景、背景、光标、选区色与 16 色调色板，新会话与存活会话都生效；CLI 自己指定的真彩色与 OSC 覆盖仍然有效。
- **着色器**由 `swift build` 预编译成 `default.metallib` 随资源打包（需要 Xcode 27+ 的 Metal 工具链）。
- **离屏出图**：`--render-fixture`（终端内容）与 `--snapshot-ui`（整窗界面）走同一条渲染管线输出 PNG，供看图验收；回放会话丢弃引擎应答。

### 3.3 系统集成

- **应用更新**：仅分发版在日常工作区启动 Sparkle，默认关闭定期检查，禁止自动下载安装，安装走正常退出路径，不停守护进程、不关会话。见[发布说明](releasing.md)。
- **通知**：后台会话进入“等你处理”或从“运行中”变“就绪”时发 `UNUserNotificationCenter` 通知，只带工具名与状态，不带提问、标题或正文。是否通知、内容、是否防休眠全部由核心判断，Swift 只投递；只有作为 `.app` 运行时才访问通知中心。
- **防休眠**：有会话运行时持有 `IOPMAssertion`（`PreventUserIdleSystemSleep`）并 `beginActivity`，全部空闲立即释放。

---

## 4. 会话模型与启动

### 4.1 项目与会话

- **项目**按 `git rev-parse --git-common-dir` 归并，同一仓库的 linked worktree 归到一个项目，非 Git 目录也可作为项目。改动摘要和清单按最近查看的启动目录确定工作树，未选过时才以项目根为准。换目录时清退原范围的缓存和等待者，保留同仓冷却。核心核实公共目录、顶层路径、该工作树的分支与 HEAD，向界面返回实际工作树根和清单版本。外开前按版本和原始相对路径复核文件身份，拒绝软链和特殊文件。
- **改动**以本轮 HEAD 和工作树最终状态为准，尚无提交时与空树比较。冲突和未跟踪项单列，二进制、冲突和未跟踪项不计增删行。先计算全部文件和行数，再保留前 500 项。路径按原始字节匹配，显示文本不作文件身份。
- **会话**属于某个项目的某个启动目录（记录原路径，不追踪之后的 `cd`）。类型：`claude`、`codex`、`agy`、`pi`、`shell`（`$SHELL -l`，也是未适配 CLI 的兜底）。
- Agent 在命令行里发起的一次性调用（`codex exec`、`agy -p` 等）**不会**成为会话行（§7）。

### 4.2 启动预设

预设记录 Agent 类型、模型、思考档位、额外参数、额外环境变量与 Option 键，存在 anyOne 自己的库里，**不改 CLI 配置**。首次运行预置一次默认值（claude 无参数；codex `-m gpt-6.2-sol -c model_reasoning_effort="high" --no-daemon`；agy `--model gemini-4-neon-high`；pi `--model openai-codex/gpt-6.2-sol --thinking high`），用户删改后不再灌入。

- 解析、校验、规范化与“将运行”预览都在核心 `profile`；预览与真实拉起共用 `agents::launch_args`。额外参数按 POSIX 引号规则分词（不做变量展开）。
- **拒绝**：破坏会话身份的参数（恢复、续接、分叉、会话 ID、codex 子命令）；把会话或转录放到核心找不到的位置的（远程会话、pi 的 `--agent-dir`/`--session-dir`）；直接传密钥的（pi 的 `--api-key`）。环境变量拒绝 `ANYONE_*`、`TERM`、`COLORTERM`、`TERM_PROGRAM`、`PI_CODING_AGENT_SESSION_DIR`；数据目录覆盖（`CLAUDE_CONFIG_DIR`、`CODEX_HOME`、`PI_CODING_AGENT_DIR`）保留，核心按子进程实际环境解析数据目录。**CLI 升级后随 §9 一起复核这些清单。**
- 每个类型有预设时恰好一个默认。新建会话时把模型、档位与参数快照写进会话，改删预设不影响已有会话的显示和恢复。
- 选择器通过只读请求核对目录，核心返回工作树、分支和一次有效的请求号。Git 项目从工作树的 `.git` 追到管理目录和公共目录，普通目录须在已登记的规范根内且不能跨入独立仓库。核心保留所选原路径，复核目录身份和 Git 指向，发现超时、删除或替换时终止启动。重建终端预设和启动权限都绑定原请求及发起时的选择，换会话后旧确认失效。首次从预设或终端入口选择目录时，项目在核对与权限确认通过后才落库。
- 初装 agy 保留 CLI 原有确认。旧预设和会话不回写。快速新建、临时预设和冷恢复都由核心核对本次参数中的跳过确认、沙箱、自动审批、编辑及工具授权、钩子或本地文件信任选项。确认事件只给出工具、影响标记及恢复目标，不转发参数或环境正文。用户可取消，确认只对该次请求生效，派发前再核对预设版本或原会话身份。接回已运行进程不重问。这一步只决定是否按给定参数启动，CLI 内的审批仍由用户处理。不能据此推断外部配置文件、远端策略或实际登录身份。

### 4.3 拉起进程

- **直接 exec 可执行文件的绝对路径**，不先起交互式 shell 再敲命令（绕开用户 shell 的 alias 与函数）。argv = 预设参数 + 会话身份参数（§6.1）。
- **env**：以水合后的环境为基础，剥掉别家终端和外层 Agent 的标记（`OTTY_*`、`WEZTERM_*`、`KITTY_*`、`GHOSTTY_*`、`ITERM_*`、`WARP_*`、`ALACRITTY_*`、`VSCODE_*`、`TERM_PROGRAM*`、`TERM_SESSION_ID`、`LC_TERMINAL*`、`CLAUDECODE`、`CLAUDE_CODE_*`、`PWD`、`OLDPWD`、`SHLVL`、`_`）；设 `TERM=xterm-256color`、`COLORTERM=truecolor`、`TERM_PROGRAM=anyOne`、`ANYONE_SESSION_ID=<id>`；没有任何语言变量时补 `LANG=en_US.UTF-8`。
- **环境水合**：launchd 只给最小环境。启动先读缓存 `env-cache.json`（0600，日志只记变量名），后台用 `$SHELL -lc` 刷新（输出标记后再 `env -0`）；预设用到的 CLI 或 codex 需要的 `node` 找不到时，再用 `$SHELL -ilc` 补一次（8 秒超时）。
- **拉起方式**：守护进程 fork 后在子进程里 `setsid` → 打开 slave → `TIOCSCTTY` → 接到 fd 0/1/2 → `chdir` → 复位信号 → 只关闭实际打开的大于 2 的 fd → `execve`，失败经 CLOEXEC 管道回报 errno。**不能用 `posix_spawn`**：子进程拿不到控制终端，缩放、重绘和 Ctrl+C 都会失效（macOS 的 `/bin/sh` 会自己去拿控制终端，相关测试必须用非 sh 程序）。
- **执行确认**：管道由守护进程的 kqueue 监听，等待上限 2 秒。确认前保留 UUID 与 slave 种子 fd，其他 PTY 继续读写。协议 v1 没有未决行，这段时间 List、ReserveExited 与 Shutdown 返回 Busy，不能把未决会话当作缺失或已退出。断连不撤销已提交的启动，确认成功后可按 UUID 接回。确认失败、取消和停服时回收尚未登记的子进程。
- **关闭**：每个会话自成会话与进程组。依次发 SIGHUP、SIGTERM、SIGKILL，宽限各 2 秒，以整个进程组清空为准。发第一个信号前记下根进程的全部后代（pid、启动时间、进程组），之后每步同时发给由后代领头的其他进程组（codex 的工具进程自成进程组）；发信号前用启动时间核对，不对已被复用的 pid 发信号；被调试器附加的子树不收。Agent 自己正常退出留下的后台进程不管。
- **退出判定**：收到 `NOTE_EXIT` 后把 master 已有输出读到 EAGAIN 即报告退出，之后继续读到 EOF；不能等 EOF（`nohup` 的后台进程可能一直持有 slave）。

---

## 5. 状态感知

### 5.1 状态机

```text
Starting → Running ⇄ WaitingInput(permission | question | auth) ⇄ Ready → Exited(code) | Error(reason)
```

- **未读**：会话不在焦点时进入 `Ready` 或 `WaitingInput`。
- **`Dormant`（休眠）**：守护进程里已没有该会话，等用户聚焦时按需恢复（§6.2），不产生通知。
- **退出**：退出码 0 → `Exited`；非 0 或被信号结束（用户关闭除外）→ `Error`。
- **一轮结束**：`Running` → `Ready`，不论报的是 `done` 还是 `idle`。`clear` 不改状态。
- **启动噪声**：用户第一次输入前的状态变化只更新状态，不产生未读和通知；挂接已有会话以回放结束时的状态为起点。
- **通知条件**：不在历史回放中、会话在后台，且发生 `Running → Ready` 或进入 `WaitingInput`；同一次跳变只通知一次。
- **终端里运行的 Agent**：shell 启动即 `Ready`。只有新的 OSC 7501 报告与唯一的前台交互 Agent 相符（核对同用户、同控制终端、前台进程组、祖先链与进程映像）时，才临时显示它的图标与状态；挂起、换组或退出即撤销。临时身份只用于展示与子调用观察，不改变未读、通知、防休眠、预设或恢复身份。

### 5.2 信号来源（按优先级）

| 层 | 来源 | 内容 |
| :-- | :-- | :-- |
| L1 | **OSC 7501**（四家内置，§9） | 引擎按相同终止符应答探测；claude、agy、pi 收不到应答就不上报，codex 不探测直接上报。帧是冒号分隔的 `key=value`，不能依赖字段顺序。`working` → Running，`blocked`+kind → WaitingInput，`done`/`idle` → Ready，`error` → Error。agy 启动时约 0.3 秒的 `blocked:auth` 不算等待 |
| L2 | 进程 | 守护进程上报的退出码 |
| L3 | 转录文件（只读） | 标题（第一条真实用户消息）、模型、token |
| L4 | 单会话注入 | claude 与 agy 启动时加 `--settings` 挂一个指向 `anyone tap` 的 statusLine，取配额、费用与上下文。注入会整体替换用户原有的 statusLine，所以 **tap 必须串联运行用户自己的 statusLine 命令并原样输出**，只带用户配置里合法的展示字段；预设已有 `--settings` 或 `--setting-sources` 时不注入。tap 把白名单字段（不含邮箱、账号、路径与正文）原子写到 `<ANYONE_HOME>/run/tap/<会话>.json`（0600），自身失败只跳过写文件；`ANYONE_TAP_ACTIVE` 防止嵌套。codex 的配额从 rollout 读（只取默认池） |

- **禁止**：屏幕正则识别；写配置；为应答 Agent 的提示而合成按键。
- **防串台**：状态只认会话自己 PTY 上的 OSC 7501（四家的 `-p`/`exec` 都不写 7501）；L4 数据要核对 `ANYONE_SESSION_ID` 与会话根进程。
- **订阅额度**：只用上述本地来源，按服务商、账号与额度池区分；不读登录凭据、不额外启动 CLI、不轮询账号。没有重置时间时不推算，窗口过期即不显示。

---

## 6. 会话身份、持久化与恢复

### 6.1 身份

- **主键**：`session_id`（UUID）。
- **厂商会话 ID**：claude、pi 启动时传 `--session-id <session_id>`。codex、agy 用 `proc_pidinfo` 反查根进程打开的文件，前后核对进程指纹。拉起、进入 `Running`、挂接后各按 200ms/500ms/1.5s/4s 退避探测，拿到即落库。codex 的 rollout 在第一轮才创建，核对文件名、首行 ID 并排除 `source=exec`。即便只发现一份同目录的新转录，未观察到归属就不绑定，不用它取标题、用量或续接。agy 持有 `conversations/<id>.db`，退出时仍可用本次派发后创建、cwd 相同且无竞争的唯一数据库兜底。
- **进程指纹**：记下 pid 与进程启动时间，恢复前用它确认旧进程已退出。

### 6.2 恢复

- **App 重启、守护进程还在**：热重连（§1），Agent 不受影响。回放到达挂接边界后，按本次核心 ID 提示“已接回原进程”，只有守护进程的 `truncated` 为真才提示仅保留最近输出。提示可收起，随挂接失效，不写库。
- **守护进程不在了**：会话转为休眠，**只按需恢复**——选中休眠会话或明确请求接续时才拉起，绝不一次拉起全部。恢复命令：claude `--resume <id>`、codex `resume <id> <预设参数>`、agy `--conversation <id>`、pi `--session-id <id>`（要求 cwd 相同）。
- **原对话核对**：Shell 在原目录打开新终端。Agent 仅对没有厂商绑定、派发数据目录或已有对话证据的空记录按原预设新建。已有绑定时核对数据目录、转录文件名、首行身份与可用的 cwd，排除 Codex exec，agy 另核对对应会话库。转录缺失、为空、已压缩、无权限或与已保存的设备号、inode、读取位置冲突时保留原绑定，停止恢复。冷启动检查不能用替换文件覆盖原用量。
- **恢复步骤**：先核对根进程指纹。根已退出时，按原终端会话和精确的 `ANYONE_SESSION_ID` 检查残留任务。PID 已复用时只查会话标记。原进程或任务还在就等最多 3 秒，检查失败时提示重试，全程不发信号。确认原 cwd 仍在后，用**原来的会话 UUID** 经守护进程拉起，更新指纹。
- **启动对账**（守护进程 `list` × 库）：两边都有且进程在 → 后台逐个挂接（不可见、不建帧，一次一个），状态、通知、防休眠因此正确；根已退出 → 保留末屏与退出码；库里活着而守护进程没有 → 转 `Dormant`，不拉起；守护进程有而库里没有 → 按 cwd 与可执行文件名收编，只接回进程。没有可信的原始启动快照时，不复制当前默认预设。原进程结束后，用户须重选预设，在该目录另开会话。
- **写入顺序**：先写会话记录（`Starting`，UUID 已定）再发 `spawn`；每次派发前记下派发时间与实际数据目录；关闭先写“正在关闭”再发 `close`。App 在任何一步崩溃，下次启动都能按 UUID 对上账。
- **启动应答**：工作区启动与按需恢复共享一个在途槽位。IO 将应答排在该 PTY 的首份摘要之前投回 state。等待时仍处理其他终端的输入、状态、焦点与窗口命令。后续派发、同一 UUID 的关闭、守护进程更新与对账等应答后继续。连接就绪、请求入发送队列后 5 秒仍无答复，IO 撤销未发帧，半帧则断开重连，迟到回包不再注册终端。超时或回包丢失都按 UUID 重新对账，不盲目重发。
- **关闭与历史**：关闭是归档。只有守护进程已确认释放该 UUID **且** 转录收尾已落库，才进入历史，避免立即重开时撞上未退场的旧会话。重新打开 = 取消归档并转为休眠，再走按需恢复。后台任务还在时不允许接续或归档；主动结束任务必须单独确认。
- **打开前检查**：历史列出原启动目录。打开历史或查看结束页时，state 读取保存的记录与主转录游标，将文件核对交给同一条按需启动的 utility 线程。只读列表和结束页各只保留最近一条待查请求，用户的重开命令保序。结果按查询序号和结束运行身份接收，界面区分继续原对话、按原预设新建、打开新终端、重选预设和暂时无法核实。指定历史和最近一条使用同一重开校验，核实前保持归档。守护进程保留末屏后、提交释放前再查一次，核对失败就取消释放。真正派发时仍要复核。无法核实时允许重新检查或选预设另开新 UUID，取消保留原记录。
- **单实例**：同一个 `ANYONE_HOME` 只允许一个 App，启动时对 `run/app.lock` 非阻塞 `flock`（任何路径都不删）。收到不是自己发起的 `detached` 时只提示“已在别处打开”，不自动重新挂接。

### 6.3 存储

- `~/.anyone/anyone.db`（测试用 `ANYONE_HOME` 指向临时目录，socket 路径 ≤ 104 字节）；运行态在 `run/`。主要表：`projects`、`launch_profiles`、`sessions`、`transcript_cursors`、额度表与 `meta`。
- 只在 `state` 线程用一个连接：WAL、`synchronous=NORMAL`、`foreign_keys=ON`、`busy_timeout`，链接系统 SQLite。迁移按 `PRAGMA user_version` 逐版在事务里完成，库比 App 新时拒绝写入。结构性变化立即提交，状态变化合并提交，不为持续输出反复写盘。库损坏时改名保留原文件，重建后告知备份并按对账规则收编。收编来源与会话同事务写入 `meta` 的 `adopted.<uuid>`，随项目删除清理。归档、改删预设不改变来源，不需变更库版本。升级时一次性标记旧库中有进程指纹、缺派发记录和退出状态的会话。旧行原值保留，不将当时的默认参数用于显示或启动。旧版本不识别来源标记，回退版本无法提供同样的冷启保护。
- **转录读取**：游标按 `(dev, inode, offset)` 增量，与计数在同一事务提交，文件身份变化时清零重算；每文件每次 ≤ 512KB、每轮合计 ≤ 2MB。token 按“不含缓存的输入、缓存读、缓存写、输出、推理”五项分别累计，是会话所有转录之和。
- 对话正文以各家转录文件为准，anyOne 只存索引。

---

## 7. 跨 Agent 调用观察（只看不管）

- **识别**：在 `state` 线程扫描，不建常驻线程；只在有 Agent 会话运行中、等你处理或还有存活子调用时每秒一次，状态切换与挂接后补扫，全部空闲时 CPU 为 0。从指纹一致的会话根向下找严格后代，只对后代读 argv：跳过解释器后，`codex` 的首个位置参数是 `exec`/`e`，`claude`、`agy`、`pi` 带 `-p`/`--print`；只在进程 exec 之后识别。argv 被改写（pi 改 `process.title`）时改看 fd 1 是否终端。孤儿靠 pid + 启动时间或继承的 `ANYONE_SESSION_ID` 归属。深层调用逐级核实父链与进程版本，连到同一会话内最近的调用祖先。
- **展示**：在父会话下列出运行、结束与告警；日志页尾随 fd1/fd2 重定向到的普通文件或 codex `-o` 结果文件，按文件身份核对，被替换即停止尾随并写明原因。结束的调用最多保留 10 分钟，不入库。
- **告警**：疑似等 stdin（运行满 45 秒、fd0 是写端仍开着的管道、45 秒无输出增长且 CPU 增量 < 0.2 秒）；日志出现 `usage limit`、`not supported`、`unauthorized`、`not logged in`；以进程退出为完成依据，结束时结果文件不存在或为空提示“结束但没有最终输出”。后台告警通知默认关闭，不带正文、路径或标题。
- **转录正文**：展示前必须用进程指纹、打开的 fd 或可核实的厂商 ID 确认调用归属，核对文件身份并绑定本次唯一回合；目录、时间或日志里的 ID 都不能单独定案。证据不足、竞争或文件被替换时退回日志。**误绑一例即关闭对应路径。** 正文只在内存中按需读取。当前开放：Codex 本地 `exec` 的本轮时间线、agy 单次 JSON 调用核实后的本轮事件；pi 与 Claude 只显示进程和日志。
- **不做**：不为这类调用加会话行；不自动 kill；不改写命令；不建 worktree。argv 与 env 只在内存里解析所需字段，不记日志、不入库（`-p` 后面就是提示词正文）。

---

## 8. 性能纪律与预算

### 8.1 纪律（硬约束）

1. 主线程不做文件 I/O、git、SQLite，也不拉起进程；一次键盘编码 ≤ 100µs。
2. 不可见的会话只推进 VT，不构建渲染帧；静止 0 FPS。
3. 所有 PTY 流由单个 IO 线程负责；每会话每轮 ≤ 64KB；渲染唤醒前沿加 4ms 合并。
4. 推给侧栏和顶栏的摘要 ≤ 4Hz；只有系统指标变化时只更新指标视图，不重新布局顶栏。
5. 回滚上限：每会话 10,000 行与 10MB 先到先截。后台会话静止 2 秒后分步压缩回滚，变为可见或有新输出即停止。
6. 转录按 `(inode, offset)` 增量读取，跳过超长大字段。
7. git 一律 `--no-optional-locks`，设 `diff.autoRefreshIndex=false`、`GIT_NO_LAZY_FETCH=1`，清掉 `GIT_TRACE*`。探测进程禁用远程协议、文件系统监视器、外部 Diff、文本转换和已配置的 clean、process 过滤器。摘要按仓库冷却 3 秒，优先显式清单和当前工作树。目录探测和采集共用 2 个并发名额，单轮 2 秒超时。不用 FSEvents，仅在工作树切换、一轮结束或退出、App 变为活跃、展开项目或打开改动列表时刷新，有运行中会话的项目每 30 秒采集。
8. 后台线程用 utility QoS；整个 App 不用 WebView。
9. 系统指标只在开启且主窗口可见时每 2 秒采样。

### 8.2 预算

只算 App 与守护进程自身，不含 CLI 进程；Apple Silicon。

| 场景 | 预算 |
| :-- | :-- |
| 15 个会话全部空闲，窗口静置 | CPU < 0.3%，GPU 0，磁盘 0 |
| 6 个会话流式输出 + 1 个会话 20MB/s 刷日志 | CPU < 40%（单核，App + 守护进程） |
| 15 个会话回滚写满的内存（`phys_footprint` 合计） | 稳态（1 个可见、其余静止压缩）< 160MB；全部同时活跃的峰值 < 200MB |
| 启动首帧（经 LaunchServices） | 比同机最小 AppKit 空窗口多出 ≤ 30ms |
| 切换到已驻留会话的首帧 | P95 < 4ms |
| 按键到回显上屏 | P95 < 8.3ms |
| VT 解析吞吐（单会话真实流） | ≥ 150 MB/s |
| 4 小时浸泡（`scripts/soak.sh`） | 第 10 到 240 分钟内存增长 < 5% |

---

## 9. 各 CLI 接入事实（CLI 升级后先复核本节与 §4.2 的参数清单）

最近一次整体复核：claude 2.1.346、codex 0.177.4、agy 1.5.31、pi 1.10.0（2026-12-15）。复核时用隔离 HOME，前后比对 CLI 配置哈希。2026-12-26 用相同隔离方式核对 claude 2.1.358、codex 0.180.0、agy 1.6.4、pi 1.11.0 的 `--version` 和 `--help`，确认权限选项、默认参数和恢复入口。下表的运行期协议与转录仍以整体复核为准。

| 项 | claude | codex | agy | pi |
| :-- | :-- | :-- | :-- | :-- |
| 启动时指定 ID | `--session-id <uuid>` | 无（反查 rollout） | 无（反查 `conversations/<id>.db`） | `--session-id <id>`（不存在就新建） |
| 恢复 | `--resume <id>` | `codex resume <id> <预设参数>`（ID 放前面，避免被提示词吞掉） | `--conversation <id>`（Go 风格，`-r` 等写法等价） | `--session-id <id>`，cwd 必须相同 |
| 转录 | `~/.claude/projects/<cwd-slug>/<id>.jsonl`；子代理在 `<id>/subagents/` | `~/.codex/sessions/YYYY/MM/DD/rollout-<ts>-<id>.jsonl`，首行 `session_meta` 含 id 与 cwd；旧文件会被压成 `.jsonl.zst` | `~/.gemini/antigravity-cli/brain/<id>/.system_generated/logs/transcript.jsonl` | `~/.pi/agent/sessions/--<cwd-slug>--/<时间>_<id>.jsonl` |
| OSC 7501 | 先探测（BEL），退出发 `clear` | 不探测，直接上报（ST） | 先探测（BEL），可用 `AGY_CLI_OSC7501=on` 跳过探测 | 先探测（ST） |
| 用量 | assistant 行的 `message.usage` 按 `message.id` 只计一次（多内容块会重复写）；排除 `<synthetic>` | `token_count` 是累计值（输入含缓存、输出含推理）；模型取 `turn_context` | 只有 `PLANNER_RESPONSE` 步带 token 与模型；排除 `ERROR` 步 | `message.usage` 每次响应一行，`output` 含推理 |
| 配额 | statusLine 的 `rate_limits`（仅订阅登录，首个回复后出现） | rollout 的 `rate_limits`，按 `window_minutes` 归到 5h 或 7d | statusLine 的 `quota.*` `remaining_fraction`，Gemini 与第三方分池 | — |
| 一次性调用 | `-p`；关闭持久化 `--no-session-persistence` | `exec`/`e`；stderr 头有会话 ID；`--ephemeral` 无转录 | `-p`（下一个参数即提示词，`--model` 要写在前面） | `-p`；会改写进程标题 |
| 其他 | 首次进入新目录有信任弹窗，接受会写 `~/.claude.json` | Node 包装会 `execve` 成原生二进制，PATH 需要 `node`；预设加 `--no-daemon` 让会话不共用后台服务；工具进程自成进程组 | 信任弹窗按精确路径匹配；stdout/stderr 指向内部日志 | 启动会跑 npm 检查；`--no-extensions` 关闭全局扩展 |

- 四家启动时会查询 XTVERSION、DA1、kitty（`CSI ? u`）、DECRQM、`CSI 16t`、DSR 与 OSC 10/11（pi 还查调色板），并使用 1049、2004、2026、1004、2031 和鼠标 1000/1002/1003/1006。不是每家都会按终端背景换色。
- 四家的 `-p`/`exec` 都不往控制终端写 7501。
- kimi 未接入（据第三方核查没有 OSC 7501），在此之前用 `shell` 会话兜底。

---

## 10. 安全与边界

- 不写 `~/.claude`、`~/.codex`、`~/.gemini`、`~/.pi` 和用户仓库。读取是允许的（例如为串联 statusLine 读用户设置）。
- 守护进程 socket 0600（`run/` 目录 0700，不靠改 `umask`），用 `getpeereid` 校验同一 uid；日志与错误信息不出现环境变量的值和输入内容。
- 任何令牌和密钥都不放进子进程的 argv。
- **诊断日志**：核心不写 stderr，在信息首次丢失处经 `diag` 记一行：阶段、错误类别（固定标签、`io::ErrorKind`、协议错误码或 `state::Error` 的 Display）和可选的 errno。**不记录**路径、输入、会话 ID、环境变量值、SQLite 原始信息和其他程序的输出。失败记 error，预期的跳过记 notice。App 启动时经 `anyone_set_diagnostic_handler` 注册进程内常驻的函数，写入 `Log.core`。
- 不为应答 Agent 的提示而合成按键。以后做“空闲时排队消息”时，只在 OSC 7501 报告 Ready 时用 bracketed paste 投递。
- OSC 52：拒绝读。引擎接受的标准文本写请求可进入 IO 摘要，当前 Swift 不把它写到系统剪贴板。用户主动复制选区走独立路径。
- 不复制 GPL、AGPL 或闭源代码（cmux、Zed 的 terminal、Alacritty 主程序、Otty），只学习思路。
