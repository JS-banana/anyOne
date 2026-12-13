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
- **`anyoned` 只做这些**：按 §4.3 拉起 PTY 子进程（并取得控制终端）；持有 master fd 和子进程；为每个会话维护原始输出字节环（上限 4MB，按需增长，空闲会话不预先占满）；转发输入、窗口尺寸；按 §4.3 关闭会话；用 kqueue `NOTE_EXIT` 上报退出码；列出会话。
- **`anyoned` 不做这些**：VT 解析、状态判断、SQLite、git、遥测。这样它的协议很少需要改，App 可以随意重启。
- **守护进程协议 v1**（2026-12-01 经实现前设计评审定稿，见[评审记录](research/consults/2026-12-01-anyoned-design-review.md)）：
  - **帧**：Unix socket 上的 u32 小端长度 + u8 类型 + 载荷；字符串和字节串是 u32 长度加内容，`uuid` 是定长 36 字节。单帧上限 1MiB，`output` 和 `input` 的数据每帧不超过 64KiB。帧不合法时只断开这个客户端。每个请求带 `request_id`，回复原样带回。
  - **握手**：`hello{protocol, client_version}` → `hello{protocol, daemon_version, pid, alive_sessions}`。只按协议号判断兼容；协议号不一致时照常回 `hello`，这条连接之后只接受 `shutdown`。`hello` 与 `shutdown` 的帧布局永久冻结。`daemon_version` 带上守护进程可执行文件的身份（`<版本>+exe.<dev>.<ino>.<size>.<mtime_ns>`，启动时读一次）；App 用它要拉起的那个文件算出期望值，不一致就说明守护进程是旧的：没有存活会话时自动 `shutdown` 并换成新的；有存活会话时照常使用，并在左栏提示（首次有效 `list` 之前按钮不可点）。用户确认时提交所见的连接代号与会话数，核心再 `list` 一次核对：连接换了或会话变多就要求重新确认，还有会话在接管中就不停服，目标文件身份已与运行中的一致就只清除提示。核对通过后先断开连接，再用握手时从同一连接取得的审计令牌（`LOCAL_PEERTOKEN`）以 `proc_signal_with_audittoken` 发 SIGTERM（内核按 pid 版本号确认是同一进程实例，pid 被复用时返回 `ESRCH`），等旧守护进程退出（最多 15 秒，不升级为 SIGKILL）再拉起新版并对账，原来的会话按 §6.2 转为休眠；断开前对还没绑定厂商 ID 的存活会话补查一次，保证点开时接回原对话。超时、拉起失败都保留入口，重试时从中断处继续。IO 重连使用打开工作区时核实过的 home 路径（M3-u，05 D-21）。
  - **请求**：`spawn{uuid, argv, cwd, env, size}`（自动以独占方式挂接发起方，回 `spawned{uuid, pid}`）、`attach{uuid, from}`、`detach`、`input{uuid, bytes}`、`resize`、`restore{uuid, at, bytes}`（≤ 32KiB，只保存不解析）、`close`、`list`、`shutdown`（只在没有存活会话时执行）。成功统一回 `ok`（另有专门回复的除外；`input` 成功不回复），失败回 `error{code}`，`code` 是固定枚举。M2 不需要 `signal` 请求，以后有调用方再加。
  - **事件**：`attached{pid, size, start, end, truncated, restore, exit}`、`output{uuid, offset, bytes}`、`input_flushed{uuid, bytes}`（写进 PTY 后按轮合并，供核心维持 8MiB 输入背压）、`lagged{uuid, at}`、`detached{uuid}`、`exit{uuid, Code|Signal|Unknown}`、`sessions{…}`（包括根进程已退出、但还没被 `close` 的会话）。
  - **回放**：环里的位置用会话内单调递增的 u64 偏移表示（`head` 是最早仍在环里的字节，`tail` 是下一个写入位置）。`attach{from}`：`from` 仍在环里时从 `from` 原样回放，不发恢复字节；`from < head`（已被覆盖）时先给出恢复字节，再从 `head` 回放，并标记 `truncated`，客户端要用新的 VT 来接。`attached.end` 是挂接时的 `tail`，客户端到达它之前都处于"历史回放"状态。
  - **发送**：不为每个客户端复制输出。每个已挂接会话只有一个读游标，socket 可写时直接从环里切片发送，回放和实时输出共用这个游标，天然连续；慢客户端的游标被环覆盖时发 `lagged{at}` 并解除挂接，由它从 `at` 重新挂接。`exit` 在这个客户端收完末尾输出之后才发。
  - **背压**（M2-a2 验收时定，2026-12-02）：**有挂接方时，按挂接方的消费速度读 PTY**：挂接方落后（`tail` 减去它的游标）达到 `min(512KiB, 环容量 / 2)` 时暂停读这个会话的 PTY（`EV_DISABLE`），子进程写满内核缓冲后自然阻塞，与普通终端一致；落后降到一半以下时恢复并立即读一次。**没有挂接方时照常读空**，App 不在时子进程永远不会被阻塞。根进程退出后读到 EAGAIN 的排尾、以及关闭中的会话不受限。原因：否则 App 解析稍慢（一条 `cat 大文件` 就够），游标就会被环覆盖，画面要重建、中间的历史丢失。实测原速回放 100MB：没有背压时收到 `lagged`；有背压后经守护进程 109MB/s（M1 进程内 70~91MB/s），正常挂接下不再出现 `lagged`。会话首进程有了控制终端以后（§4.3），Darwin 在它退出时会先等终端里剩余的输出被读走，才发 `NOTE_EXIT`；所以挂接方落后、守护进程暂停读 PTY 时，退出会被推迟到挂接方继续读或断开为止（M2-fix1 审查时确认，接受这个推迟，不另加探测）。
  - **独占挂接**：同一会话同时只能有一个客户端挂接；新的挂接会解除旧的，并向旧客户端发 `detached`。否则每个客户端的 VT 都会应答终端查询，重复的应答会变成乱码打进 Agent 的输入框。
  - **存活**：根进程未回收，或者它的进程组还没清空。`close` 对根进程已退出、但进程组里还有 `nohup` 子进程的会话照样按 §4.3 升级，直到进程组清空。
  - **关闭**：`close` 之后，进程组清空时，如果挂接方没有落后，先把剩余输出和 `exit` 发给它，再发 `detached` 并删除会话；为此最多保留 1 秒，超时或挂接方落后就直接删除。关闭中的会话拒绝新的挂接（`NotRunning`），但 `list` 仍列出它。
- **守护进程的生命周期与安全**：
  - **停服原则**：守护进程是所有 Agent 的宿主，它退出或 panic 就等于所有会话中断。只有显式 `shutdown`、SIGTERM、空闲超时可以停服；端点故障（`accept` 出错、socket 自愈失败、日志写失败、kqueue 报错）只记日志、退避重试，不能停服或关闭会话；生产代码不对运行时状态做 `unwrap`（M2-a1 审计）。
  - App 连不上时，以脱离会话的方式拉起 `anyoned`。打包后的守护进程是后台辅助 App `Contents/Helpers/anyoned.app`（`LSBackgroundOnly`），核心用 `/usr/bin/open -g -j -n --env ANYONE_HOME=… --stdout/--stderr <run/anyoned.start.log>` 交给 LaunchServices 启动，不作为 App 的子进程（M3-v，05 D-26）。原因（2026-12-06 主控实测）：App 拉起的子进程（`POSIX_SPAWN_SETSID`、二次 fork、`launchctl submit`、放弃“负责进程”都一样）存活时，LaunchServices 在 App 退出后仍把 App 登记为运行中，Dock 指示灯不灭；用户对它“强制退出”会连带结束守护进程（收到 SIGTERM）和全部 Agent。经 `open` 启动的辅助 App 有自己的登记，App 退出即注销。开发与测试时不在 `.app` 内、或不是所在包 `CFBundleExecutable` 的 `anyoned` 仍直接 `posix_spawn`（判定在握手之前，避免为错误的目标停掉空闲的旧进程）。经 `open` 启动时，`open`、socket、握手哪一步超时都写进 `run/anyoned.start.log`，原因与日志路径显示在新建会话或更新重试的提示里。没有存活会话、也没有客户端满 10 分钟后，它自行退出。协议号不一致时：没有存活会话就 `shutdown` 后换新版本；有就报告不兼容，继续使用旧版本，直到会话结束。
  - `run/anyoned.lock` 全程用 `flock` 持有，任何退出路径都不删除它（删了会让新实例在新 inode 上拿到锁，出现两个守护进程）；运行中 socket 文件被删时，用 kqueue 监视 `run/` 目录发现后重新 bind。
  - **不修改 `umask`**：它会被拉起的子进程继承，让用户 Agent 新建的文件都变成 0600。权限靠 0700 的 `run/` 目录加上 bind 后把 socket 改成 0600 来保证。
  - 服务循环是 lib 里的普通函数，不碰 stdio、信号掩码，也不调用 `exit`；这些只在 bin 的 `main` 里做（SIGTERM 经 kqueue `EVFILT_SIGNAL` 接收）。停止时所有会话并发升级关闭，最坏约 4 秒。
- **App 重连**：列出会话，对每个要显示的会话 `attach`，把回放的字节喂给 VT；到达 `attached.end` 之前，引擎经 `WRITE_PTY` 产生的应答，以及通知、BEL、OSC 52 等副作用一律丢弃（那些当初已经处理过）。然后让 TUI 整屏重绘。
  - **挂接的细节**（2026-12-02，M2-a3 派活前经 Carbon 预审，见[评审记录](research/consults/2026-12-02-m2a3-order-review.md)）：
    - 列出和挂接**不拉起**守护进程，只有新建会话才拉起；守护进程不存在时列出为空、挂接报"会话不存在"。
    - 本地 VT 先按 `attached.size` 建立来接回放。一个 `output` 帧可能横跨 `attached.end`，要按字节偏移切开：前半段按回放处理，后半段按实时处理。零字节回放（`start == end`）在收到 `attached` 时当场结束。
    - 回放期间标题、OSC 7501 状态、模式照常更新，但不对外发渲染唤醒和摘要；到达 `attached.end` 时发一次最新的摘要。会话已退出时，退出事件等守护进程随后的 `exit` 再报，不在 `attached` 时报。
    - 到达 `attached.end` 之前的输入（按键、焦点、粘贴）先暂存，到达后按恢复出来的真实模式编码，否则 `Shift+Enter` 会按初始模式编错。
    - 被另一个客户端顶掉（`detached`）时只提示"已在别处打开"、停止写入、保留画面，不当作退出，也不能顺手关闭会话（守护进程的 `close` 不检查挂接方）。
  - **整屏重绘（S5 实测，2026-12-01）**：先把列数减 1，再恢复原值，四家 CLI 都会整屏重绘。只用重绘之后的字节，就能还原 100% 的可见行（claude 2.1.330 在铺满一屏对话后也一样；codex 0.172.0、agy 1.5.20、pi 1.7.0 测的是启动界面）。尺寸不变时，`TIOCSWINSZ` 不会让内核发 SIGWINCH，所以必须真的改一次尺寸。**两次改尺寸之间要有间隔**：固定等 25ms 再恢复原值（不用"首块输出"提前触发：缓冲里本来就有改尺寸之前的输出，会退化成背靠背改尺寸）。SIGWINCH 不排队，Node 系的 CLI 只在读到的尺寸与缓存不同时才重绘；两次背靠背改尺寸，CLI 读到的会是恢复后的原值，于是不重绘。
    - 只改 PTY 的尺寸，本地 VT 一直保持目标尺寸；这 25ms 里不发渲染唤醒。比较尺寸只看行列数（只改像素时 Node 系 CLI 不重绘）；行列数不同时，本地 VT 和 PTY 一起直接改到目标尺寸。
    - **只对回放结束时处于备用屏的会话做**：主屏的回放已经还原了内容，临时缩一列反而会让 shell 按错误的列数折行，相对光标移动踩进上面的历史。
    - **只对可见的会话做**；后台会话挂接后，推迟到它第一次变为可见时再做，避免 App 启动时所有会话同时重绘（2026-12-02 评审）。
  - **模式恢复**：字节环会覆盖掉启动时的模式设置。S5 里 claude 运行在备用屏 1049，开着 kitty 键盘 flags=5、1004、鼠标 1000/1002/1003/1006、2004；这些被覆盖以后，回放出来的 VT 会缺模式，按键会被编错。做法如下：
    - App 核心在模式变化时（≤ 4Hz）根据引擎的当前状态，生成一段"模式恢复字节"，其中也带上当前的 OSC 7501 状态（各家只在状态变化时上报一次，被覆盖后状态灯会丢）；
    - 用 `restore{uuid, at, bytes}` 交给 `anyoned` 保存，它只保存、不解析；
    - 只有环被覆盖（`truncated`）时才用到它：先喂恢复字节，再从环头回放。因为恢复字节每次模式变化都会重新生成，最新的那份代表当前模式，回放到最后模式就是正确的。
    - **生成方式**（2026-12-02 主控实测 libghostty-vt 1.0.2）：用引擎的 formatter 输出 VT，extras 取 `MODES | KEYBOARD | KITTY_KEYBOARD | CHARSETS`（不要 `SCROLLING_REGION`：恢复字节喂在环头之前，主屏程序最后设的局部滚动区会把前面的历史困在区域里），并把选区设为只含活动区 `(0, 0)` 一个单元格（选区引用不跟踪终端变化，每次生成前重设），这样输出几乎不含屏幕内容（实测 85 字节；先 `?1049h` 切屏再设 kitty flags，modifyOtherKeys 也在，这是逐项查询模式做不到的）。不开调色板、制表位和光标位置（全开约 5.7KB，大部分是调色板）。选中的单元格非空时会混进一个字符，后面追加 `SGR 0`、`CR`、`EL 2` 擦掉。formatter 不给的由核心追加：光标形状（DECSCUSR，按样式与闪烁一起选码。引擎只在 render state 上给光标形状：会话显示过就从它已有的 render state 读，不能另建，否则会消费掉终端的脏行，可见会话漏画；从没显示过的会话临时建一个，读完立即释放，它第一次渲染时本来就整屏重建。M2-a3b 实测：常驻的话 15 个后台会话多占 12MB；临时建一次 P50 12.6µs）、标题（OSC 2，去掉控制字符）、OSC 7501 状态（`msg` 要重新做 base64 编码，引擎回调里拿到的是解码后的明文；空字段不带）。只在 VT 处于 ground 状态、并且不在同步输出当中时生成；距上次检查不满 250ms 时挂尾沿定时器，否则突发输出后静默的会话会一直停在旧状态；主屏自己的 kitty flags 不恢复（formatter 只给当前屏的）；
    - **已知限制**：从环头回放可能切在转义序列中间，历史最顶上会出现一行乱码（只影响历史外观）；如果 App 不在的期间既有模式变化、又输出了超过 4MB，恢复字节已经过期，模式可能不对，这时以 TUI 下一次切换模式为准。
  - 重连后的屏幕与模式是否正确，作为 M2 验收项。

