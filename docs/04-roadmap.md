# 研发路线图与验收标准（v1.0）

原则：**先把核心打通，再打磨体验**。每个阶段都要通过真实验收才进入下一阶段。架构细节以 [03](03-architecture-spec.md) 为准。

> **当前进度（2026-11-30）**：方向和技术栈已定（[ADR-0005](adr/0005-native-terminal-host-and-cli-native-delegation.md)、[ADR-0006](adr/0006-swift-shell-rust-core-and-pty-host.md)）。旧方案（v0.6 协议控制面）的文档和 Phase 0 代码已清理，备份在 `.tmp/archive/control-plane-v0.6-20261130.tar.gz`。下面的执行计划**已于 2026-11-30 经用户确认**。S1、S2、S4 已于当天完成，结论写回了 03（摘要见下面的"开工前验证"）；随后用户确认调整顺序：**先做 M0 的壳**，S3 拆开处理（见 05 Q-09）。M0 已于 2026-12-01 合入（PR #5），下一步是 M1-a。

---

## 执行计划（2026-11-30 用户确认）

### 分工与派活单

开发统一走 pi（`openai-codex/*`），审查走 agy Neon，命令和约束见 [AGENTS.md §5](../AGENTS.md)。只有一个开发账号，所以派活单串行执行。主控自己做的实测可以和派活单并行。

| 序号 | 单号 | 内容 | 执行者 | 模型 · 档位 | 审查与验收 |
| :-- | :-- | :-- | :-- | :-- | :-- |
| 1 | **S1** ✅ | VT 引擎与构建链 spike | pi | sol · xhigh | 主控 |
| 1′ | **S2** ✅ | 实测四家 CLI 的信号与身份（与 S1 并行） | 主控 | — | — |
| 1″ | **S4** ✅ | 实测冷启动与环境水合（与 S1 并行） | 主控 | — | — |
| 2 | **M0** ✅ | 工程骨架：能从 Finder 打开的空壳 | pi | sol · high | 主控（看界面截图） |
| 2′ | **S3a** ✅ | 实测截图粘贴在各家 CLI 里的路由方式（与 M0 并行；结论见 03 §3.1） | 主控 | — | — |
| — | ~~S3~~ | 拆开：截图粘贴改为主控实测（S3a）；中文输入法并入 M1-c，在真实终端视图上验收 | — | — | — |
| 4 | **M1-a** | 核心：`vt`（含引擎回调）、`pty`（进程内）、`io`、FFI | pi | sol · xhigh | 主控 + Neon 代码审查 |
| 5 | **M1-b** | Metal 渲染器 + 离屏渲染入口 | pi | sol · xhigh | 主控看 PNG + Neon 对照原型图 |
| 6 | **M1-c** | 输入：键盘、输入法、粘贴、拖拽、选择、滚动、鼠标 | pi | sol · high | 主控；**用户试用** |
| 7 | **M2-a** | `anyoned` 守护进程 + 热重连 | pi | sol · xhigh | 主控 + Neon 代码审查 |
| 8 | **M2-b** | 会话、项目、预设、存储、启动、身份、状态机、通知、防休眠 | pi | sol · high | 主控 |
| 9 | **M2-c** | 左栏和顶栏界面 | pi | sol · high | 主控 + Neon 设计审查；**用户验收自举** |
| — | M3 | M2 完成后再拆单 | — | — | — |

- 机械的小改动（文档同步、改名、小修）改用 `gpt-6.1-terra` · `high`；派活单写得不清楚时，宁可拆小，也不靠调高思考档位来弥补。
- 每张单的生命周期：
  1. 主控写派活单并冒烟测试；
  2. pi 在 `../anyOne-wt/<wo>` 里实现，并在本地提交；
  3. 主控核查（验证命令、diff 范围、主检出是否干净、CLI 配置文件哈希）；
  4. 需要时让 Neon 审查，最多 2 轮；
  5. 主控推送 `wo/<wo>` 分支并开 PR，正文写明目标、验证结果和审查结论；确认无误后用 merge commit 合并，并删除远端分支；
  6. 同步本地 `main`，清理 worktree。
