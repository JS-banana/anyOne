# ADR-0006：Swift 原生外壳 + Rust 核心 + 薄 PTY 守护进程

- **状态**：已采纳（Accepted）。VT 引擎已于 2026-11-30 经 spike S1 确认为 `libghostty-vt` 1.0.2（结论见 [03 §2.2](../03-architecture-spec.md)、[05 D-06](../05-open-decisions.md)）。
- **日期**：2026-11-30
- **取代**：ADR-0002（Bun/TS 常驻 Daemon + Tauri v2 首版外壳）。原文已删除，可从 git 历史查阅。
- **依据**：[同类产品与终端技术栈调研](../research/terminal-landscape.md)、[2026-11-30 双盲咨询](../research/consults/2026-11-30-native-arch.md)

## 背景

用户要求：不用 Tauri / WebView；要原生、高性能，像 Otty 那样；要能接管、控制和扩展，迭代不受限；多个 Agent 同时运行时性能不能差。

拆包确认，Otty 是"Rust 终端核心（fork 的 alacritty term / vte / portable-pty）+ Swift AppKit/SwiftUI 外壳 + 自写 Metal 渲染"。

## 备选方案

| 方案 | 结论 |
| :-- | :-- |
| Tauri / Electron + xterm.js | 用户否决。WebView 画布多开会导致内存膨胀（Orca 重度并发时吃到 32~48GB） |
| Swift + libghostty 完整嵌入（cmux 的做法） | 不选。带渲染的 `ghostty.h` 是 Ghostty 的内部接口，官方不建议外部使用，只能长期维护 fork |
| 纯 Rust + GPUI | 不选。语言单一、可以跨平台，但 GPUI 还没到 1.0，macOS 原生能力也要自己补；用户选了更原生的方案 |
| Swift + SwiftTerm | 不选。CPU 渲染，多会话重绘的性能不够 |
| **Swift 外壳 + Rust 核心 + 自写 Metal 渲染** | **采纳** |

## 决策

1. **Swift 外壳**（AppKit 为骨架）：窗口、焦点、键盘与输入法（`NSTextInputClient`）、终端视图（`CAMetalLayer`）、CoreText 字形光栅化、Metal 渲染、通知。SwiftUI 只用于侧栏、顶栏、设置这类不受帧率约束的界面。**业务逻辑不进 Swift。**
2. **Rust 核心**（静态库，链接进 App）：会话管理、启动、VT 状态、OSC 拦截、状态机、转录尾随、进程观察、git 摘要、SQLite。
3. **VT 引擎首选 `libghostty-vt` 1.0**（MIT，稳定 C ABI，自带键盘和鼠标编码器、支持 Kitty 键盘协议、提供渲染状态 API），**备选 `alacritty_terminal`**（Apache-2.0，没有键盘编码器，需要自己写）。S1 限时验证 Zig 构建链与 Rust 的集成，受阻就退回备选。两者都**不 fork**，VT 调用收在核心的一个模块里。
4. **FFI 只用 cbindgen 生成的 C ABI**。渲染热路径由 Rust 直接写 Swift 提供的共享 `MTLBuffer`；控制面用扁平结构和事件快照。不用 UniFFI。
5. **薄 PTY 守护进程 `anyoned`**：只负责 fork PTY、持有 fd 和子进程、维护每个会话的原始字节环、转发输入输出、窗口尺寸和退出码。VT 和业务逻辑都不进守护进程。App 重启或崩溃时 Agent 不中断，重连后回放字节环恢复画面。M1 先在进程内运行 PTY，M2 再迁到守护进程。
6. 先只做 macOS（Apple Silicon）。

## 影响

- **代价**：要维护两种语言、一层 C ABI 和一套 Xcode + Cargo 构建；要自己写 Metal 渲染器。S1 证实 libghostty-vt 可直接用官方预编译 xcframework，日常构建不需要 Zig。
- **收益**：终端核心和业务核心都握在自己手里，界面层可以独立演进；整个 App 里没有 WebView，后台会话只解析、不绘制，多会话时的开销可控。
- 我们由 AI Agent 开发，而 Agent 看不到画面，所以 M0 要提供离屏渲染出 PNG 的入口，供主控看图验收（见 [04](../04-roadmap.md)）。