---

## 2. Rust 核心

### 2.1 仓库布局（M0 建立，`anyoned` 在 M2 才建）

```text
crates/
├── anyone-core/   # lib + staticlib，cbindgen 生成 C 头文件
├── anyoned/       # （M2）bin + lib（protocol 帧定义、pty、server 服务循环）。不依赖 anyone-core
└── anyone/        # （M3）命令行 `anyone`：先只有 `tap`（statusLine 串联）；只依赖 serde_json 与 libc
apps/macos/        # SwiftPM 包：Swift 外壳。由 scripts/ 先编译 Rust 静态库，再构建并打包成 anyOne.app
scripts/           # check.sh（全量格式、lint、构建、测试）、bundle-app.sh、libghostty-vt 获取脚本
```

外壳用 SwiftPM 加打包脚本，不用 Xcode 工程：工程清单全是文本，Agent 能直接改，diff 也看得懂，而且不需要 XcodeGen 之类的额外工具（D-15）。

`anyone-core` 依赖 `anyoned` 的 lib：正常构建只用 `protocol`（M1 期间进程内 PTY 也用它的 `pty`），测试里可以内嵌 `server`；依赖方向不能反过来。`anyone` 命令行工具（用于 statusLine 串联、hook 上报，以及以后的用户命令）在 M3 用到时再建。

### 2.2 核心模块（都在 `anyone-core` 里，按职责分模块，不预先拆 crate）

| 模块 | 职责 |
| :-- | :-- |
| `vt` | 唯一接触 VT 引擎的地方：`libghostty-vt` 1.0.2（S1 定案：解析、网格、渲染状态、键盘编码、粘贴编码；官方 xcframework 静态库，固定版本和 sha256；只手写用到的 C 声明）。引擎自己不建线程，同一个句柄不能并发访问，回调在调用方线程同步执行：每个会话的句柄放在一把锁里，`io` 线程每次持锁喂一块（≤ 64KB），渲染和键盘编码只短暂持锁。不 fork，不对外暴露引擎类型。**终端效果全部走引擎回调**（M1-a 前主控实测，见下），回调里只拷贝数据、不重入引擎、不能 panic：<br>• 终端查询（DA1、DSR、XTVERSION、`CSI ?u`、DECRQM、OSC 4/10/11、`CSI 14t/16t`）的应答经 `WRITE_PTY` 拷贝出来，由 `io` 写回 PTY。OSC 10/11 要先设置前景色和背景色才会应答；`CSI 14t/16t` 要注册 `SIZE` 回调；XTVERSION 默认回 `libghostty`，要改成如实的 `anyOne <版本>`；<br>• **OSC 7501 由引擎内置处理**（`PROGRAM_STATUS`）：探测按相同终止符（BEL 或 ST）自动应答，上报帧解析成 state、kind、app、id、已解码的 msg。用 S2 四家 20 段真实录制回放，解析出的上报条数和字段与录制时间线逐条一致；<br>• OSC 0/2 标题（`TITLE_CHANGED`；codex 用标题刷转圈动画，约 10Hz，随摘要节流）、OSC 9/777 通知（`DESKTOP_NOTIFICATION`）、BEL、OSC 52 写剪贴板（`CLIPBOARD_WRITE`；不注册读回调，即拒绝读）、同步输出开始与结束（`RENDER_HOLD`）；<br>• Kitty 图形协议在渲染器支持之前关闭（存储上限设 0）：引擎默认会对 claude 的 `APC G` 查询回 `OK`，而 M1 不画图片 |
| `pty` | M1 在 App 进程内持有 PTY：拉起子进程（§4.3）、调整窗口尺寸、按 §4.3 的顺序发信号关闭、回收退出码。M2 整体迁入 `anyoned` |
| `io` | 单个 kqueue 事件循环线程：读写全部 PTY 流（M1 是本地 fd，M2 是守护进程 socket）；每个会话每轮最多读 64KB；渲染唤醒只发给可见的会话：距上次实际唤醒已满 4ms（空闲之后的第一次输出，典型的就是按键回显）立即发，否则排到上次唤醒后 4ms，频率上限约 250Hz；同步输出期间不发、结束时立即发；状态、标题、通知等合并成会话摘要，≤ 4Hz。实测 macOS 27 的 kqueue 对 PTY master 的可读、`EV_EOF` 和 `NOTE_EXIT` 都可靠 |
| `session` | 会话注册表、状态机（§5.1）、启动规格拼装（§4）、恢复与对账（§6）。**运行在单独的 `state` 线程上**（M2-b，2026-12-02 评审）：独占 SQLite 连接，消费 `io` 送来的摘要和守护进程事件、Swift 送来的命令，驱动状态机，并向 Swift 推送工作区快照。SQLite、libproc、转录读取和 git 都不能放在 `io` 线程上，一次 WAL 落盘就会拖慢按键回显；耗时几秒的环境水合和 git 探测在短命的后台线程执行，结果再交回 `state` 线程 |
| `agents` | 每家 CLI 一张小表：可执行文件、参数拼装、恢复命令、转录定位与增量解析。事实见 §9 |
| `env` | 登录 shell 的环境水合，带缓存和超时（§4.3） |
| `store` | `rusqlite`：WAL 模式，`foreign_keys=ON`（§6.3） |
| `observe` | 进程退出、进程树、打开的文件句柄（libproc）（§6.1、§7） |
| `git` | 仓库归并与 `+/-` 统计（M3），遵守 §8 的 git 纪律 |
| `ffi` | C ABI 导出（§2.3） |

### 2.3 FFI 约定（只用 cbindgen 生成的 C ABI）

- **控制面**：创建、列出、关闭会话；切换焦点会话；输入（按键事件、文字、粘贴）；改变尺寸。参数和返回值用 `#[repr(C)]` 扁平结构，字符串一律是 UTF-8 的指针加长度。
- **事件**：Swift 注册一个回调函数指针和上下文。核心在后台线程调用这个回调，传入合并后的会话摘要快照（≤ 4Hz）；Swift 自己切回主线程。
  - **工作区快照**（M2-b）：项目、预设、会话列表等界面数据是一块自包含的 `#[repr(C)]` 快照，Swift 在回调里一次性拷成自己的值类型、当场结束借用，再交给主线程，主线程绘制左栏和顶栏时不调用 FFI、不加锁。用户自己的操作（新建、切换、改名、关闭）立即推送；后台变化合并到 ≤ 4Hz。
  - 控制动作（新建会话、添加项目、恢复、改预设）一律是非阻塞的命令入队，结果经事件返回，主线程不等待。
- **渲染**：`anyone_render_frame(session, buf, capacity, missing_glyphs, meta) -> Unchanged | Drawn | Error`（名称以实现为准），见 §3.2。
- **内存所有权**：`MTLBuffer` 归 Swift 所有，Rust 不在调用之外保留任何指针；Rust 分配的对象必须提供配对的释放函数。

---

## 3. Swift 外壳与渲染

### 3.1 窗口与输入

- 使用 AppKit：`NSSplitViewController`（左栏 | 终端），加一条顶栏。SwiftUI 只用在侧栏、顶栏、设置这类不受帧率约束的视图里。
- `TerminalView`：`NSView` + `CAMetalLayer`，实现 `NSTextInputClient`。
  - 中文输入法的预编辑文字绘制在光标处，候选窗跟随 `firstRect`；
  - `performKeyEquivalent` 先截取应用级快捷键，其余按键交给核心的键盘编码器。编码器每次先从终端同步当前模式（应用光标键、Kitty 键盘协议、modifyOtherKeys），再套用预设里的 Option-as-Alt（同步会把它清掉；默认值为 true，见 05 D-17），编码后写入 PTY。实测四家都会开启增强键盘：claude 和 agy 同时开 kitty flags=5 与 modifyOtherKeys=2，pi 和 codex 开 kitty flags=7（S2）。引擎在 legacy 模式下的 `Shift+Enter` 是 `CSI 27;2;13~`，不是 `\r`（S1），M1 用真实 CLI 验收；
  - 必须正确处理：`Shift+Enter`、`⌥+Enter`、`Esc`、`Ctrl+C/O`、方向键、触控板惯性滚动，以及 TUI 开启鼠标上报时的鼠标事件；claude 和 codex 开启了焦点上报（1004），窗口和会话切换时要发焦点进出事件。
- **粘贴**：
  - 文本走引擎的粘贴编码，它会按 bracketed paste 模式包裹。引擎判为不安全的粘贴（未开 2004 时含换行、内容里夹带 ESC）默认拒绝，由宿主弹出确认后再重试；确认后夹带的 ESC 会被替换成空格（S1）；
  - 剪贴板里只有图片时，把用户的 `⌘V` 转成该 CLI 自己的图片粘贴键 `Ctrl+V`，经键盘编码器按当前模式编码后发送（四家都开了 kitty，实际字节是 `CSI 118;5u`），由 CLI 自己读系统剪贴板。S3a 实测四家都能识别：claude 和 codex 显示 `[Image #N]`，agy 显示 `media attached (clipboard)`，pi 会把图片存成临时文件、把路径插进输入框，由模型调用 read 工具去读。这是把用户自己的按键意图换成 CLI 认的粘贴键，不属于"为了应答提示而合成按键"。剪贴板里同时有文本时，照常粘贴文本；
  - `shell` 会话和未适配的 CLI 走兜底：把图片存到 `$ANYONE_HOME/tmp/`（权限 0600），再用 bracketed paste 发送转义后的路径。实测 claude、codex、agy 会把粘贴进来的图片路径识别为附件，pi 则通过 read 工具读取；
  - 拖入的文件路径做 POSIX 转义，再按 bracketed paste 发送。