- spike（S1）的代码不合入 `main`，结论由主控写回 03 和本文。分支保留到 M1 结束，作为参考。
- S2 录下的字节流夹具先放在 `.tmp/fixtures/`（不入库），等 M0 建立后由 M1-a 引入测试。**夹具入库前要脱敏**，去掉账号、邮箱和本机路径。

### 前置条件

- S1 需要 Zig：已按用户同意执行 `brew install zig`（0.17.1，libghostty-vt 1.0.x 要求 0.17.x）。S1 证实官方 xcframework 可以直接用，M0 起日常构建不需要 Zig。cbindgen 作为 Rust 的构建依赖引入，不需要全局安装。
- 用户的 Codex 订阅已到期，S2 对 codex 的实测可能只能看到启动阶段的行为（探测、登录提示）；pi 一并实测。

---

## 开工前验证（spike，合计约 2 天）

验证代码放在临时目录，不进主干；结论和证据回写到 03 §9 或本文。

| 编号 | 验证内容 | 通过标准 |
| :-- | :-- | :-- |
| **S1** VT 引擎与构建链（≤ 1 天） | 在 Rust 里静态链接 `libghostty-vt` 1.0（Zig 构建或预编译库），跑通字节喂入、网格读取、CJK 宽字符、渲染状态脏区，以及键盘编码器对 `Shift+Enter`、`⌥+Enter`、`Esc`、`Ctrl+O`、方向键、bracketed paste 的输出 | `cargo test` 通过；真实 CLI 流解析 ≥ 150 MB/s（原标准是 100MB < 250ms，实测没达到；2026-11-30 用户确认按 03 §8.2 的 CPU 预算重定，见 05 Q-08）；编码结果与预期一致。**构建链受阻超过 4 小时，就改用 `alacritty_terminal` + 自写键盘编码器**，并记录原因 |
| **S2** CLI 信号与身份（≤ 0.5 天） | 在临时目录分别运行交互式 `claude`、`codex`、`agy`、`pi`：① 应答 OSC 7501 探测后收到的完整状态帧，codex 是否先探测，各状态下的帧格式；② Agent 在 Bash 里发起的 `-p` / `exec` 调用会不会往父 TTY 发 7501；③ `claude --settings`、`agy --settings` 注入 statusLine 时，stdin JSON 的字段，以及与用户已有 statusLine 的合并行为；④ codex 默认模式与 `--no-daemon` 下的进程树归属，以及 `TERM_PROGRAM` 对通知方式的影响；⑤ 用 `proc_pidinfo` 反查 codex 和 agy 打开的转录文件；⑥ 各家的恢复命令能否跨进程重启接续 | 录下各家真实的 PTY 字节流和转录样本，作为后续测试夹具；实测前后对 `~/.claude`、`~/.codex`、`~/.gemini`、`~/.pi` 做目录哈希比对，**确认零改动**；结论写回 03 §5、§6、§9 |
| **S3** AppKit 输入与粘贴（≤ 0.5 天） | 写一个最小的 `NSTextInputClient` + `CAMetalLayer` 视图，验证中文拼音输入的预编辑和候选窗位置；验证截图后在三家 CLI 里粘贴图片的方式 | 中文输入不吞字，候选框紧贴光标；三家都能识别出粘贴的图片 |
| **S4** 冷启动与环境水合（≤ 0.25 天） | 在 launchd 空环境下启动：先读缓存秒开，再在后台用 `$SHELL -lc 'env -0'` 刷新 | 首屏 < 200ms；能解析出 nvm 下的 `codex` 和 `~/.local/bin` 下的 CLI；环境里没有 `OTTY_*` 或 `WEZTERM_VERSION` 残留 |

**结论（2026-11-30）**：

- **S1**（分支 `wo/s1-vt`，代码不合入 `main`，保留到 M1 结束；报告在该分支的 `spikes/s1-vt/REPORT.md`）：定案 `libghostty-vt` 1.0.2。
  - 构建：官方 xcframework 构建 2.4 秒、不需要 Zig；源码构建 128 秒，作为复核手段保留。Rust `staticlib` 能被 Xcode Clang 直接链接；
  - 功能：18 项功能测试通过，键盘编码 P99 0.04µs；
  - 吞吐：真实流 242 MB/s，没达到原标准，按预算重定。

  细节写入 03 §2.2、§3.1、§3.2、§8。
