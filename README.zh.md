<div align="center">
  <img src="apps/macos/Sources/AnyOneApp/Marks.xcassets/AnyOneMark.imageset/anyOne.svg" width="76" height="76" alt="anyOne 应用图标">
  <h1>anyOne</h1>
  <p><strong>Any Agent, One Window.</strong></p>
  <p>
    原生 macOS 多 Agent 终端工作台：在一个窗口里按项目管理 Claude Code、Codex、Antigravity CLI（agy）、pi 和普通终端，不改动任何 CLI 配置。
  </p>
  <p>
    <a href="https://github.com/JS-banana/anyOne/releases/latest"><strong>下载 macOS 正式版</strong></a>
    ·
    <a href="CHANGELOG.md">更新记录</a>
    ·
    <a href="README.md">English</a>
    ·
    <strong>中文</strong>
  </p>
</div>

![anyOne 工作区界面：同一项目下的多个 Agent 会话、侧栏实时状态，以及右侧的 Codex 子调用时间线](docs/assets/workspace.png)

<p align="center"><sub>截取自真实界面，使用内置示例数据。</sub></p>

## 核心特点

- **原生 TUI 与原生 macOS 性能。** 直接在 Swift、Rust 与 `libghostty-vt` 驱动的 Metal 终端里运行 Claude Code、Codex、Antigravity CLI（agy）、pi 和普通终端——没有 WebView，也不重画聊天界面。各家 CLI 的新能力零延迟可用，中文输入法与剪贴板贴图稳定可靠。
- **零配置写入。** 不修改 `~/.claude`、`~/.codex`、`~/.gemini`、`~/.pi` 下的任何文件，也不在项目仓库里留痕。常用启动预设（Agent、模型、思考档位、额外参数和环境变量）统一保存在 anyOne 内部。
- **只托管，不编排。** 通过终端协议应答（`OSC 7501`）、进程生命周期和只读转录文件识别会话状态（运行中、等你处理、就绪、已退出）——不做屏幕正则识别，不合成按键，也不拦截审批。
- **按项目与 worktree 组织。** 按项目归类会话，自动合并同一 Git 仓库的多个 worktree，并在侧栏显示分支与改动统计。侧栏直接标出运行中和待处理的会话，便于一键切到需要你介入的地方。
- **退出窗口不断线。** 轻量后台守护进程（`anyoned`）在退出应用后继续托管存活的 PTY，重开应用即可接回。直接启动的 Agent 退出后，可在结束页由原 CLI 继续对话（或待后台任务完成后自动归档）；关闭会话时会先提示仍在运行的任务，随后移入历史。
- **本地额度与子调用观察。** 顶栏直接读取各 CLI 已有的本地记录展示剩余订阅额度，不额外轮询账号，并可按需开启 token、费用及系统 CPU/内存指标。当 Agent 互相调用（例如 Claude 执行 `codex exec`）时，侧栏会在父会话下挂出子调用，提供可读日志与 Codex / agy 本轮时间线，把任务编排与上下文完全交还给 CLI 自身。

## 安装与上手

适用于 **Apple 芯片 Mac**、**macOS 14（Sonoma）及以上**，配合本机已安装的各家 Agent CLI 使用。

到 [GitHub Releases](https://github.com/JS-banana/anyOne/releases/latest) 下载最新安装包（`anyOne-*-macos-arm64.dmg`），将 **anyOne** 拖入「应用程序」后从安装位置打开。分发包采用 ad-hoc 签名、未经 Apple 公证，打开前请核对 `SHA256SUMS`；若系统提示无法验证开发者，请参阅 [Apple 安全打开应用说明](https://support.apple.com/zh-cn/102445)。

自动检查更新默认关闭。可在 **anyOne 菜单**或 **设置 → 关于** 中手动检查或开启，安装和重启前都会请你确认（详见[安装与更新](docs/releasing.md#安装与更新)）。

打开应用后：

1. **添加项目**：把文件夹拖到侧栏，或按 `⇧⌘O` 选择目录。
2. **发起会话**：按 `⌘N` 用默认预设启动，按 `⇧⌘N` 为本次选择 Agent、模型与思考档位，或按 `⌘T` 打开普通终端；按 `⌘,` 在「设置」里管理常用预设。
3. **快速切换与整理**：按 `⇧⌘J` 跳到等你处理的会话，按 `⌘W` 关闭会话，按 `⌘Y` 查看历史或 `⇧⌘T` 恢复最近关闭的会话。随时按 `⌘/` 查看完整快捷键。

如需从源码构建，请见[工具链与构建说明](CONTRIBUTING.md#2-工具链与格式)（需要 Rust 工具链与安装 Metal 组件的 Xcode 27+）。

## 项目文档

- **版本与安装：** [更新记录](CHANGELOG.md) · [安装、更新与发布](docs/releasing.md)
- **产品与规划：** [产品构想](docs/01-product-vision.md) · [路线图](docs/04-roadmap.md) · [决策台账](docs/05-open-decisions.md)
- **架构与决策：** [架构规范](docs/03-architecture-spec.md) · [原生终端与 CLI 互调（ADR-0005）](docs/adr/0005-native-terminal-host-and-cli-native-delegation.md) · [Swift 外壳与 Rust 核心（ADR-0006）](docs/adr/0006-swift-shell-rust-core-and-pty-host.md)
- **调研与协作：** [同类产品调研](docs/research/terminal-landscape.md) · [Agent CLI 调用手册](docs/research/agent-cli-invocation-playbook.md) · [设计评议](docs/research/consults/) · [贡献指南](CONTRIBUTING.md) · [AI 协作规范](AGENTS.md)

## 许可证

[MIT](LICENSE)