- **鼠标与选区**（M1-c2）：
  - **分流**：引擎**实际生效**的鼠标上报开着（含 X10），并且没按 Shift → 编码后上报给 TUI；否则交给本地选区（单击定位、双击选词、三击选行、拖动；没开上报时 Shift+单击固定离点击点更远的一端来扩展选区）。开着上报时 Shift 表示"开始新的本地选区"，指针临时变成 I 形：claude 运行在备用屏并开启 1000/1002/1003/1006（S5），在 claude 里只能按住 Shift 拖选。
  - **按键归属**：每个鼠标按键从按下到松开归属不变（上报或本地），中途按 Shift 或 TUI 切换上报模式都不改变；上报被关闭时取消上报归属，不转入本地选区。
  - **"实际生效"的判断**：`DATA_MOUSE_TRACKING` 只表示有追踪模式位被打开，引擎实际可能已是 NONE（例如只关了 1003 而 1000 的位还在），所以再用一个独立的编码器按当前状态试编一次确认，不动真实编码器的状态（M1-c2 实测）。
  - 内边距里的点击和滚轮夹到最近的网格边上再上报（引擎对负坐标不产生字节）。命令队列满时只丢弃移动事件，按下、松开、滚动、全选不会被丢。
- **滚动**：开着鼠标上报 → 滚轮事件；在备用屏并且开了 1007 → 按 DECCKM 发 `ESC O A/B` 或 `ESC [ A/B`（不经键盘编码器，避免 kitty 模式下编出只有按下、没有释放的事件）；否则在回滚历史中滚动。触控板的小数行累积，方向反转或碰到顶部、底部时清零；单次滚动夹紧到 ±256 行。回看时新输出不把视口拉回底部；按键、输入法提交、粘贴时清除选区并回到底部。
- **复制**：⌘C 在后台队列用引擎的 formatter 流式导出选区文本，再回主线程写剪贴板；上限 32 MiB，超出时不复制并发出提示音；⌘A 全选（含历史）。「编辑」菜单的「拷贝」「全选」与快捷键走同一个 responder 动作。点击与排队中的复制保持顺序。
- **其他**：窗口失焦时停止光标闪烁。

**应用与 Agent 图标**（D-33）。[矢量图标](../apps/macos/Sources/AnyOneApp/Marks.xcassets)随 SwiftPM 资源打包。主标同时生成 Dock 与 Finder 用的 `.icns`。Agent 的图形在侧栏、顶栏、历史和预设中一致，保留名称与状态的辅助功能标签。欢迎页列出本机工具，路径过长时从中间截断，悬停可看全。已添加项目但未选会话时，在当前项目下提供启动选择器和新建终端入口，沿用 ⇧⌘N、⌘T 的行为。

**侧栏活动**（D-32、D-35）。主干从项目展开控件接到各会话，子调用从对应会话向下分支。有实际改动时才列文件数和非零增删量。顶部波形随运行亮起，待处理时为橙色，点按先轮转到待输入会话，否则轮转到正在工作的会话（含活跃子调用）。只响应主动点按，跳过休眠和已让出的会话。侧栏、项目和子调用的开合尊重系统的“减少动态效果”。

会话与子调用按实际行位置连线。可见且在运行的分支用 Core Animation 沿线推进亮段，空闲行选中时只扫过一次。窗口遮挡、收起侧栏、行移出视口或系统开启“减少动态效果”时不循环播放，图标、状态文字和选中描边独立保留。动效不驱动终端取帧或工作区快照。

### 3.2 渲染管线

- **按需驱动**：只有当前可见的终端视图才渲染，而且只在核心发出脏信号或光标翻转时才唤醒 `CADisplayLink`，静止时 0 FPS。
- **三缓冲**：3 块 `storageMode: .shared` 的 `MTLBuffer` 轮流使用，用信号量与 GPU 完成回调同步。
- **每一帧**：
  1. Swift 把空闲缓冲的指针传给核心。
  2. 网格没有脏行，**并且**光标、主题等合成状态也没变时，核心立即返回 `Unchanged`（只改光标可见性时网格不会变脏，S1）。同步输出（2026）期间不交帧，引擎不会替宿主拦住中间帧。
  3. 否则核心短暂持锁，把整份格子数据拷进缓冲。核心为每个会话保留一份 CPU 侧的稠密格子缓存（cols×rows，每格 16 字节：字形槽位、前景色、背景色、样式位），只按引擎的脏行增量更新；每帧都拷整份（200×50 约 160KB），这样三缓冲轮换时不需要做跨帧比较。字形槽位由核心分配，键是字形簇加粗体、斜体和宽度，整个运行时共享；首次出现的字形放进缺失列表返回。稳定状态下每帧不分配内存。
  4. Swift 用 CoreText 光栅化缺失的字形，补进**一张 RGBA8 图集**。图集按格子大小切成槽位，宽字符占同一行里相邻的两个槽位；每个槽位另有一个"彩色"标志：普通字形按前景色着色，emoji 原样使用。字体或缩放变化、图集用满时，Swift 让核心重置映射，代数加 1（2026-12-01 主控定，取代原来的两张图集，更简单）。
  5. 两次实例化绘制完成整帧：第一次画背景和选区，第二次画字形、光标和装饰线。
- **字体**：等宽主字体（默认是系统等宽字体 SF Mono，14pt）+ 中文回退（PingFang SC）+ Nerd Font 图标 + Apple Color Emoji。宽字符占两格，适配 Retina 缩放。
  - **呈现方式**：簇里有 VS16，或者首个字符的 Emoji_Presentation 为是并且没有 VS15，才按彩色 emoji 处理；其余一律按文字处理，回退时跳过彩色字体（顺序：Menlo → STIX Two Math → Apple Symbols → Zapf Dingbats → Hiragino Sans → Arial Unicode MS），只有彩色字体有这个字形时，取它的 alpha 按前景色着色。原因：claude 用 `⏺` 的颜色表示状态，而系统等宽字体的回退顺序会先选中 Apple Color Emoji（M1-b 实测）。
  - **排版**（M1-b 主控定，对照原型图）：
    - 行高取字体自身行高与 1.3 倍字号中较大的一个，多出来的空间上下平分；
    - 下划线和删除线的位置、粗细取字体度量，粗细至少 1pt；
    - 终端区四周留白，左右 8pt、上下 6pt；
    - 回退字体的字形和 emoji 超出槽位时，等比缩小后居中放入，主字体的字形共用一条基线。
  - **图集**：起始 2048²，装不下时先重置；还装不下就翻倍，最大到 8192²；仍然装不下时报错并关闭会话。
  - **字体只解析一次**：主字体、粗体、斜体和回退字体在整个进程里按名字只解析一次，所有终端共享；缺字时的级联回退查询（`CTFontCreateForString`）按字形簇缓存，并串行执行。原因：M1-c1 验收时，10 个渲染线程同时首次按名字查字体，进程与 fontd 的同步 XPC 连接卡死，再也不回复，而且系统调用没有超时。M2 同时恢复多个会话时也会触发这个问题。
- **选区**：格子带 `SELECTED` 位时，底色用主题的选区色（默认冷蓝 `#2E436E`），**文字保留原来的前景色**，以免冲掉语法高亮、diff 红绿和 Agent 状态色，也和 TUI 自己的反色（SGR 7）区分开；文字与选区色的对比度低于 2.25:1 时，这一格改用默认前景色。四种光标形状叠在选区上都保持可读。没有选区时跳过逐行的选区查询（帧 P95 与没有选区功能时相同）。主控 2026-12-01 定（Neon 对照原型图的建议；可回退）。
- **方框与块字符**（U+2500–U+259F，以及 Powerline 的 U+E0B0–U+E0B3）不依赖字体，按格子像素程序化绘制，保证 TUI 边框和像素画没有缝隙。直线和块对齐到整数像素；圆角、斜线和 Powerline 箭头用路径抗锯齿绘制。实测（M1-b，200×50，M1 Pro）：核心生成一帧，整屏都脏时 P50 约 0.29ms，只有一行变化时约 9µs。
- **着色器**放在 SwiftPM 资源里，用 `.process("*.metal")`，由命令行 `swift build` 预编译成 `default.metallib`（实测加载 1.4ms；运行时从源码编译冷启动要 577ms），打包时随资源包放进 `anyOne.app`。
- **离屏渲染**：`anyOne --render-fixture <bytes> --cols N --rows M --out x.png` 走同一条 Metal 管线，输出 PNG。这是主控看图验收渲染效果的手段（在 M1-b 建立）。字节经一个没有进程的回放会话喂给 VT，这时引擎产生的应答一律丢弃；M2 热重连回放字节环时复用同一条路径。

### 3.3 系统集成

- 后台会话变为"等你处理"，或者从"运行中"变为"就绪"时，发 `UNUserNotificationCenter` 通知。
- 只要有会话在运行，就持有 `IOPMAssertion`（`PreventUserIdleSystemSleep`），防止系统空闲休眠打断长任务；全部空闲后立即释放。
- **分层**（M2-b，2026-12-02 评审）：是否通知、通知的内容、是否需要防休眠，全部由核心判断（Swift 只把 App 是否在前台告诉核心）；Swift 只做投递和持有系统断言，不做判断。防休眠时同时用 `ProcessInfo.beginActivity` 避免 App Nap 推迟后台事件。`anyoned` 不参与：它不解析 VT，分不清 Agent 在运行还是空闲，也没有 App 身份去发通知。只有作为 `.app` 运行时才访问 `UNUserNotificationCenter`（`swift test` 和离屏模式下没有 bundle，访问会崩溃）。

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
| codex | `-m gpt-6.2-sol -c model_reasoning_effort="high" --no-daemon`（2026-12-05 复核后保留，见 05 Q-02） |
| agy | `--model gemini-4-neon-high --dangerously-skip-permissions` |
| pi | `--model openai-codex/gpt-6.2-sol --thinking high` |

**在 App 里编辑**（M4-a，05 D-27）：`⌘,` 打开设置窗口。字段的解析、校验、规范化和"将运行"预览都在核心（`profile` 模块，纯函数，经 C ABI 同步调用）；state 线程写库前再校验一次。额外参数按 POSIX 引号规则分词（不做变量展开），存为 JSON 字符串数组；预览与真实拉起共用同一段参数拼装（`agents::launch_args`）。拒绝三类额外参数：会破坏会话身份的（各家恢复、续接、分叉与会话 ID 参数，codex 的子命令名）；会把会话或转录放到核心找不到的位置的（远程或云端会话、pi 的 `--agent-dir`/`--session-dir`）；直接传密钥的（pi 的 `--api-key`，改用环境变量）。环境变量拒绝 `ANYONE_*`、`TERM`、`COLORTERM`、`TERM_PROGRAM`、`PI_CODING_AGENT_SESSION_DIR`；数据目录的覆盖（`CLAUDE_CONFIG_DIR`、`CODEX_HOME`、`PI_CODING_AGENT_DIR`）保留，核心按子进程的实际环境解析数据目录。这些清单按各家 `--help` 集中在 `profile` 模块，**CLI 升级后随本节 §9 一起复核**。Agent 类型创建后不可改；每个类型有预设时恰好一个默认（删掉默认时同类排序最前的接任，迁移 010 补齐旧库缺默认的分组）。

**按次选择**（D-36）。项目行 `+`、`⇧⌘N` 和子调用详情共用选择器，点启动或按回车后才创建。预设列表按图标和名称逐行显示，同类有多份才标默认项。模型可从本机预设和常用建议中选，也可手填。思考档位随工具变化。核心核对预设版本，在副本上校验并写入新会话快照，恢复沿用该快照。额外参数已显式指定同一选项时提示先移除冲突。选择器不写预设，`⌘N` 和 `⌘T` 保留快捷路径。

**一键终端**（M5-a）用项目行的终端按钮或 `⌘T`。选中会话属于目标项目时沿用记录的工作目录，否则取项目根目录。没有项目时先选目录，按该目录打开，不追踪 shell 后续的 `cd`。核心在处理创建命令时只取当时默认的 `shell` 预设。缺失时由用户明确选择“重建并打开”，确认时已有默认终端预设就用它。全程不走 `⌘N` 的跨类型回退。

### 4.3 拉起进程

