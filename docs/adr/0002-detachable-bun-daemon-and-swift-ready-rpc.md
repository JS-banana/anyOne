# ADR-0002：独立常驻 Bun/TS Daemon + Tauri v2 首版外壳 + 原生 Swift 演进契约

- **状态**：已采纳（Accepted）
- **日期**：2026-11-28

## 背景

产品既要求尽快跑通「主对话规划 → 派生分析/执行子对话 → Worktree 并行 → 左侧目录树监控接管」的核心工作流，又对启动速度、内存占用、流式跟手度有较高要求，同时明确希望保留后续构建纯原生 macOS Swift（SwiftUI + AppKit）客户端的演进路径。

在 AI Agent 工具链生态中，主流 SDK（`@anthropic-ai/claude-agent-sdk`、`@agentclientprotocol/sdk`、`@modelcontextprotocol/sdk`）均以 TypeScript 为一等公民；而在富文本流式 Markdown、代码高亮与交互式 Unified Diff 渲染上，Web 生态成熟度远高于从零打磨 AppKit `NSTextView`，但传统 Electron 方案内存与体积偏重。

## 备选方案

1. **纯 Swift 全栈自研**：UI 与底层 Agent 调度全用 Swift 编写。原生体验最佳，但需用 Swift 重写全套 ACP / MCP / Claude SDK 桥接与复杂流式 Diff 视图，首版周期长（2.5x~3x）。
2. **Electron + TS Server**：参考 T3 Code 原生栈，生态最稳但安装包与常驻内存偏重。
3. **独立常驻 Bun/TS Daemon + Tauri v2 极薄桌面壳（V1）+ 语言无关 RPC 协议（预留 Phase 4 原生 Swift 壳）**。

## 决策

采纳 **方案 3**：
- **核心控制面（`apps/daemon`）**：使用 Bun + TypeScript 实现，内建 `bun:sqlite`（WAL 模式），编译为单文件可执行程序，以**按需启动、可独立于窗口存活的本地守护进程（Detachable Local Daemon）**形态运行。
- **跨端协议层（`packages/protocol`）**：采用 Local WebSocket + JSON-RPC 2.0 + Bearer Token 鉴权，严格限定为 Swift 6 `Codable & Sendable` 友好的扁平判别联合类型与显式 `JsonValue`。
- **首版桌面端（`apps/desktop`）**：采用 Tauri v2（复用系统 WebKit，10~20MB 级）承载极简终端风 UI，前端绕过 Tauri IPC 直连 Daemon WebSocket。
- **原生演进（`apps/macos-swift`）**：Phase 4 直接复用同一 `daemon` 二进制与协议 Schema，仅替换表现层为原生 SwiftUI/AppKit。

## 理由与影响

### 正向收益
1. **核心资产 100% 保值**：TypeScript 生态吃透所有 Agent 协议脏活，未来切换 Swift 原生壳、扩展 Web 端或配套 CLI 时，后端零重写。
2. **兼具低占用与快迭代**：Tauri v2 省去内置 Chromium 开销；配合后台会话零渲染订阅隔离与 16ms 帧合并，在 WebView 中即可获得接近原生终端的响应速度。
3. **窗口关闭不掉线**：Detachable Daemon 设计保证误关窗口或热重载 UI 时，后台运行中的多个并行 Agent 与 Worktree 任务持续安全执行。

### 代价与应对
- **打包与环境变量细节**：需在 Daemon 启动时显式拉取 macOS Login Shell `PATH`，并妥善处理外部 CLI 探测与 `$bunfs` 原生二进制提取（详见 [02-architecture-review.md](../02-architecture-review.md) 与 [03-architecture-spec.md](../03-architecture-spec.md)）。