- **S2**：
  - 四家都内置 OSC 7501，codex 不探测、直接上报；
  - 防串台成立；
  - `--settings` 注入的 statusLine 会整体替换用户原有的；
  - codex 和 agy 能从打开的文件反查到 ID；
  - 四家都能跨进程恢复；
  - CLI 配置零改动。

  细节写入 03 §5、§6、§9。codex 的工具进程归属、通知方式，以及回合级恢复，因订阅过期**未能实测**。夹具在 `.tmp/fixtures/s2-20261130/`，含个人信息，未脱敏。
- **S4**：launchd 环境下 `-lc` 水合耗时 1.6~2.4 秒，读缓存不到 1ms。别家终端和外层 Agent 的标记会经由登录 shell 传下去，要剥离。nvm 在一般用户那里需要 `-ilc` 兜底。细节写入 03 §4.3。

---

## M0：工程骨架（约 2 天）

- libghostty-vt 获取脚本：沿用 S1 的 B 链（官方 xcframework 静态库，固定版本和 sha256），参考 `wo/s1-vt` 分支的 `spikes/s1-vt/scripts/fetch-ghostty-vt.sh`；CI 缓存这个产物。
- Cargo workspace（M0 只建 `crates/anyone-core`，`anyoned` 在 M2 建）+ macOS 外壳（`apps/macos`，SwiftPM 包加 `scripts/bundle-app.sh` 打包，D-15）；由脚本先编译 Rust 静态库，用 cbindgen 生成头文件，再构建 Swift。
- 核心链接 libghostty-vt，提供一个自检，证明 Zig 构建的 C 库、Rust 静态库和 Swift App 三者链接打通。
- 环境水合与缓存（03 §4.3）、CLI 识别；`ANYONE_HOME` 测试隔离。SQLite 推迟到 M2-b 建表时再做。
- 窗口骨架：左栏、主区、顶栏按原型图占位，主区显示识别到的 CLI。界面截图入口 `--snapshot-ui --out x.png` 供主控看图验收；`--render-fixture` 在 M1-b 随渲染器一起做。
- GitHub Actions（macOS runner）：PR 上自动跑 `scripts/check.sh`。
- 统一的验证命令：`scripts/check.sh`（写入 AGENTS.md §4）。
- **验收**：`scripts/check.sh` 一条命令完成 Rust 加 Swift 的全量构建和测试；用 `open` 启动（与 Finder 相同的 LaunchServices 路径），首帧比同机最小 AppKit 空窗口多出的部分 ≤ 30ms（原标准是 < 200ms；实测在这台机器上最小空窗口也要约 300ms，按 03 §8.2 校准），能识别本机的 CLI。

## M1：单会话原生终端（约 4~5 天）

- VT 引擎（OSC 7501、标题、通知等走引擎回调，见 03 §2.2）、`io` 事件循环、FFI 渲染通路、Metal 双图集、方框和块字符的程序化绘制。
- 键盘和输入法（含原 S3 的中文拼音预编辑、候选窗位置验证）、bracketed paste、图片粘贴路由（按 S3a 的实测结论）、拖拽路径转义、选择复制、回滚、鼠标上报、DECSET 2026 同步输出。
- 本阶段 PTY 在进程内运行。
- **M1-a 范围**（2026-12-01 主控定；用户授权主控自主推进）：
  - 做：`vt` 接上全部终端效果回调（03 §2.2）；进程内 `pty`（拉起、尺寸、按序关闭、回收）；`io` 单线程 kqueue 循环（64KB/轮、4ms 渲染唤醒、≤ 4Hz 摘要、写回队列）；C ABI（运行时、会话的拉起/写入/尺寸/可见性/关闭、事件回调、可见屏幕文本）；脱敏后的 S2 夹具入库（`crates/anyone-core/tests/fixtures/`）；回放与端到端吞吐基准。
  - 不做：渲染帧和 Metal（M1-b）；键盘、粘贴、鼠标编码（M1-c）；状态机、存储、预设（M2）；Swift 端的会话界面（M1-b 有调用方时再写 Swift 封装）。
  - 验收：`scripts/check.sh` 通过；夹具回放解析出的 7501 上报序列、标题变化次数、探测应答次数与 S2 录制逐条一致；PTY 集成测试覆盖控制终端与进程组、环境剥离、尺寸与 SIGWINCH、SIGHUP→SIGTERM→SIGKILL 无残留、退出前输出不丢、写回背压、多会话公平、唤醒与摘要限频、fd 不泄漏；Swift 测试经 C ABI 拉起一个 `/bin/sh` 会话并读回屏幕文本；release 回放吞吐 ≥ 150 MB/s；Neon 代码审查。