- **执行方式**：由 PTY 宿主直接 exec 可执行文件的绝对路径，**不先起交互式 shell 再敲命令**。这样会绕过用户 shell 里的 alias 和函数（例如 Otty 包的 `codex()`），参数完全由预设决定。
- **argv**：预设参数加上会话身份参数（§6.1）。
- **env**：
  - 以水合后的环境为基础，按前缀剥掉别家终端和外层 Agent 的标记：`OTTY_*`、`WEZTERM_*`、`KITTY_*`、`GHOSTTY_*`、`ITERM_*`、`WARP_*`、`ALACRITTY_*`、`VSCODE_*`、`TERM_PROGRAM*`、`TERM_SESSION_ID`、`LC_TERMINAL*`、`CLAUDECODE`、`CLAUDE_CODE_*`，以及 `PWD`、`OLDPWD`、`SHLVL`、`_`。从终端里直接启动 App 时，这些变量会经由登录 shell 原样传下去；漏剥 `CLAUDECODE` 会让 claude 误以为自己是嵌套会话（S4）；
  - 设置 `TERM=xterm-256color`、`COLORTERM=truecolor`、`ANYONE_SESSION_ID=<id>`；`LC_ALL`、`LC_CTYPE`、`LANG` 都没有时补 `LANG=en_US.UTF-8`（launchd 环境不带语言变量，水合也不一定补上，缺了会让 CLI 按 C 语言环境处理中文）；
  - `TERM_PROGRAM` 如实设为 `anyOne`，不冒充别家终端。codex 会按 `TERM_PROGRAM`、`GHOSTTY_RESOURCES_DIR` 等识别终端，据此在 `osc9`、`osc777`、`bel` 中选通知方式；它的完成态已经由 OSC 7501 覆盖，通知只作兜底（实际选到哪种方式待订阅恢复后验证）。
- **环境水合**（S4 在 launchd 环境下实测：launchd 只给 `PATH=/usr/bin:/bin:/usr/sbin:/sbin` 等 15 个变量）：
  - 启动时先读缓存 `~/.anyone/env-cache.json`（约 4.5KB，读取加解析 < 1ms）；缓存里有用户 shell 导出的密钥（如 `*_API_KEY`），文件权限 0600、目录 0700，日志里只记变量名；
  - 后台执行 `$SHELL -lc` 刷新缓存，实测 1.6~2.4 秒。命令里先输出一个 NUL 分隔的标记再执行 `env -0`，只解析标记之后的内容，避免 rc 文件的杂项输出混进来；
  - 预设用到的 CLI（以及 codex 需要的 `node`）在水合后的 PATH 里找不到时，再用 `$SHELL -ilc` 补一次（实测 4.0~4.4 秒，超时设 8 秒），并把选用的方式记进缓存。原因：nvm 一般只在 `.zshrc` 里加载，`-lc` 读不到；只有 `.zprofile` 主动 source 了 `.zshrc` 时，`-lc` 才够用；
  - `codex` 是 Node 脚本，水合后的 PATH 里必须能找到 `node`。
- **进程组**：子进程是 PTY 会话的首进程，自成一个进程组。关闭会话时先发 SIGHUP，宽限期后依次发 SIGTERM、SIGKILL。codex 的 `node_repl` 子进程会另建进程组，但实测向根进程组发 SIGHUP 后没有残留（S2）。**codex 的工具进程不同**（2026-12-05 主控实测 0.174.0，带不带 `--no-daemon` 一样）：工具命令（如 `sh -c sleep 87`）是 codex 根进程的子进程，但自成进程组、没有控制终端；对根进程组发 SIGHUP 或 SIGTERM 后 codex 退出，正在跑的工具进程树存活成孤儿。所以用户关闭会话时，守护进程在发第一个信号之前记下根进程的全部后代（pid、启动时间、进程组），之后每一步升级都同时发给"由后代领头的其他进程组"，发之前用启动时间核对、不对 pid 已被复用的进程发信号（M2-a4）；Agent 自己正常退出时留下的后台进程不管。实现要点（M2-a4，2026-12-05）：每轮一次 `proc_listallpids` 建父子表（约 1000 个系统进程时 P95 约 0.56ms），接纳父子关系要求子进程启动时间不早于父进程；被调试器附加（`PROC_FLAG_TRACED`）的进程及其子树不收；根进程用 `waitid(WNOWAIT)` 保留到记下原进程组成员之后再回收，防止根组编号被复用后误发；首次快照失败先有上限地重试（≤ 200ms）再发 HUP；SIGKILL 后最多再等 1 秒。PTY 传输故障触发的拆除与用户关闭同样处理。已接受的残余风险：核对身份与 `kill(-pgid)` 之间的微秒级窗口；快照之前已脱离进程树的进程。宽限期各 2 秒，以整个进程组清空为准，不只看根进程。
- **拉起方式**：守护进程 fork 后在子进程里依次 `setsid` → 打开 slave → `ioctl(TIOCSCTTY)` → 把 slave 接到 fd 0/1/2 → `chdir` → 全部信号处置复位为默认、清空信号掩码 → 用 `PROC_PIDLISTFDS` 列出自己实际打开的 fd、关闭所有大于 2 的（列表可能被截断时拒绝 exec）→ `execve`；fork 到 exec 之间只做异步信号安全的调用，参数和缓冲区在 fork 前备好。任何一步失败都经一条 CLOEXEC 管道把 errno 回报给父进程，父进程读到 EOF 才算拉起成功，否则回收子进程、按原错误码报错，最多等 2 秒。拉起延迟 P50 约 2.0ms、P95 约 2.6ms（M2-fix1 实测）。**不能用 `posix_spawn`**（2026-12-05 主控实测，macOS 27.2）：`POSIX_SPAWN_SETSID` 加文件动作里不带 `O_NOCTTY` 打开 slave，子进程**拿不到控制终端**（TPGID 为 0），缩放时 SIGWINCH 发不到 TUI、热重连的整屏重绘失效、`shell` 会话的 Ctrl+C 无效；macOS 的 `/bin/sh` 启动时会自己去拿控制终端，所以只用 `/bin/sh` 的测试发现不了，相关测试必须用非 sh 的程序（`/bin/sleep`、`zsh -f`）。也不要 fork 后循环关闭到 fd 上限：本机上限为 52 万，每次拉起约 70ms。slave 从未被打开过时，`TIOCSWINSZ` 会失败，所以父进程要先打开一个不可继承的占位 fd 来保住初始尺寸，拉起后关掉。
- **退出判定**：收到 `NOTE_EXIT` 后，把 master 里已有的输出读到 EAGAIN 就报告退出（根进程退出前写出的字节此时都已在缓冲区里），之后继续读到 EOF。不能等 EOF：`nohup` 起的后台进程可能一直持有 slave。

---

## 5. 状态感知

### 5.1 状态机

```text
Starting → Running ⇄ WaitingInput(permission | question | auth) ⇄ Ready → Exited(code) | Error(reason)
```

另有一个**未读**标记：会话在没有聚焦时进入了 `Ready` 或 `WaitingInput`。左栏显示状态与未读标记，底部显示运行中的会话数。

**补充规则**（2026-12-02 评审后定，见[评审记录](research/consults/2026-12-02-m2b-design-review.md)）：

- **`Dormant`（休眠）**：守护进程里已经没有这个会话（机器重启、守护进程崩溃或被杀），等用户聚焦时再按需恢复（§6.2）。休眠不产生通知。
- **退出**：退出码 0 → `Exited`；非 0、或被信号结束（用户关闭引起的除外）→ `Error`，原因写退出码或信号。OSC 7501 的 `error` 也进 `Error`，之后再报 `working` 就回到 `Running`。
- **`shell` 会话**拉起后直接是 `Ready`，目前只按根进程退出变化。终端内的前台 Agent 可以上报 OSC 7501（§9），临时身份归属留给 M6-a。
- **`clear`** 不改状态、不产生未读和通知，等随后的进程退出。各版本的退出信号见 §9。
- **一轮结束**：从 `Running` 进入 `Ready`，不论报的是 `done` 还是 `idle`。
- **启动噪声**：会话收到用户第一次输入之前的状态变化，只更新状态，不产生未读和通知（S2 中 codex 启动时曾自报一次 `idle → working → idle`；agy 启动时约 0.3 秒的 `blocked:auth` 另按 §5.2 处理）。挂接已有会话时，以回放结束时的状态为起点，之后的变化照常产生未读和通知。
- **通知的条件**：会话不在历史回放中；会话在后台（App 不在前台，或者不是聚焦的会话）；发生 `Running → Ready`，或者从别的状态进入 `WaitingInput`。同一次跳变只通知一次；TUI 自己发的 OSC 9/777 通知在有 OSC 7501 状态的会话里不再单独弹出。

### 5.2 信号来源（按优先级）

| 层 | 来源 | 内容 | 阶段 |
| :-- | :-- | :-- | :-- |
| L1 | **OSC 7501**（四家内置，§9） | 收到探测 `ESC ] 7501 ; ? ST` 时，引擎（`PROGRAM_STATUS` 回调，§2.2）按相同的终止符应答 `ESC ] 7501 ; ? : states=idle,working,done,blocked,error : kinds=permission,question,auth ST`。claude、agy、pi 先探测，**收不到应答就一帧都不发**；codex 不探测，直接上报。上报帧是冒号分隔的 `key=value`：`state=…:app=…[:kind=…][:msg=<base64 描述>]`，各家字段顺序不同，解析不能依赖顺序。映射：`working` → Running，`blocked` + kind → WaitingInput，`done`（一轮正常结束）→ Ready 并按 §5.1 置未读，`idle`（启动后或被中断后的空闲）→ Ready，`error` → Error，`clear` → 清除。agy 启动时会先报约 0.3 秒的 `blocked:auth` 再报 `idle`，所以首个 `idle` 之前 1 秒内的 `blocked:auth` 不算 WaitingInput。支持层级 `id`（S2 未观察到） | M2 |
| L2 | 进程 | 守护进程上报的退出码 → Exited 或 Error | M2 |
| L3 | 转录文件（只读） | 标题（第一条真实用户消息）在 M2；模型、token 在 M3 | M2/M3 |
| L4 | 单会话注入（不写配置） | claude 和 agy 通过 `--settings` 挂一个 statusLine，指向 `anyone tap`，拿 5h/7d 配额、费用和上下文占用。`anyone tap` **必须串联调用用户自己配置的 statusLine 命令**（S2：`--settings` 和用户设置按顶层键合并，但注入的 statusLine 会把用户原有的整个替换掉），只读读取用户设置来找到它，并原样输出它的结果，不能让用户自己的状态栏消失。做法（M3-d，05 D-24）：启动与恢复命令加 `--settings '{"statusLine":{"type":"command","command":"<anyone> tap <kind> --home <ANYONE_HOME>", …用户原有 statusLine 的其余键}}'`；预设里已有 `--settings` 或 `--setting-sources` 时不注入（tap 读的是磁盘上的配置，无法知道 CLI 实际启用了哪些来源）。注入时只带上用户 statusLine 里校验合法的展示字段（claude `padding`/`refreshInterval`，agy `padding`/`enabled`/`stack_with_default`）；agy 用户没有自定义命令时设 `stack_with_default: true`，保住内置状态栏。tap 用环境变量 `ANYONE_TAP_ACTIVE` 防止嵌套调用自身（顶层会话的环境里会去掉它）；解析 stdin 逐字段容错（agy 的 `model` 是含 `id` 的对象）。`anyone` 打包在 `Contents/Helpers/anyone`（M3-d）。`anyone tap` 每次被调用时：读完 stdin，把白名单字段（配额、费用、模型、档位、厂商会话 ID；不含邮箱、账号、路径与正文）原子写到 `<ANYONE_HOME>/run/tap/<ANYONE_SESSION_ID>.json`（0600），再按用户配置的优先级解析出生效的 statusLine 命令，用 `/bin/sh -c` 以同样的 stdin 运行并透传输出与退出码；自身任何失败都只跳过写文件。核心在转录读取的同一节奏上读这些文件。codex 的配额从 rollout 读取（只取默认池：`limit_id` 缺失、为 `null` 或为 `codex`；Spark 等其他池忽略）；`-c notify=[…]` 原定作一轮结束的兜底信号，因 OSC 7501 已可靠覆盖，M3 先不做，出现漏报再加 | M3 |

