# 同类产品与终端技术栈调研

> 目的：学习别人的逻辑和实现思路，**不复制代码**；引用前先看许可证。
> 来源标注：〔拆包〕本机只读检查安装包；〔源码〕公开仓库；〔网〕网上资料；〔实测〕本机实验。截至 2026-11-30。

---

## 0. 结论

- **Otty 是"Rust 终端核心 + Swift 原生外壳 + 自写 Metal 渲染"**，与我们选定的技术栈同构，是最主要的参照对象。
- 同类产品感知 Agent 状态，普遍靠**往 CLI 全局配置写 hook**（Otty、Herdr、Orca），有的还要维护屏幕正则（Herdr）。我们的做法是应答 OSC 7501，再辅以单会话启动参数，不写任何配置（见 [03 §5](../03-architecture-spec.md)）。
- VT 引擎首选 `libghostty-vt` 1.0：MIT 许可，稳定 C ABI，自带键盘和鼠标编码器；Herdr 已在 Rust 里 vendor 它。备选 `alacritty_terminal`：Zed 和 Otty 都在用，但没有键盘编码器。由 S1 定案。Ghostty 带渲染的完整嵌入接口是内部接口，不作为地基。
- **`claude`、`codex`、`agy` 都已内置 OSC 7501 状态上报**（§6.1）。只要终端应答探测，就能直接拿到 working、blocked、idle 状态，不需要 hook。

---

## 1. Otty（otty.sh，商业闭源）

### 1.1 结构〔拆包，Otty.app 1.6.5〕

| 部分 | 实现 |
| :-- | :-- |
| 外壳 | Swift：AppKit + SwiftUI；设置页用 WebKit（`settings-ui.html`） |
| 渲染 | 自写 Metal 着色器 `Grid.metallib` + CoreText |
| 终端核心 | Rust，静态链接进主程序。源码路径中有 fork 的 `packages/alacritty-vt`（term / grid）、`packages/vte`、`packages/portable-pty`，以及 `packages/core`（含 `vt_dump.rs`） |
| 其他 Rust 依赖 | tokio、rusqlite、syntect、pulldown-cmark、reqwest / rustls、quinn（QUIC）、notify |
| 附带进程 | `otty-cli`（hook 上报与控制）、`otty-sleep-helper`、远程守护进程 `ottyd`（0.6.10） |

### 1.2 Agent 集成〔拆包〕

- `Resources/agent-integration/` 下覆盖 12 家：claude、codex、antigravity、pi、kimi、opencode、cursor、copilot 等。
- **claude**：用户在设置里点"安装 Hooks"后，把 `otty-hook.sh` **写进 `~/.claude/settings.json`**；hook 通过 `otty-cli` 走 IPC 上报 processing / idle / awaiting / error。脚本注释承认：面板里的 Agent 再执行 `claude -p` 时，子进程触发的 hook 与面板自己的 Agent 无法区分，只能靠上报 claude 的 pid 来辨别。
- **codex**：在 shell 集成里定义 `codex()` 函数，在 Otty 面板里执行时设置 `WEZTERM_VERSION="otty_${OTTY_PANE_ID}"`。codex 二进制会读 `WEZTERM_VERSION`、`TERM_PROGRAM`、`KITTY_WINDOW_ID`、`GHOSTTY_RESOURCES_DIR`、`ITERM_SESSION_ID` 识别所在终端，并据此选择通知方式（`notification_method`）〔实测 strings〕。
- **pi** 用扩展（`otty-extension.ts`），**opencode** 用插件（`otty-plugin.js`）。

### 1.3 产品能力〔网〕

垂直标签上的实时状态徽标（working / done / waiting）；Agent 忙时排队消息、在下一次空闲提示符时投递（⌘⇧M）；会话恢复；查找并恢复历史 Agent 会话；内置文件查看器。它还提出了两个终端协议：OSC 26（终端 Agent 协议，报告身份、状态和任务进度，目前是提案）和 OSC 88（重启后重新拉起程序）。

### 1.4 学什么

- 分层方式：Rust 管终端状态和 PTY，Swift 管窗口、输入和渲染，Metal 自绘网格。
- 用环境变量让 CLI 认为自己跑在某个已知终端里，从而发出通知序列，不用改它的配置。
- "空闲时才投递"的排队消息，避免往正在重绘的 TUI 里注入文字。

---

## 2. cmux（manaflow-ai/cmux）

- Swift / AppKit + libghostty。终端核心是 Ghostty 的 fork，用的是 Ghostty 带渲染的**内部嵌入接口**〔网〕。
- 垂直侧栏、OSC 通知光环，并提供 CLI 和 socket 接口（创建工作区、分屏、发送按键）。
- 许可证属于强 copyleft：早期调研记为 GPL-3.0，2026-11-30 咨询中 Carbon 检索为 AGPL-3.0。**不复制代码**。
- 学什么：侧栏信息密度，以及用 socket 和 CLI 暴露控制能力。

## 3. Herdr（herdrdev/herdr，AGPL-3.0）