- **验收**：
  - 在一个窗口里流畅运行 `claude`、`codex`、`agy`，确认这些都正常：真彩色、中英文混排对齐、`Shift+Enter` 换行、`Esc` 取消、截图粘贴、中文输入；
  - 静止时 GPU 为 0%；
  - 用 S2 的夹具测延迟和吞吐，并校准 03 §8.2 的预算；
  - 用离屏 PNG 对照原型图（[原型参考](assets/ui-prototype-reference.jpeg)），确认没有错位、发虚或缝隙。

## M2：多会话 + 守护进程 + 恢复（约 4 天）——自举里程碑

- **`anyoned`**：PTY 宿主、字节环、热重连（回放加尺寸变化触发重绘）、版本握手。
- **左栏**：项目（按 git-common-dir 归并）→ 会话；启动预设；新建、切换、关闭会话；会话类型 `claude` / `codex` / `agy` / `pi` / `shell`。
- **状态**：OSC 7501 加进程退出，并实现完整的状态机与未读标记；后台通知；防休眠断言。
- **身份与恢复**：厂商会话 ID 绑定、按需 resume、零轮会话兜底；标题取第一条提问；顶栏显示 Agent、模型和档位（取自预设）。
- **验收**：
  - 3 个项目共 6 个会话同时运行，`kill -9` 掉 App 再打开，6 个会话不中断，画面正确；
  - 杀掉 `anyoned` 模拟重启后，点开任意会话都能准确接续原对话；
  - 状态灯与真实状态一致（运行中、等你处理、就绪、退出）；
  - 全程 CLI 配置目录零改动。
- **达成后，本仓库的日常开发改在 anyOne 里运行 Claude Code 和 Codex。**

## M3：遥测、git 摘要与子调用观察（约 4 天）

- **遥测**：`anyone tap`（串联用户原有的 statusLine）；claude 和 agy 的 5h/7d 配额与费用；codex 从 rollout 读配额，用 `notify` 作为兜底；转录增量读取 token；顶栏的配额、token、速度，以及系统 CPU 和内存。
- **git**：项目行的 `Files & Diff +N −M [K]` 统计（遵守 03 §8 的 git 纪律）；点击后先用只读 diff 弹层，或者跳到外部编辑器。
- **子调用观察**（03 §7）：摘要行、日志抽屉，以及 stdin 等待和额度报错的告警。
- **验收**：6 个会话并发时满足 03 §8.2 的预算；人为制造一个没关 stdin 的 `codex exec` 和一个额度报错，都能准确告警；CLI 配置目录零改动。

---

## 推迟清单（以及何时再做）

| 能力 | 推迟到 | 再做的条件 |
| :-- | :-- | :-- |
| Matrix 网格总览 | M3 之后 | 自举稳定运行 1 周以上，并且没有渲染崩溃；非聚焦格子限制在 10~15 FPS |
| Dashboard 图表 | Matrix 之后 | 需要看历史趋势时再做；数据从各家转录文件回填 |
| 内置 Diff 和文件查看器 | M4 | 只读弹层不够用时 |
| 忙时排队消息、空闲时投递 | M4 | 真实自举中 `Ready` 与 `WaitingInput` 的区分零误判；codex 优先用 `codex queue` |
| 冷启动的视口快照 | M4 | 按需 resume 的等待时间成为痛点时 |
| kimi 适配 | 按需 | 在此之前用 `shell` 会话兜底 |
| 分屏、主题、设置界面、`anyone` 用户命令和 socket API | 按需 | 有真实高频需求时 |
| 远程主机、跨平台 | 不在当前范围 | — |