**订阅额度**（D-34）。复用上述本地来源和 D-24 的账号划分。面板按账号区分额度，标明来源、上报和重置时间。agy 的 Gemini 与第三方模型分开缓存，后者单列缓存来源 `agy:3p`，对外沿用同一账号。缺字段保留上一次观测，明确停用则立即撤下该窗口，记录停用时刻以拒绝晚到的旧值。没有重置时间时不推算，最近记录最多展示一个窗口跨度。已过期显示“—”。

未选会话时，顶栏和面板均显示剩余比例。顶栏按账号和额度池分列有效窗口，空间不足时分两行或只显示各池最低余量，省略项以数量提示。选中会话后恢复已用比例，只展示匹配的额度，最窄时保留已用比例最高的有效窗口。右侧有空间时附上其他订阅的摘要（Codex、agy），同一家有多个账号时只在面板区分。额度显示不读取登录凭据，不额外启动 CLI 或轮询账号。

- **禁止**：屏幕正则识别；写配置；为了"应答"Agent 的提示而合成按键。
- **防串台**：状态只认会话自己 PTY 上的 OSC 7501。S2 已证实：claude 的 Bash 工具在没有控制终端的会话里运行，`/dev/tty` 打不开；四家的 `-p` / `exec` 即使在有控制终端的 shell 里运行，也不会往 TTY 写 7501。L4 事件要核对 `ANYONE_SESSION_ID` 和会话的根进程。
- 某家 CLI 不应答探测时的兜底：agy 可以设置 `AGY_CLI_OSC7501=on`（跳过探测直接上报）；codex 本来就不需要探测。

---

## 6. 会话身份、持久化与恢复

### 6.1 身份

- **anyOne 主键**：`session_id`（UUID）。
- **厂商会话 ID**：
  - **claude / pi**：启动时传 `--session-id <session_id>`，转录路径因此确定（pi 在 ID 不存在时会新建会话）。
  - **codex / agy**：进程拉起后按 200ms、500ms、1500ms 退避，用 `proc_pidinfo(PROC_PIDLISTFDS)` 加 `PROC_PIDFDVNODEPATHINFO` 反查进程打开的文件。codex 的 Node 包装脚本会用 `execve` 把自己替换成原生二进制，所以会话根进程就是 codex 本身（S2）。
    - codex：rollout 文件**在第一轮时才创建**，之后一直以追加方式打开，从 `sessions/…/rollout-<ts>-<id>.jsonl` 取 ID。零轮会话没有 rollout，按零轮会话处理（§6.2）。
    - agy：转录文件不常开，但会话期间一直以读写方式打开 `~/.gemini/antigravity-cli/conversations/<id>.db`，从这里取 ID（S2 在第一轮之后验证过）。
  - 兜底办法是找"启动之后创建、cwd 一致"的转录文件，并且只在结果唯一时才认定。M3 注入 statusLine 后，claude 和 agy 的 stdin JSON 里也直接带 `session_id`。
  - **反查时机**（2026-12-02 评审修订）：拉起后的那一轮退避对 codex 基本会落空，因为用户通常在 1.5 秒之后才发第一句话。所以只要还没拿到厂商 ID，在这三个时机各做一轮 200ms、500ms、1500ms、4000ms 的退避：拉起之后；每次进入 `Running`；挂接已有会话之后。拿到就落库，并停止这个会话的反查。进程很快退出、没来得及反查时，在退出时用上面的兜底办法补一次。
- **进程指纹**：收到 `spawned{pid}` 后，记下 `pid` 和进程启动时间（`proc_pidinfo` 的 `PROC_PIDTBSDINFO`），供恢复前确认旧进程已退出（§6.2）。

### 6.2 恢复

- **App 重启，守护进程还在**：热重连（§1），Agent 不受影响。
- **守护进程不在了**（重启机器或守护进程崩溃）：会话显示为"休眠"。**按需恢复**：用户聚焦某个会话时，才用"恢复命令 + 预设参数"拉起它，绝不一次性拉起全部。
  - claude：`--resume <id>`（追加写回同一个转录文件）
  - codex：`resume <id>`（重新以追加方式打开同一个 rollout）
  - agy：`--conversation <id>`（`--resume` 是它的别名）
  - pi：`--session-id <id>`，和启动时用同一个参数，要求 cwd 相同（S2 已验证四家都能跨进程接上；codex 只验证到能载入历史，因为订阅过期，没能跑出新回合）。
- **零轮会话**：没有厂商 ID，**或者转录文件不存在、为空**，都按零轮处理：保留这条会话记录，用原预设的新建命令拉起。claude 新建时就带了 `--session-id`，零轮的 claude 会话也有厂商 ID，这时对它 `--resume` 会直接报错，所以必须看转录文件。
- **恢复的步骤**（2026-12-02 评审）：
  1. **确认旧进程已退出**：守护进程被 `kill -9` 后，旧 Agent 可能还在收尾、写转录。用记下的 `pid` 和启动时间查：进程不存在，或者同一个 `pid` 的启动时间不同（`pid` 已被复用，**不能对它发任何信号**），都算已退出；启动时间相同就是旧进程还在，等最多 3 秒，仍未退出就提示用户稍后再试，不暗中杀掉它；
  2. 会话原来的 cwd 必须还在（pi 的恢复要求 cwd 相同；worktree 被删时明确报错，不在别的目录拉起）；
  3. 按零轮规则选恢复命令或新建命令，用**原来的会话 `uuid`** 经守护进程拉起；
  4. 更新进程指纹（§6.1）。
- **App 启动时的对账**（守护进程 `list` × 库）：
  - 两边都有、进程还在：在后台**逐个**挂接（不可见、不建渲染帧，一次只回放一个；挂接应答与回放无进度各 5 秒超时，最多 3 次重试；用户点选的会话优先），以回放末态为基线、再消费实时状态，这样没点开的会话状态灯、通知、防休眠也正确（M2-b3b 主控决定，2026-12-05；只挂接已在运行的会话，不拉起任何进程）。库里标着"正在关闭"的，补发 `close`；
  - 两边都有、根进程已退出：挂接回放出最后的画面，记下退出码；**不自动 `close`**，留着让用户看报错现场，用户关闭或归档时再 `close`；
  - 库里说活着、守护进程里没有：一律转为 `Dormant`，不拉起任何进程，不通知；
  - 守护进程里有、库里没有（例如库被删或损坏后重建）：进程已退出的直接 `close`；还活着的**收编**——用 `proc_pidinfo` 读它的 cwd 和可执行文件名，归到对应项目、补一条会话记录，然后照常挂接。不能直接关掉，那可能是用户正在跑的长任务。
- **写入顺序**：先在库里写好会话记录（状态 `Starting`，`uuid` 已定），再发 `spawn`；每次发 `spawn` 之前记下本次派发的时间与实际解析出的厂商数据目录（反查、退出兜底都用这次的记录，不按最新的登录环境重算；退出兜底的扫描下界是本次派发时间）；收到 `spawned` 后补写进程指纹。没有指纹的休眠会话恢复前，扫描当前用户进程的 `ANYONE_SESSION_ID`：命中按"旧进程还在"处理；扫描不完整（系统隐藏了某些进程的环境）时不自动恢复，由用户点"仍然恢复"确认。已绑定的转录只有确认不存在或为空才按零轮新建，读取失败保留绑定，拉起成功后才更新绑定。关闭时先写"正在关闭"，再发 `close`。这样 App 在任何一步崩溃，下次启动都能按 `uuid` 对上账：没发出 `spawn` 的转为休眠，已经拉起的在 `list` 里能找到。
- **关闭、归档与重新打开**（M4-b，05 D-28）：
  - 关闭先写"正在关闭"，再发带请求 ID 的 `close`。会话在两个条件**同时**成立时才归档进历史：① 守护进程已确认释放它的 `uuid`——当前守护进程的 `list` 里没有它，或 `attach`/`close` 在协议上回复 `UnknownSession`（`NotRunning` 和本地连接失败都不算）；没有守护进程在监听（socket 不存在或无人监听）时，`list` 按空结果处理，与冷启动一致；② 转录收尾已读完并落库。这样从历史立即重新打开时，不会撞上同一个 `uuid` 还没退场的旧会话。
  - 断线或替换守护进程时，旧连接上得到的释放结论全部作废，由下一张清单重新确认。
  - 所有可能改变这两个条件的事件（关闭命令、退出、清单对账、挂接结果、转录轮次结束、守护进程更新结束）都走同一个判定入口；等释放期间，`state` 线程为这些会话自带一个清单复查截止时间（250ms 起翻倍、上限 5s），不依赖别的事件推动；普通清单的调度与它互相独立，一次 `list` 同时满足两边。
  - 重新打开 = 在一个事务里取消归档、转为休眠：清掉 `closing`、`unread`、`last_error`、`spawn_uncertain`；**保留** `pid`、`pid_started_at`（观察到退出时它们本来就已清空），以及没观察到退出时的派发时间——聚焦时照常执行上面"确认旧进程已退出"那一步。会话按冷启动的顺序 `(created_at, id)` 插回原项目，之后由按需恢复接续原对话（零轮按上面的规则新开）。
  - 历史列表经 `state` 线程异步查询（每个项目最近 50 条，可按标题过滤），"没有可接续的对话"的提示与恢复共用同一段零轮判定；一次查询对同一个厂商目录最多遍历一次。