- Rust TUI 多路复用器。`herdr-core` 守护进程用 `portable-pty` + ghostty-vt 托管窗格，暴露 Unix socket JSON API（`agent.prompt --wait`、`pane.read`、`agent.send_keys`）。
- 状态感知分三层：socket 显式上报或 OSC 7501；向 `~/.claude`、`~/.codex`、`~/.gemini` 注入全局 hook；按 CLI 维护屏幕正则清单。其中 `claude.toml` 一个文件 3 个月内改了 10 次，只为追 TUI 的样式变化。
- 教训：**屏幕正则是维护泥潭，我们不做。**

## 4. Orca（stablyai/orca，MIT）

- Electron + React，终端用 `@xterm/xterm`（WebGL）+ `node-pty`；守护进程 `orcad`（Node + WebSocket）。
- 值得学：
  - **空闲会话休眠**：闲置一段时间后销毁 PTY 进程，切回时按原参数加 `--resume <id>` 拉起。
  - worktree 用 APFS `cp -c` 克隆 `.env*`、软链共享大目录。
  - 清理 worktree 前检查有没有未合并的提交。
  - 编排时**绝不往运行中的 Agent PTY 里模拟键入**，而是写邮箱，等这一轮结束再投递。
- 教训：
  - 多个 xterm.js WebGL 画布加上多路 Agent，重度并发时吃满 32~48GB 内存；
  - 向 20 多个 CLI 的全局目录写 hook 和 skills，社区专门做了清理工具；
  - 同时适配 30 多种 CLI，维护成本失控。

---

## 5. 终端库现状

| 库 | 作用 | 许可 | 现状与取舍 |
| :-- | :-- | :-- | :-- |
| `alacritty_terminal` | VT 状态与网格（term / grid / selection） | Apache-2.0 | Zed、Otty（fork）都在用；没有键盘编码器（Alacritty 的按键编码在 GPL 的主程序里）；**备选** |
| `vte` | VT 字节流解析状态机 | Apache-2.0 / MIT | `alacritty_terminal` 的依赖；需要拦截自定义 OSC 时可能要 fork |
| `portable-pty` | 跨平台 PTY | MIT | Otty fork 了它；也可以直接用 `rustix` / `nix` 的 openpty |
| `libghostty-vt` 1.0（2026-11-06） | VT 解析、状态、渲染状态（脏区）、格式化导出；`vt/key.h` 键盘编码器（支持 Kitty 键盘协议、modifyOtherKeys），稳定 C ABI | MIT | 不负责渲染；需要 Zig 构建链；Herdr 已 vendor；**首选，S1 验证**〔网〕 |
| libghostty 完整嵌入（`ghostty.h`） | 带 Metal 渲染的整套终端 | MIT | 官方标注为内部接口、不建议外部使用；官方说要出的 Swift 渲染器尚未发布〔网〕；**不作为地基** |
| Zed `terminal` / `terminal_view` | GPUI 上的终端 | GPL-3.0 | 只能读来理解思路 |
| SwiftTerm | 纯 Swift 终端 | MIT | CPU 渲染，多会话重绘性能不足，不选 |

---

## 6. 终端协议与 PTY 交互

### 6.1 各家 CLI 内置 OSC 7501〔实测 strings，2026-11-30〕

- `claude` 2.1.330：二进制中有 `probe: OSC 7501 reply`、`probe: no reply to OSC 7501 ; ?`、`PROGRAM_STATUS:7501`。
- `agy` 1.5.20：更新日志原文为 "Added terminal status reporting over OSC 7501 … The CLI checks for support first … Set `AGY_CLI_OSC7501=off` to turn it off, `AGY_CLI_OSC7501=on` for a terminal that supports it but doesn't answer the check"。另一条日志说明：等待后台子代理期间也算 working。
- `codex` 0.172.0：二进制中有 `]7501;state=` 和 `]7501;state=clear`；是否先探测，待 S2 验证。
- 协议要点（Rex 提出，rev 0.4）：
  - 上报：`ESC ] 7501 ; state=<idle|working|blocked|done|error|clear>(:key=value)* ST`，可选字段有 `id`（层级路径）、`progress`、`kind`（permission / question / auth）、base64 编码的 `title` 和 `msg`；
  - 探测：`ESC ] 7501 ; ? ST`，终端应答所支持的 states 和 kinds；
  - 整包上限 4KB；
  - 它是单向的状态灯，不能回传决策。

### 6.2 PTY 交互的已知坑（来自此前的路线对比研究）

- **往 PTY 注入文字有竞态**：TUI 正在重绘、弹出未预期的提示框或处于 raw mode 时，程序化注入文字再延迟回车，容易吞字、提前提交半截内容，甚至误点确认。多行内容要用 bracketed paste，并且只在确认空闲时投递。
- **macOS 规范模式下单行有长度上限**（`MAX_CANON`）；崩溃后终端可能残留鼠标上报模式，需要复位。
- **alternate screen 拿不到历史**：TUI 用备用屏幕时，屏幕缓冲区只有当前一屏。要取干净的对话内容，读 CLI 自己的转录文件，不要抓屏幕。
- 套在 tmux 或 Zellij 里时，OSC 序列需要 DCS passthrough 才能透出来。
