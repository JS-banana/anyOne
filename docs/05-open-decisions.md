# 决策台账（v1.0）

本文集中记录**已锁定的决策**、**待你确认的事项**和确认结果。已锁定的决策要改，必须同时修订对应的 ADR 或 03。

---

## 〇、2026-11-30 确认结果

用户已确认执行计划（[04](04-roadmap.md)）。Q-01~Q-04 由用户授权主控按推荐默认值定案；Q-05~Q-09 由用户逐项同意。当前没有待确认的事项（Q-02 已于 2026-12-05 复核）。新的问题出现时，在这里追加。

| 编号 | 问题 | 结论 | 影响阶段 |
| :-- | :-- | :-- | :-- |
| Q-01 | 首次运行预置的启动预设 | 按你的手册预置：codex 用 `-m gpt-6.2-sol` + `high`；agy 用 `gemini-4-neon-high` + `--dangerously-skip-permissions`；pi 用 `--model openai-codex/gpt-6.2-sol --thinking high`；claude 不加参数。都可以在 App 里修改 | M2 |
| Q-02 | codex 预设是否默认加 `--no-daemon` | **已复核（2026-12-05，主控实测 codex-cli 0.174.0）：保留 `--no-daemon`。** 带不带它，工具进程都是 codex 根进程的直接子进程，归属没有差别；加上它，每个会话不和用户别处的 codex 共用后台服务，关闭语义只涉及本会话。同时实测发现：codex 的工具进程**自成进程组、没有控制终端**，对根进程组发 SIGHUP 或 SIGTERM 后 codex 退出、工具进程树存活成孤儿 → 新增 M2-a4（关闭时一并结束后代领头的进程组），见 03 §4.3 | M2 |
| Q-03 | 订阅账号要不要显示"API 等价费用" | 先只显示 token 和配额；claude 原生给出 `total_cost_usd` 时直接显示。等价费用以后按需再加 | M3 |
| Q-04 | 为拿配额而注入 statusLine | 采用串联方式，你自己的状态栏输出保持不变。如果 S2 证实做不到，就退回只读转录文件和 rollout。S2 证实注入会整体替换原有的 statusLine，所以串联是硬性要求；另外，claude 在按 API 计费的登录方式下，statusLine 输入里没有 `rate_limits` | M3 |
| Q-05 | `pi` 是否提前到 M2 | **提前**，作为一等会话类型 | M2 |
| Q-06 | 提交与合入方式 | 在 GitHub 建同名公开仓库，**通过 PR 维护和合入**（见 D-14） | 全程 |
| Q-07 | 是否允许 `brew install zig` | 同意（S1 选定 libghostty-vt 时才安装）。已安装 0.17.1 | S1 |
| Q-08 | S1 吞吐没达到原标准（100MB < 250ms），VT 引擎怎么定 | **定案 libghostty-vt**（用户 2026-11-30 选择）。真实 CLI 流实测 242 MB/s，按 03 §8.2 换算，20MB/s 刷屏只占单核约 10.5%；标准改为 ≥ 150 MB/s，M1 做多会话压测时复核 | S1/M1 |
| Q-09 | 先做开工前验证 S3，还是先把壳跑起来 | **先做 M0 的壳**（用户 2026-11-30 选择）。S3 拆开：截图粘贴的路由方式由主控用 S2 的工具实测（S3a）；中文输入法并入 M1-c，在真实终端视图上验收 | M0/M1 |

---

## 一、已锁定的决策