- **单实例**：同一个 `ANYONE_HOME` 只允许一个 App 实例，启动时对 `run/app.lock` 加非阻塞的 `flock`（0600，任何路径都不删除这个文件），拿不到就退出（离屏渲染等不开库的调试模式除外）。默认实例退出前，只激活同 bundle ID 且打开了同一规范化锁文件的唯一候选，查不到或有歧义时不激活。收到不是自己发起的 `detached` 时，不自动重新挂接，只提示"已在别处打开"，避免两个客户端互相顶掉。
- **隔离实例**（E4）：显式设置非空 `ANYONE_HOME` 时，拒绝与默认目录重合的路径（含别名）。顶栏、设置和确认框标明“测试实例”与进程 PID。侧栏偏好只留在内存。测试实例用带标识的路径输入框选择目录，后台校验，避免[系统文件面板](https://developer.apple.com/documentation/appkit/nssavepanel/identifier)读写日常实例的上次目录。默认实例仍用 `NSOpenPanel`。测试实例不接入系统通知，抢锁失败不激活其他窗口。CLI 自己的数据目录仍由其环境决定（§4.2）。

### 6.3 存储

- 位置：`~/.anyone/anyone.db`；运行态在 `~/.anyone/run/`（socket、pid）。测试用 `ANYONE_HOME` 指向临时目录；macOS 的 socket 路径不能超过 104 字节。
- M2 的表：
  - `projects`（id、name、root_path、git_common_dir、sort_order）
  - `launch_profiles`（id、agent_kind、name、model、effort、extra_args_json、extra_env_json、is_default）
  - `sessions`（id、project_id、cwd、agent_kind、profile_id、vendor_session_id、transcript_path、title、title_is_manual、state、last_exit_code、created_at、last_active_at、archived_at）
  - 2026-12-02 评审补充：`launch_profiles` 加 `option_as_alt`（05 D-17）；`sessions` 加 `unread`、`closing`（"正在关闭"的意图）、`pid` 与 `pid_started_at`（进程指纹），以及创建时的 `model`、`effort`、启动参数快照——改动或删除预设不影响已有会话的显示和恢复，`profile_id` 用 `ON DELETE SET NULL`。
- **连接**：只在 `state` 线程上用一个连接；WAL、`synchronous=NORMAL`、`foreign_keys=ON`、`busy_timeout`。链接系统自带的 SQLite（不编译进来）。版本用 `PRAGMA user_version`，每一版的迁移在一个事务里完成；库的版本比 App 新时拒绝写入。默认预设只预置一次（在库里记下已预置），用户删改后不会被重新灌入。只有结构性的变化（新建、关闭、绑定厂商 ID、改名、退出）立即提交；状态变化合并后提交，不为持续输出反复写盘。库损坏时把原文件改名保留，重建空库，再按上面的对账规则从守护进程收编。
- M3 增加：转录读取游标表 `transcript_cursors`（每个会话的每个转录文件一行：`dev`、`inode`、`offset`、去重键，以及该文件计入的 `input`、`cache_read`、`cache_write`、`output`、`reasoning`；游标与计数在同一个事务里提交，文件身份变化时清零重算）；`sessions` 加 `observed_model`、`context_tokens`（M3-c）；配额表（M3-d）。
- **用量的口径**（M3-c，05 D-22）：会话的 token 是它所有转录文件之和（claude 包括 `<sid>/subagents/` 下的子代理文件）；上下文大小取主转录最近一次响应的 `input + cache_read + cache_write`；输出速度是最近 5 次输出 ≥ 200 tokens 的响应的 `Σoutput / Σ耗时`，耗时从请求开始算到响应写完（含首 token 延迟），只在内存里。读取只在绑定、启动水合、会话运行中或等你处理时每 2 秒、状态切换时进行，每个文件每次 ≤ 512KB、每轮合计 ≤ 2MB。
- 对话正文以各家的转录文件为准，anyOne 只存索引。

---

## 7. 跨 Agent 调用观察（只看不管）

- **进程形态**（2026-12-05 主控实测）：claude 的 Bash 工具命令是 claude 根进程的直接子进程（自成进程组、没有控制终端），codex 的工具进程同理（§4.3）；Agent 派出的一次性调用就在会话根进程的后代里。例如用户派活脚本里的 `printf … | codex exec … -o <结果> - > <日志> 2>&1 &`，祖先链是会话根 claude → zsh（Bash 工具）→ bash（脚本）→ bash（管道子 shell）→ codex；fd0 是管道，fd1、fd2 是日志文件。codex 的 Node 包装会 `execve` 成原生二进制，argv 仍是 `codex exec …`，它自己还会派生 `codex-code-mode-host`、`node_repl` 等辅助进程；pi 的入口是 sh 启动脚本，最终 exec 成 `node …/pi -p …`；claude 的可执行文件名是版本号（argv[0] 通常是 `claude`）。
- **识别**：在 `state` 线程上扫描（不新建常驻线程）。只在有 Agent 会话处于运行中或等你处理、或者还有存活的子调用时每秒一次，另在状态切换、启动对账和后台挂接后各补扫一次；其余时候不扫，保证全部空闲时 CPU 为 0。一次扫描用 `proc_listallpids` 建一次进程表，从指纹（pid + 启动时间）一致的会话根进程向下找严格的后代，只对后代读 argv（`KERN_PROCARGS2`）。argv 先跳过解释器（`node`、`bun`、`sh`、`bash`、`zsh`、`env`），再按程序名认：`codex` 的第一个位置参数是 `exec` 或其别名 `e`；`claude`、`agy`、`pi` 带 `-p`/`--print`。**只认最外层**：子调用内部的进程不再单独计数。从 argv 解析模型（`-m`/`--model`）、档位（codex `-c model_reasoning_effort`、claude 与 agy `--effort`、pi `--thinking`）、工作目录（codex `-C`，否则进程 cwd）和结果文件（codex `-o`）。父进程退出后被 launchd 收养的子调用按 pid + 启动时间续命；新出现的孤儿候选，靠它继承的 `ANYONE_SESSION_ID` 归属回原会话。 **标题被改写的进程**：pi 1.8.0 设置 `process.title`，Node 在 macOS 上会覆盖整个 argv 区，`KERN_PROCARGS2` 只剩 `["pi", "", …]`（2026-12-06 主控实测）；第一个参数能认出是哪家、其余参数全空时，改看 fd 1：不是终端就按一次性调用计，模型与档位未知（M3-b-fix1）。
- **侧栏**（M5-a）在父会话下展示一层调用，分列运行、结束和告警。当前台选中且连续挂接的会话出现新调用时自动展开，不移动焦点、替换正在看的详情或改变会话编号。首次扫描、切换、重连和后台发现不触发展开。同一会话下的同类调用用 PID 区分。折叠项目保留运行数和告警，侧栏及其辅助功能只显示告警类别。底栏的子调用数不计入会话运行数或防休眠判定。
- **详情**见 §7.1。日志页可跟随 fd1、fd2 重定向到的普通文件，或 `-o` 指定的结果文件。先给末尾 ≤ 64KB，之后每秒追加，去掉转义序列。尾随 fd1、fd2 时按文件身份（设备号 + inode）核对：路径已指向另一个文件（日志被轮转、删除后重建或被覆盖）时停止尾随，不读新文件，并在抽屉里写明"已停止跟随：日志文件已被替换"，已显示的内容保留（M4-z2；`-o` 结果文件不核对身份）。结束的子调用最多保留 10 分钟，每个会话最多 8 条明细，超出的运行中调用只计数。记录不入库，App 重启后靠扫描重新发现。
- **告警**（对应手册里踩过的坑）：
  - **疑似在等 stdin**：运行满 45 秒，fd0 是**写端仍开着**的管道，最近 45 秒输出文件没有增长、CPU 增量 < 0.2 秒。写端是否关闭用 `proc_pidfdinfo(PROC_PIDFDPIPEINFO)` 判断：实测写端关闭后 `pipe_status` 带 `0x80`、`pipe_peerhandle` 为 0。`printf … |` 这类早已写完的管道不会误报；
  - 日志里出现 `usage limit`、`not supported`、`unauthorized`、`not logged in` → 在对应调用上标红，详情显示命中行（按 `(inode, offset)` 增量读取）；
  - 以进程退出作为完成的依据，不看输出文件是否非空；拿不到非子进程的退出码（`NOTE_EXITSTATUS` 只对子进程有效），所以只显示"已结束"。结束时结果文件（codex 有 `-o` 时是该文件，否则与其他三家一样是 stdout）不存在或为空，提示"结束但没有最终输出"。
- **不做**：不在左栏为这类调用加会话行；不自动 kill（手动结束按钮见 04 推迟清单）；不改写命令；不建 worktree。argv 和 env 只在内存里解析出上面的字段，不记日志、不入库（agy 的 `-p` 后面就是提示词正文）。

### 7.1 一次性调用的转录归属与详情（2026-12-12）

在隔离数据目录用合成短标记实测（版本和字段见 §9）。用 `lsof` 采样已知 PID，再核对输入、输出和转录增量。11 次写入都能事后定位本轮。

- **Codex** 新建 4 次、续跑 2 次，6/6 从调用进程的 fd 找到 rollout，首次观测在启动后 0.32～2.25 秒。文件身份、文件名 ID、首行 `session_meta` 的 ID、`source=exec` 和 cwd 均相符。同目录四并发时四份都在变化，逐个 PID 核对才分得开。同一文件跨三轮，取首条任务会错两次。
- **Claude** 新建 3 次、续跑 2 次，5/5 有转录，98 次 fd 采样均未捕获。显式 ID 或原调用已有的 JSON 结果可提供候选，普通文本且无 ID 时只保留进程和可读日志。两家关闭持久化各测一次，仍有 ID，均无转录。
- **展示正文前**，用进程指纹、打开的 fd 或可核实的厂商 ID 确认调用归属，核对数据目录内的普通文件及设备号和 inode，再绑定本次唯一回合。目录、时间或日志中的 ID 都不能单独定案。证据不足、竞争未决或文件替换时退回日志或进程状态。正文只在内存中按需读取，误绑一例即关闭对应路径。
- **Codex 本轮时间线**只接受已核实后代的本地 `exec` 新建或显式 UUID 续跑。每轮最多探测 4 个调用，每个每秒至多一次，共 10 次。核对进程的 sessions 目录、唯一已写入的追加句柄（[XNU `FWASWRITTEN`](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/sys/fcntl.h)）和 rollout 首行。最近 256 KiB 必须能覆盖进程启动后的全部回合起点，且该进程写入位置结尾的另一条完整记录必须印证唯一的回合 ID。确认后固定文件、线程、回合与游标。未确认的孤儿、争用、关闭持久化等情况只显示原因及可用日志。真实 Claude 直接或经派活脚本调用 Codex，新建、续跑和工具共 5/5 运行中与晚开均核对一致。`--ephemeral` 无正文，同一 UUID 的第二个写者被 CLI 拒绝。证据在本机 `.tmp/coord/m5-b/`。
- **详情**手动打开，Codex 默认显示时间线，其他调用只显示日志。一次只跟随一页，隐藏暂停，关闭释放。转录和主会话共用单轮 12ms、2 MiB、每文件 512 KiB 预算。仅本轮公开条目走独立回调，至多 200 条、每条 8 KiB、合计 128 KiB，命令、工具和最终回复按需展开。文件操作只列工具报告的路径，回合结束不代表进程退出。用户可按 [05 D-29](05-open-decisions.md) 在此目录新建空白会话。
- **扫描基线**取自 release `state::subcalls::tests::scan_latency`。926 个进程、6 个会话根、3 个子调用，5 轮各 101 次，单次扫描耗时的 P50、P95 各轮中位数为 1.64ms、3.77ms，不含转录定位。原始统计见本机 `.tmp/coord/m5-0/{verified.json,scan_latency.log}`。

**pi、agy 补测**（M5-d，详见 §9）。pi 改写进程标题后，常规扫描不能依赖 argv 里的会话 ID。agy 可从调用进程持有的会话数据库文件名取得候选 ID，不读数据库。两家都须再核对本轮归属，未核实前保留进程和日志。

---

## 8. 性能纪律与预算

### 8.1 纪律（硬约束）

1. 主线程不做文件 I/O、git、SQLite，也不拉起进程；调用一次键盘编码不超过 100µs。
2. 不可见的会话只推进 VT 状态，不构建渲染帧；静止时 0 FPS。
3. 所有 PTY 流由单个 IO 线程负责；每个会话每轮最多读 64KB；渲染唤醒按前沿加 4ms 合并（空闲后立即唤醒，持续输出每 4ms 最多一次）。
4. 推给侧栏和顶栏的摘要合并到 ≤ 4Hz。
5. 回滚上限：每个会话 10,000 行**与** 10MB（Ghostty 应用的默认 `scrollback-limit`），先到先截（05 D-18）；200 列宽时约保留 5,500 行，窄窗口时由行数上限约束。引擎按页（约 400KB）淘汰，不是精确的行环。回滚只存在于主屏；claude、codex、agy 运行在备用屏，几乎不积累回滚。
6. 转录文件按 `(inode, offset)` 增量读取，遇到超长行时跳过大字段。
7. git 探测一律加 `--no-optional-locks`（否则会和 Agent 的提交争 `index.lock`），`git diff` 另加 `-c diff.autoRefreshIndex=false`（`--no-optional-locks` 不阻止它刷新索引），并设 `GIT_NO_LAZY_FETCH=1`、清掉继承的 `GIT_TRACE*`（部分克隆不联网取对象，跟踪日志不写文件）；按仓库冷却 3 秒，最多 2 个并发，2 秒超时，使用 utility QoS。**M3 不用 FSEvents**（05 D-23），改由事件触发：该项目下的会话一轮结束或退出、App 变为活跃、展开项目或打开改动列表、有会话运行中时每 30 秒；其余时候不采集。
8. 后台线程使用 utility QoS；整个 App 不用 WebView。
9. 顶栏的系统 CPU 与内存由核心在 `state` 线程上每 2 秒采样一次，只在主窗口可见时采（05 D-25）；倒计时按分钟刷新，只在顶栏有倒计时且窗口可见时运行（紧凑、最简和额度面板只需在可见记录到期时唤醒）。只有系统指标变化的快照，Swift 在后台回调里识别出来，主线程只更新右侧固定尺寸的指标视图，不重新布局顶栏、不重算左栏。M3-e 实测（空工作区、窗口可见）：整条顶栏随采样重新布局时 App 空闲 CPU 0.217%，拆开后 0.100%（不采样时 0.017%）。

### 8.2 预算【目标】

以下预算只算 App 与守护进程自身，不含各家 CLI 进程；硬件为 Apple Silicon。

| 场景 | 预算 |
| :-- | :-- |
| 15 个会话全部空闲，窗口静置 10 秒以上 | CPU < 0.3%，GPU 0，磁盘 0。M3-z2 实测（2026-12-06，工作区级：`state` 线程 + IO + 守护进程，15 个存活且空闲的会话）：窗口可见时核心与守护进程合计 0.0151%（`state` 线程每 2 秒的系统采样占绝大部分），加上 App 界面侧（M3-e 实测，空工作区、窗口可见）0.100%，约 0.12%；窗口隐藏时 0.0003%，`state` 线程没有定时唤醒；磁盘读写 0 字节 |
| 6 个会话流式输出，另有 1 个会话以 20MB/s 刷日志 | CPU < 40%（单核，App 与守护进程合计；原定 25%，M1 实测后校准）。M1-z 实测（PTY 还在 App 进程内）：24%~39%，随机器负载波动；IO 线程干活的时间里约 70% 是内核从 PTY 拷贝数据（`read`），VT 解析约 20%。M2-a2 经守护进程实测（2026-12-02）：机器较空闲时 38%（App 15% + 守护进程 23%），机器负载 3~4 时 47%~62%（App 18%~21%、守护进程 29%~33%），**超出预算**。每个字节比 M1 多过两次内核拷贝（PTY → 守护进程 → socket → App），每一小块输出都要唤醒两个进程。**M2-z 优化后**（2026-12-05：守护进程当轮发送、连续输出按会话合并最多 1ms 且空闲后的第一块立即发、`SO_SNDBUF` 128KiB、App 就地解码完整帧）5 轮中位数 35.6%、范围 34.2%~39.3%（机器负载 3~5），在预算内；守护进程每秒发送调用从约 1.3 万次降到约 1200 次。**M3-z2 工作区级复测**（2026-12-06，含 M3 在 `state` 线程上的转录增量读取、子调用扫描、git 摘要、系统采样；机器负载 3~5）：5 轮中位数 19.2%、范围 13.8%~32.5%（核心 5.2%、守护进程 14.0%，`state` 线程 0.3%），同轮 IO 层基准 30.6%；转录从落盘到进入快照 P50 约 1.0 秒、P95 约 2.0 秒；打开工作区时载入 30 个子代理转录（4.17MB）333ms |
| 15 个会话的总内存（phys_footprint，App 与守护进程合计） | **2026-12-05 主控按 M2 的进程拓扑重新校准**（可回退，05 D-20）：**稳态**（15 个 200 列会话回滚全部写满，1 个可见、14 个后台静止并完成空闲压缩）< 160MB，M2-z 实测 52.4MB；**全部同时活跃写满**的瞬时峰值 < 200MB，M2-z 实测 181.3MB，M3-z2 复测 52.8MB / 182.6MB。后台会话静止 2 秒后在 IO 线程上分步压缩回滚（每步 ≤ 0.1ms 量级，每会话约 1ms CPU），变为可见或有新输出即停止。以下为历史：原预算 < 160MB 指 15 个会话回滚全部写满的最坏情况、只算 App。M1-z2 实测 150.4MB（每会话约 9.9MB，含运行时基线 1.6MB）；不设字节上限时是 267MB。写满后持续输出 30 秒，增长 +0.08%。引擎的空闲压缩实测可再省 91%~94%（压满一个会话约 1ms CPU，单步 ≤ 0.2ms），暂不接入（04 推迟清单）。**M2 起守护进程也占内存**：M2-a3b（环 1MiB）实测 App 152.7MB + 守护进程 18.1MB = 170.8MB，超出；由 M2-z 处理（对不可见且静止的会话接入空闲压缩，或按 App 与守护进程合计重新校准） |
| 启动首帧（进程启动到第一个可见帧，经 `open` 即 LaunchServices 启动） | 比同一台机器上最小 AppKit 空窗口多出的部分 ≤ 30ms。M0 实测（M1 Pro，macOS 27.2）：最小空窗口 296~355ms，anyOne 311~335ms，绝对值低不到 250ms；安装或更新后的第一次启动要 1~1.5 秒（系统要校验新的二进制） |
| 切换到已驻留会话的首帧 | P95 < 4ms |
| 按键到回显上屏 | P95 < 8.3ms。M1-c1 实测核心侧一段（release，`cat` 回显，从按键 FFI 调用到收到 Dirty，每键前空闲 10ms）：P50 0.05~0.21ms、P95 0.08~1.6ms（三次测量，随机器负载波动）；加上 M1-b 的帧生成 P95 约 0.3ms，剩下的主要是显示器刷新（60Hz 下最多 16.7ms，ProMotion 120Hz 下最多 8.3ms），真实上屏延迟待用回环探针在前台实测 |
| VT 解析吞吐（单会话，真实 CLI 字节流，200×50，回滚 10,000 行，64KB 分块） | ≥ 150 MB/s，即一个会话 20MB/s 刷屏时解析不超过单核的 13%。S1 实测：四家混合 242 MB/s，按家分别为 190~490 MB/s（agy 最慢）；纯 ASCII 约 1.1 GB/s；键盘编码 P99 0.04µs。M1-a 复测（全部回调开启，脱敏夹具）：混合 249~263 MB/s，按家 228~466 MB/s；经真实 PTY 和 IO 线程的端到端吞吐为 70~91 MB/s（同一提交随机器负载波动）；10 个空闲会话时 IO 线程 CPU 为 0 |

**M3 浸泡**（2026-12-06，`scripts/soak.sh`，4 小时）：第 10 分钟到第 240 分钟合计 `phys_footprint` 增长 3.5%，稳态 29.5~34.7MB 波动、无上升趋势，守护进程稳定在 9.3MB。

**怎么测**：S2 录下四家真实的 PTY 字节流（`.tmp/fixtures/`，入库前要脱敏）作为回放夹具，由压测程序并发回放，并用按键回环探针测量延迟。改动渲染或 VT 时跑 60 秒基准；里程碑验收时跑 4 小时浸泡测试，记录 `phys_footprint`，稳态后增长率应 < 5%。

---

## 9. 各 CLI 接入事实（实测于 2026-11-30；CLI 升级后先复核本节）

| 项 | claude 2.1.330 | codex 0.172.0 | agy 1.5.20 |
| :-- | :-- | :-- | :-- |
| 可执行文件 | `~/.local/bin/claude` → `~/.local/share/claude/versions/<ver>` | nvm 下的 Node 脚本 → 包内 Rust 二进制，PATH 里需要 `node` | `~/.local/bin/agy`（Mach-O） |
| 启动时指定 ID | `--session-id <uuid>` | 无 | 无 |
| 恢复 | `--resume <id>`（跨 cwd 也能命中）；`--continue` | `codex resume <id>`、`codex fork` | `--resume` / `--conversation <id>`；`--continue` |
| 转录 | `~/.claude/projects/<cwd-slug>/<id>.jsonl`，实时追加 | `~/.codex/sessions/YYYY/MM/DD/rollout-<ts>-<id>.jsonl`；首行 `session_meta` 含 id 和 cwd；有 `task_started` / `task_complete` | `~/.gemini/antigravity-cli/brain/<id>/.system_generated/logs/transcript.jsonl`；按步记录，含 model 和 token |
| OSC 7501 | 内置；先探测（BEL 结尾），收不到应答就不上报；状态有 idle、working、done、blocked（permission、question）、error，退出时发 `clear`；error 要等一轮内的重试结束才发（实测约 3 分钟） | **不探测，直接上报**（ST 结尾）；实测到 idle、working、error；启动时会有一次 idle → working → idle | 内置，先探测（BEL 结尾）；`AGY_CLI_OSC7501=on/off`；启动时先报约 0.3 秒的 `blocked:auth`；实测到 idle、working、done、blocked（auth、permission） |
| 单会话设置 | `--settings <file-or-json>`：和用户设置按顶层键合并，传入的 statusLine 会整个替换用户原有的 | `-c key=value` 按次覆盖（`-c 'projects={…}'` 可以按次标记信任，不写 config.toml）；`hooks` 功能为 stable（事件名与 Claude 同类，含 `PermissionRequest`） | `--settings`："for this session only, never saved"，合并语义同 claude；`toolPermission` 可取 `always-proceed`、`request-review`、`strict` |
| 配额与费用 | statusLine 的输入含 `session_id`、`transcript_path`、`model`、`effort`、`cost.total_cost_usd`、`context_window.*`；**按 API 计费的登录方式下实测没有 `rate_limits`**；订阅登录下有（2026-12-05 复核，见本节末） | rollout 的 `token_count` 事件带 `rate_limits` 与累计 token（2026-12-05 复核，见本节末；primary 不一定是 5 小时窗口） | statusLine 含 `session_id`、`quota.gemini-5h` / `quota.gemini-weekly` 的 `remaining_fraction` 与 `reset_time`、`context_window.*`，还有邮箱和账号档位；它给的 `transcript_path` 指向不存在的 `~/.gemini/antigravity/brain/…`，不能用；支持 `stack_with_default` |
| 其他 | 一轮进行中收到 stdin EOF 时，会把这一轮跑完再退出；新目录首次运行有信任弹窗（会检查父目录），接受后会写 `~/.claude.json` | Node 包装脚本用 `execve` 替换成原生二进制；`--no-daemon`；`daemon_auto_start` 默认 true；按 `TERM_PROGRAM` 等识别终端，从 `osc9`、`osc777`、`bel` 中选通知方式，`notification_condition` 有 `unfocused`；有 `codex queue`。用户全局默认是 astra + danger-full-access + never，所以要显式传 `-m` | 信任弹窗按精确路径匹配（子目录也会弹），接受会写入 `settings.json` 的 `trustedWorkspaces`；`--mode plan` 只出计划、不直接作答；用户的 alias 自带 `--dangerously-skip-permissions` |

- **pi 1.7.0**：会话文件是 `~/.pi/agent/sessions/--<cwd-slug>--/<ISO 时间>_<id>.jsonl`（slug 保留 `.`，而 claude 会把 `.` 换成 `-`）；`--session-id <id>` 在当前目录下有这个 ID 就接着用，没有就新建，所以启动时就能确定 ID，恢复也用同一个参数；**内置 OSC 7501**，先探测（ST 结尾），实测到 idle、working、done，默认没有审批弹窗，blocked 只由扩展对话框触发（CHANGELOG），本次未实测；收到 SIGHUP 后退出码为 0，退出前发 `clear`（S2 的 pi1、pi2 录制）；启动时会跑一次 npm 检查；`-e <ext>` 按次加载扩展；`--no-extensions` 会关闭全局扩展（用户目录里有 Orca 装的 `orca-*.ts` 扩展）；没有系统沙盒。
- **2026-12-02 复核**（主控用 `--help` 实测，前后配置哈希不变）：claude 2.1.333、agy 1.5.21、pi 1.7.0、codex 0.172.0。模型与档位的参数：claude `--model`、`--effort low|medium|high|xhigh|max`；codex `-m`、`-c model_reasoning_effort="…"`；agy `--model`、`--effort`（同 claude 的五档，1.5.21 新增），`agy models` 列出的模型 ID 自带档位后缀（如 `gemini-4-neon-high`、`-xhigh`）；pi `--model <pattern[:thinking]>`、`--thinking off|minimal|low|medium|high|xhigh|max`。codex 的恢复子命令 `codex resume [选项] <id>` 自己接受 `-m`、`-c`、`--no-daemon` 等选项，所以恢复命令拼成 `codex resume <预设参数> <id>`。（M4-a 起改为 `codex resume <id> <预设参数>`，见下方 2026-12-11 复核。）
- **2026-12-05**：codex 升到 0.174.0（主控实测时被 codex 启动时的更新提示触发了 `npm install -g`，非有意升级）；`--help` 的 `--no-daemon` 仍为"Run without the shared background server"。工具进程的归属见 §4.3。
- **2026-12-05 复核（M3-0，只读，前后配置哈希不变）**：claude 2.1.337、codex 0.174.0、pi 1.7.0。
  - **claude 配额**：订阅登录下，statusLine 的 stdin 有 `rate_limits.five_hour` / `rate_limits.seven_day`，各含 `used_percentage` 与 `resets_at`（Unix 秒），会话**收到第一个回复之后**才出现；API key、Bedrock、Vertex 登录没有。依据：用户装的 claude-hud 0.15.4 正是读这两个字段（`src/stdin.ts`、`src/types.ts`），状态栏实际显示了 5 小时和每周用量。用户的 statusLine 是 `bash -c … bun …/claude-hud/…/src/index.ts`，带 `refreshInterval: 60`：注入时要把用户配置里的 `padding`、`refreshInterval` 一并带上，否则刷新频率和边距会变。
  - **codex 配额与 token**：rollout 里 `type: event_msg` 的 `token_count` 事件带 `info.total_token_usage`（`input_tokens`、`cached_input_tokens`、`output_tokens`、`reasoning_output_tokens`、`total_tokens`）和 `rate_limits`（`primary`、`secondary` 各含 `used_percent`、`window_minutes`、`resets_at`，另有 `plan_type`）。实测用户当前套餐的 `primary.window_minutes = 10080`（7 天）、`secondary` 为空，所以**按 `window_minutes` 归到 5 小时或 7 天窗口**，不能假定 primary 是 5 小时。
  - **token 来源**：claude 转录里助手消息的 `message.usage`（`input_tokens`、`cache_creation_input_tokens`、`cache_read_input_tokens`、`output_tokens`）与 `message.model`；pi 会话文件的 `usage`（`input`、`output`、`cacheRead`、`cacheWrite`、`reasoning`、`totalTokens`、`cost.total`）；agy 转录按步记录 model 和 token（S2）。
  - **一次性调用的写法**（`--help`）：`codex exec`（别名 `e`；`exec-server` 是另一个子命令）；claude、agy、pi 都是 `-p`/`--print`；pi 的入口 `~/.pi/agent/bin/pi` 是 sh 启动脚本，最终 exec 成 `node …/node_modules/.bin/pi`。
- **2026-12-05 转录用量实测（M3-c，只读本机转录，只看键名与数字；claude 2.1.337、codex 0.174.0、pi 1.8.0、agy 1.5.24）**：
  - **claude**：`assistant` 行的 `message.usage` 是**每次请求自身**的值；一次响应的每个内容块各写一行、每行重复整份 usage（6419 个多行响应里 `output_tokens` 全部一致），**按 `message.id` 只计一次**，直接累加会高估约 2.5 倍；`message.model == "<synthetic>"` 的错误行排除；模型逐行取（会话中途会切换）。`api-request` 行在请求开始时落盘，其 `id` 等于 assistant 行的 `requestRef`，用来算耗时。子代理写在 `<sid>/subagents/agent-*.jsonl`；`/compact` 与恢复都追加到同一文件；退出时才写的 `cost-state` 不能当实时来源。单行可达 1.2MB。
  - **codex**：`token_count.info.total_token_usage` 是累计值（`input_tokens` 已含缓存、`output_tokens` 已含推理），压缩后会紧跟一条 `last_token_usage` 全 0 的记录；0.174 起另有顶层 `token_usage_record`（单次响应，含 `model`）。模型取每轮的 `turn_context.payload.model`，`session_meta` 里没有模型。单行可达 8MB、单文件可达 126MB；约 7 天前的 rollout 会被原地压缩成 `.jsonl.zst`。
  - **pi**：assistant 消息的 `message.usage`（`input`、`output`、`cacheRead`、`cacheWrite`、`reasoning`、`cost.total`）每次响应一行，`output` 已含推理；`message.durationMs` 给出耗时；模型逐条取（会中途切换）。
  - **agy**：只有 `PLANNER_RESPONSE` 步带 `input_tokens`、`cache_read_tokens`、`output_tokens` 与 `model`（带档位后缀，会中途交替）；`created_at` 只到秒；`status == ERROR` 的步可能带异常的 `output_tokens = 262144`，要排除；`chunks/` 下是跨行切开的分片，不能解析。
  - 四家算出的都是端到端速度（含首 token 延迟），短输出会被显著低估。未验证：codex 恢复已压缩成 `.zst` 的旧会话时的行为；agy 会话进行中是否原地重写转录。
- **2026-12-06 补充（M3-c 审查时主控实测，只看 ID 与行长）**：claude 同一 `message.id` 的多行总是连续出现（89 个主转录、32 个子代理转录里交错为 0），所以跨重启只需记住最后一个 ID；各家**带用量的行**最长：claude assistant 行 173KB、pi assistant 行 165KB、codex 用量相关行 8.3KB、agy `PLANNER_RESPONSE` 行 37KB，超过 1MiB 的只有不带用量的工具结果、图片等行；codex 0.174 的 rollout 每行多了 `ordinal` 字段。
- **2026-12-06 tap 串联实测（M3-d 合入后，`main` f795633）**：`anyone tap <claude|agy> --home <临时目录>` 喂与 statusLine 输入同结构的合成 JSON（含邮箱字段），与直接用 `/bin/sh -c` 运行用户配置的命令对比：claude-hud 输出 364 字节、agy-hud 输出 350 字节，都**逐字节一致**，退出码 0。投递文件 0600、目录 0700，只含白名单字段（无邮箱、转录路径、cwd）；agy 的 `model` 对象取到 `id` 与 `model.effort`。前后四家 CLI 配置哈希不变。未验证：真实会话里 claude 订阅配额在首个回复后出现、agy 真实输入的字段形状。
- **2026-12-11 复核（M4-a，隔离的 `HOME` 下跑 `--help` 与参数解析探针，前后配置哈希不变）**：claude 2.1.345、codex 0.177.0、agy 1.5.28、pi 1.9.0。codex 0.177 的帮助把 `-c, --config` 标为 "Deprecated. Override a legacy configuration key"，但没有专门设思考档位的参数，`-c model_reasoning_effort="…"` 仍然生效，暂不改；以后出现专门参数再换。codex 的恢复命令改为 `codex resume <id> <预设参数>`：`resume` 的用法是 `[OPTIONS] [SESSION_ID] [PROMPT]`，ID 放在最后时，预设里的提示词或多值的 `--image` 会把 ID 吞掉；主控实测 ID 之后的选项仍按选项解析（未知选项会被 clap 拒绝，而不是并入提示词）。agy 的参数是 Go 风格，`-conversation`、`--conversation`、`--r`、`-r` 等价。各家的身份、远程与目录参数清单见 §4.2。
- **2026-12-12 复核（M5-0）** 使用独立 HOME 和厂商目录，逐次配置哈希一致。本机 `.tmp/coord/m5-0/` 留有事件结构 `event-shapes.json`、协议记录 `*.osc.json` 和进程组快照 `*.groups`。
  - **codex 0.177.0** 的 `exec` 在 stderr 头写会话 ID，`--json` 的首事件为 `thread.started`。rollout 以 `task_started` 到 `task_complete` 的同一 `turn_id` 为一轮。`event_msg.item_completed` 的 `item.type` 实测有 `UserMessage`、`CommandExecution`（含状态和退出码）、`AgentMessage`。6/6 本轮任务与最终回复核对一致。本轮 token 取同一 `turn_id` 最后一条 `token_usage_record` 的 `payload.turn_token_usage.total_tokens`，含命中缓存的输入。工具样本两次响应合计 34,395，最后一次只有 17,238。`thread_token_usage` 跨轮累计。禁用持久化用 `--ephemeral`。
  - **claude 2.1.345** 在 `-p --restricted` 下，`--session-id`、`--resume` 和 JSON 输出的 `session_id` 与对应文件名一致。5 次均能沿 `parentUuid` 从回复回溯到本次 `user.uuid`，中间可能隔着附件记录。禁用持久化用 `--no-session-persistence`。交互模式的 `!` 本地命令及输出会写成无 `origin` 的 `user` 记录，以 `<bash-input>`、`<bash-stdout>` 或 `<bash-stderr>` 开头，提取首问时跳过。样本结构见本机 `.tmp/coord/m5-b/claude-bash-shape.json`。
  - **shell 前台探测**沿用 S2 PTY 宿主，运行 `zsh -f -i`。同一 TTY 上，后台 sleep 也读到前台 TPGID，管道中两个进程同时满足 PGID = TPGID。识别须核对会话根、设备、前台组、祖先和交互形态。以上两家交互 CLI 都取得前台组，退出后归还。Codex 直接报 `idle → working → done`（两轮，第二次输入时先回 `idle`），`/exit` 报 `clear`。Claude 先探测，收到应答后报 `working → done`，SIGHUP 时发 `clear`。两家的 `clear` 都不带 app。同一 shell 下分别跑 `exec` 和 `-p` 都取得前台组，均未发 7501。
- **2026-12-12 订阅额度复核**。Codex 0.177.0 确有只上报 10080 分钟窗口的情况。agy 1.5.28 启动后可从 [statusLine](https://antigravity.google/docs/cli/statusline/) 收到 `gemini-5h`、`gemini-weekly`、`3p-5h` 和 `3p-weekly` 的 `remaining_fraction`，样本中第三方组缺 `reset_time`。[手动 /usage](https://antigravity.google/docs/cli/commands/usage/) 会联网。取证见本机 `.tmp/coord/quota/README.md`。
- **2026-12-12 补测（M5-d）** 在隔离目录运行 `-p`，两家各含同目录四并发和同一文件三轮，配置哈希逐次一致。证据见本机 `.tmp/coord/m5-d-evidence/{pi,agy}-proof.json`。
  - **pi 1.9.0** 写入的 9 次均能沿 `parentId` 从回复回溯本轮输入。228 次采样未见转录 fd，启动后约 0.2 秒的采样只见进程标题 `pi`。另 2 次 `--no-session` 均无转录，其中 `--mode json` 仍在首条 `session` 事件给出 ID 和 cwd。
  - **agy 1.5.28** 的 7 次调用均在运行期间持有对应 `conversations/<id>.db`，首次观测为启动后 3.67～4.28 秒。4 次 JSON 结果与 1 次流式初始化中的 ID 均匹配。转录没有 cwd，续跑样本保留原前缀。按 `step_index` 核对 `USER_INPUT` 和 `PLANNER_RESPONSE`，7/7 匹配。输入只取 `USER_REQUEST`，排除同一条中的 `ADDITIONAL_METADATA`。
- **2026-12-13 启动选项**。建议仅供快捷选择，不探测账号权限。Claude 2.1.345 用 [模型别名](https://code.claude.com/docs/en/model-config)。agy 1.5.30 的 Neon、Carbon、Hydrogen 使用[带档位的模型 ID](https://antigravity.google/docs/cli/headless/)。在设置或启动器中切档都只改该 ID，旧预设未编辑时照原样启动。pi 1.10.0 的 `--help` 和内置 openai-codex 目录仍有 `--thinking`、Sol 和 Astra。隔离复核见本机 `.tmp/coord/launch/`、`.tmp/coord/visual/agy-recheck.*`。
- **终端能力探测**（S2，M1 要应答的查询）：四家启动时会发 XTVERSION（`CSI > q`）、DA1、kitty 查询（`CSI ? u`）、DECRQM（2026、2027、1016、1007）、`CSI 16t`、DSR（`CSI 6 n`），以及 OSC 10/11（pi 还会逐个查 OSC 4 调色板）；用到的模式有 1049、2004、2026、1004、2031，以及鼠标 1000/1002/1003/1006。
- **print / exec 模式**：`claude -p`、`codex exec`、`agy -p`、`pi -p` 都不会往控制终端写 7501（S2）。agy 的 `-p` 会把紧跟它的下一个参数当成 prompt，所以 `--model` 要写在 `-p` 前面。
- **kimi 2.0.2**（以后再接）：据 Carbon 的 strings 核查，没有 OSC 7501（主控未复核）；有 `kimi session list --json`。
- **git**：同一个分支不能被两个 worktree 同时检出；codex 在 `workspace-write` 沙盒下，在 linked worktree 里执行 `git add` 会失败（写不了主仓库的 `.git`）。
- **环境**：在 `env -i` 和 launchd 环境下，`zsh -lc` 耗时 1.6~2.5 秒，`zsh -ilc` 耗时 4.0~4.4 秒；实测机器上两者都能解析出全部 CLI（S4，前提条件见 §4.3）。

---

## 10. 安全与边界

- 不写 `~/.claude`、`~/.codex`、`~/.gemini`、`~/.pi` 和用户仓库。读取是允许的，例如为了串联 statusLine 而读取用户设置。
- 守护进程的 socket 权限为 0600（`run/` 目录 0700，不靠修改 `umask`），并用 `getpeereid` 校验连接方与自己是同一个 uid；日志和错误信息里不出现环境变量的值和输入内容。
- 任何令牌和密钥都不放进子进程的 argv。
- 不为了应答 Agent 的提示而合成按键。以后做"空闲时排队消息"时，只在 OSC 7501 报告 Ready 时，用 bracketed paste 投递。
- OSC 52：允许程序写剪贴板，拒绝读剪贴板。
- 不复制 GPL、AGPL 或闭源代码（cmux、Zed 的 terminal、Alacritty 主程序、Otty），只学习思路（[调研](research/terminal-landscape.md)）。