| 编号 | 决策 | 依据 |
| :-- | :-- | :-- |
| **D-01** | 产品名 **anyOne**；可执行文件为 `anyOne.app`、守护进程 `anyoned`、以后的命令行工具 `anyone`；运行态目录 `~/.anyone/` | 沿用原 D-01 |
| **D-02** | 产品定位为**原生多 Agent 终端宿主**：主区直接运行各家 CLI 的原生 TUI；**只托管，不编排**（没有派发原语、代理 I/O、审批拦截或交付闸门） | [ADR-0005](adr/0005-native-terminal-host-and-cli-native-delegation.md) |
| **D-03** | **Agent 之间的调用由各家 CLI 用命令行完成**（`codex exec`、`agy -p` 等）；产品只观察，不干预；不管各 Agent 自己的子代理 | [ADR-0005](adr/0005-native-terminal-host-and-cli-native-delegation.md)、[03 §7](03-architecture-spec.md) |
| **D-04** | **不写任何 CLI 配置文件**，也不在用户仓库留下文件；接入只通过启动参数、环境变量、终端协议应答和只读读取。用户平时的用法（模型、档位、额外参数）存成 anyOne 自己的启动预设 | 沿用原 D-07 的精神；[03 §4.2、§10](03-architecture-spec.md) |
| **D-05** | 技术栈：**Swift（AppKit）外壳 + Rust 核心 + 自写 Metal 渲染**，不用 Tauri 或 WebView；先只做 macOS（Apple Silicon） | [ADR-0006](adr/0006-swift-shell-rust-core-and-pty-host.md) |
| **D-06** | VT 引擎**定案 `libghostty-vt` 1.0.2**（S1，2026-11-30，见 Q-08）：M0 起使用官方 xcframework 静态库，固定版本和 sha256，源码构建作为复核手段；不 fork，VT 调用收在核心的 `vt` 模块里。`alacritty_terminal` 只在 M1 遇到阻断性问题时再评估 | [ADR-0006](adr/0006-swift-shell-rust-core-and-pty-host.md)、[03 §2.2](03-architecture-spec.md) |
| **D-07** | FFI 只用 **cbindgen 生成的 C ABI**；渲染时由 Rust 直接写共享 `MTLBuffer` | [03 §2.3、§3.2](03-architecture-spec.md) |
| **D-08** | **薄 PTY 守护进程 `anyoned`** 只持有 PTY 和字节环，App 重启时 Agent 不中断；M1 先在进程内运行，M2 迁入守护进程 | [03 §1](03-architecture-spec.md) |
| **D-09** | 状态主通道是 **OSC 7501**（三家内置）加进程退出；转录文件和单会话注入只作补充；**不做屏幕正则** | [03 §5](03-architecture-spec.md) |
| **D-10** | 存储用 SQLite（`~/.anyone/anyone.db`，WAL 模式）；对话正文以各家转录文件为准，anyOne 只存索引 | [03 §6.3](03-architecture-spec.md) |
| **D-11** | **核心优先**：按 S1~S4 → M0 → M1 → M2（自举）→ M3 推进；体验类功能进推迟清单 | [04](04-roadmap.md) |
| **D-12** | **学习思路，不抄代码**：GPL、AGPL 和闭源代码（cmux、Zed 的 terminal、Alacritty 主程序、Otty）不复制 | [调研](research/terminal-landscape.md) |
| **D-13** | 研发分工：Claude Code 主控（规划、写派活单、验收、实测，不写产品代码）；**pi（`openai-codex/gpt-6.2-sol`）开发**（2026-11-30 起，用户的 Codex 订阅到期）；agy Neon 做独立审查，Carbon 做方案咨询 | [AGENTS.md §5](../AGENTS.md) |
| **D-14** | 代码托管：GitHub 公开仓库 `anyOne`，MIT 许可。`main` 只通过 PR 合入（仓库规则禁止直接推送）。推送、开 PR、合并都由主控执行，开发 Agent 不推送 | [AGENTS.md §5](../AGENTS.md)、[CONTRIBUTING §3](../CONTRIBUTING.md) |
| **D-15** | macOS 外壳用 **SwiftPM 包 + 打包脚本**，不用 Xcode 工程；统一入口 `scripts/check.sh`。主控 2026-11-30 定（可回退） | [03 §2.1](03-architecture-spec.md) |
| **D-16** | 终端效果（7501、查询应答、标题、通知、BEL、OSC 52、同步输出）**全部走 libghostty-vt 1.0.2 的回调**，不自写字节预扫描；03 原来的 `osc` 模块取消。Kitty 图形协议在渲染器支持前关闭。主控 2026-12-01 定（可回退：引擎回调不够用时再加预扫描） | [03 §2.2](03-architecture-spec.md)；实测：S2 四家 20 段录制回放与录制时间线逐条一致 |
| **D-17** | **Option 键默认当 Alt 用**（Option-as-Alt = true）：claude 用 ⌥+Enter 换行，Agent CLI 的快捷键也依赖 Alt；代价是 ⌥ 组合键输入特殊字符（如 ©、´）会失效。启动预设可以改为只用左 Option、只用右 Option 或关闭（M2）。主控 2026-12-01 定（可回退） | [03 §3.1](03-architecture-spec.md) |
| **D-18** | **终端回滚上限：每个会话 10,000 行与 10MB 先到先截**（10MB 是 Ghostty 应用的默认 `scrollback-limit`），200 列宽时约 5,500 行。用户 2026-12-01：可往上翻的历史不需要很多，以性能为主。只影响终端里往上翻能看到的输出；各家 CLI 的对话历史（转录文件）不受影响。实测 15 个会话写满时 267MB 降到 150.4MB | [03 §8.1、§8.2](03-architecture-spec.md)；M1-z、M1-z2 |
| **D-19** | **守护进程每个会话的原始输出环从 4MiB 缩到 1MiB**（M2-a3b 落地）。M2-a2 实测 15 个会话写满时 App 151MB + 守护进程 65MB = 216MB，超出 03 §8.2 的 160MB。环只在重连时用来回放：备用屏的 TUI（claude、codex、agy）靠模式恢复字节加整屏重绘还原，环的大小几乎不影响；主屏程序（shell、pi）重连后能往上翻的历史就是环里的内容，1MiB 仍有数千行。背压阈值仍是 512KiB。主控 2026-12-02 定（可回退：改一个常量）。M2-a3b 已落地（PR #27）：合计 170.8MB（App 152.7 + 守护进程 18.1），挂接写满的环 P50 从 19.2ms 降到 5.4ms | [03 §1](03-architecture-spec.md)；M2-a2、M2-a3b |
| **D-20** | **内存预算按 App 与守护进程合计重新校准，分稳态与瞬时峰值**：稳态（15 个会话写满、1 个可见 + 14 个后台静止并压缩）< 160MB；全部同时活跃写满的瞬时峰值 < 200MB。原 160MB 是 M1 只有 App 进程、且假设全部活跃时定的；M2 起多了守护进程，后台会话静止 2 秒后空闲压缩。M2-z 实测稳态 52.4MB、峰值 181.3MB。主控 2026-12-05 定（可回退：调回单一 160MB 时需要继续压低活跃占用） | [03 §8.2](03-architecture-spec.md)；M2-z |
| **D-21** | **守护进程随 App 更新**：握手的 `daemon_version` 带上可执行文件身份（协议号仍是 1，`hello` 帧布局不变）。不一致且没有存活会话时自动替换；有存活会话时只提示，**由用户确认后重启**（会结束运行中的 Agent，会话转休眠、点开时按原对话恢复），不自动杀会话，也不做会话热迁移（把 PTY fd 交给新守护进程，代价大，等真正需要不中断升级时再评估）。原因：每次修了守护进程都要手动 `pkill -9 -x anyoned`，而 `kill -9` 还会跳过关闭序列，留下 codex 那类自成进程组的工具进程。主控 2026-12-05 定（用户授权主控自主决定；可回退：去掉提示，只保留 0 会话时的自动替换） | [03 §1](03-architecture-spec.md)；M3-u |
| **D-22** | **token 与速度的口径**：会话的 token 按“不含缓存的输入、缓存读、缓存写、输出（含推理）、推理”五项分别累计，是该会话所有转录文件之和（claude 计入子代理文件）；顶栏显示哪一项或哪几项之和留到 M3-e 定，核心全部提供。上下文大小取最近一次响应的输入合计。输出速度取最近 5 次输出 ≥ 200 tokens 的响应的平均（端到端，含首 token 延迟），不入库。费用不从转录算（claude 的费用来自 statusLine，见 M3-d）。主控 2026-12-05 定（可回退：口径都在核心的纯函数里） | [03 §6.3、§9](03-architecture-spec.md)；M3-c |
| **D-23** | **git 摘要不用 FSEvents，改由事件触发**：一轮结束或退出、App 变为活跃、展开项目或打开改动列表、有会话运行中时每 30 秒（按仓库冷却 3 秒、最多 2 个并发、2 秒超时）。原因：改动几乎都由 Agent 在一轮里做出，一轮结束就是最该刷新的时刻；FSEvents 要处理 `node_modules`、`target` 这类大目录的事件风暴和忽略规则，复杂度高。代价：用户在外部编辑器里改文件后，要等回到 anyOne（App 变为活跃）才刷新。主控 2026-12-06 定（可回退：确有需要时再加 FSEvents） | [03 §8.1](03-architecture-spec.md)；M3-f |
| **D-24** | **`anyone tap` 用投递文件交数据**：写 `<ANYONE_HOME>/run/tap/<会话 UUID>.json`（白名单字段、原子替换、0600），核心在转录读取的节奏上读取；不新开 socket、不新增常驻线程，tap 失败也不影响用户自己的状态栏。用户的 statusLine 在每次调用时按 CLI 的配置优先级重新解析（改了配置立即生效），用 `/bin/sh -c` 运行。配额按 `(Agent, 厂商数据目录)` 区分账号，只有更新的观测才覆盖；codex 的配额按 `window_minutes` 归到 5 小时或 7 天，其他窗口忽略。费用：claude 用 statusLine 报告的值（口径是这次运行），pi 从转录累加，codex、agy 没有来源。主控 2026-12-06 定（可回退：数据通道只在 tap 与核心两端） | [03 §5.2](03-architecture-spec.md)；M3-d |
| **D-25** | **顶栏遥测的显示口径**：token 显示会话累计的“不含缓存的输入 + 缓存读 + 缓存写 + 输出”（推理已含在输出里），与 ccusage 等工具的惯例一致，悬停给出五项明细与上下文大小。5h/7d 用量取与当前会话同一 Agent、同一账号（厂商数据目录）的观测；当前时间已过 `resets_at` 时显示“—”，不显示上一窗口的旧值。费用与速度没有来源时整段不显示。系统 CPU 与内存由核心采样（内存与“活动监视器”的“已使用内存”同口径），每 2 秒一次，**只在主窗口可见时采**，只有这些数字变化时左栏与终端不重绘。主控 2026-12-06 定（可回退：口径都在顶栏的取值函数里） | [03 §8.1](03-architecture-spec.md)；M3-e |
| **D-26** | **守护进程由 LaunchServices 以后台辅助 App 启动**：打包为 `Contents/Helpers/anyoned.app`（`LSBackgroundOnly`），核心经 `/usr/bin/open -g -j -n` 启动，不再作为 App 的子进程。原因：用户试用中从 Dock 退出 App 后指示灯不灭，强制退出连带结束了守护进程与全部 Agent；实测表明只要 App 拉起的进程存活，LaunchServices 就把 App 视为仍在运行。不注册登录项或 LaunchAgent（不需要用户在系统设置里批准，也不随登录启动）。`anyone` 命令行工具同放 `Contents/Helpers/`（与主程序 `anyOne` 在大小写不敏感的卷上不能同在 `Contents/MacOS/`）。主控 2026-12-06 定（可回退：改回直接 `posix_spawn` 只涉及核心的拉起函数与打包脚本） | [03 §1](03-architecture-spec.md)；M3-v |

---

## 二、已废止

v0.6 方案（协议化控制面、Bun Daemon、Tauri 外壳、8 个编排原语、Daemon 代理 I/O、审查轮次闸门）的决策 D-01~D-17 与待确认事项 Q-01~Q-16 **全部废止**。其中"产品命名"和"不污染用户配置"两条，以新的 D-01 和 D-04 保留下来。原文可从 git 历史和 `.tmp/archive/control-plane-v0.6-20261130.tar.gz` 查阅。
