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

- **保留 CLI 原生界面。** 用 Swift、Rust 和 `libghostty-vt` 构建的 Metal 终端直接运行 Agent 和登录 Shell，支持中文输入法，也可以向支持贴图的程序粘贴图片。剪贴板同时有文字和图片时，优先粘贴文字。不用 WebView，也不重画聊天界面。
- **零配置写入。** 不修改 `~/.claude`、`~/.codex`、`~/.gemini`、`~/.pi` 下的任何文件，也不在项目仓库里留痕。常用启动预设（Agent、模型、思考档位、额外参数和环境变量）统一保存在 anyOne 内部。
- **只托管，不编排。** anyOne 通过终端信号、进程事件和只读转录文件识别会话状态，不读屏猜测状态，也不替你回答审批请求。使用前请核对预设的启动参数，尤其是下文提到的 agy。
- **同一项目，多个工作树。** 侧栏把同一 Git 仓库各个工作树里的会话归到同一项目下。分支和改动统计取自项目根目录。anyOne 不会合并分支或改动工作树。
- **退出应用不断线。** 后台守护进程（`anyoned`）继续托管存活的会话，重开应用即可接回。按 `⌘W` 并确认关闭仍在运行的会话则会结束进程，可能中断任务。从历史重新打开时会启动新进程。
- **额度与子调用。** 顶栏显示 CLI 上报的剩余订阅额度，不额外轮询账号。可按需开启 token、费用、CPU 和内存指标。当 Agent 互相调用（例如 Claude 执行 `codex exec`）时，侧栏在父会话下列出检测到的子调用。点开可查看可用日志，能核实归属时还会显示 Codex 或 agy 的本轮时间线。

## 安装与上手

适用于 **Apple 芯片 Mac**、**macOS 14（Sonoma）及以上**。只用普通终端无需安装 Agent；要使用某个 Agent，请先安装对应的 CLI。

从 [GitHub Releases](https://github.com/JS-banana/anyOne/releases/latest) 下载同一版本的 DMG 和 `SHA256SUMS`。在终端输入 `shasum -a 256`，后接空格和 DMG 的路径。确认结果与 `SHA256SUMS` 中对应文件名的摘要一致后，再打开安装包。

将 **anyOne** 拖入「应用程序」，从安装位置打开。分发包采用 ad-hoc 签名，未经 Apple 公证。若系统提示无法验证开发者，请参阅 [Apple 安全打开应用说明](https://support.apple.com/zh-cn/102445)。

自动检查更新默认关闭。可在 **anyOne 菜单**或 **设置 → 关于** 中手动检查或开启，安装和重启前都会请你确认（详见[安装与更新](docs/releasing.md#安装与更新)）。

> **使用 agy 前请注意**：内置 agy 预设带有 `--dangerously-skip-permissions`，会跳过权限确认。要保留权限检查，请在启动前按 `⌘,` 打开「设置 → 启动预设」，从 agy 的「额外参数」中移除该项。

1. **添加项目**：把文件夹拖到侧栏，或按 `⇧⌘O` 选择目录。
2. **发起会话**：按 `⌘N` 用默认预设启动，或按 `⇧⌘N` 选择预设。两者都从项目根目录启动，不一定是刚拖入的 Git 工作树目录。按 `⌘T` 打开普通终端时，同一项目有选中会话就沿用它的启动目录，否则使用项目根目录。
3. **切换与重新打开会话**：按 `⇧⌘J` 前往活动会话，优先处理等待输入的请求。按 `⌘W` 关闭会话，按 `⌘Y` 查看历史，或按 `⇧⌘T` 重新打开最近关闭的会话。按 `⌘/` 查看快捷键。

### 如何接续对话

从 anyOne 直接启动的 Agent 退出且后台任务结束后，可以在结束页按**回车**继续。如果启用了自动归档，会话已移入历史，就按 `⌘Y` 从历史打开。

原 CLI 可用会话 ID 和转录文件接续对话。没有 ID，或转录文件不存在、为空时，会按原预设新开对话。原工作目录已删除、转录文件不可读或 CLI 数据目录冲突时，恢复可能失败。重新打开普通终端会在原启动目录启动新的 Shell。

如需从源码构建，请见[工具链与构建说明](CONTRIBUTING.md#2-工具链与格式)（需要 Rust 工具链与安装 Metal 组件的 Xcode 27+）。

## 项目文档

- **版本与安装：** [更新记录](CHANGELOG.md) · [安装、更新与发布](docs/releasing.md)
- **产品与规划：** [产品构想](docs/01-product-vision.md) · [路线图](docs/04-roadmap.md) · [决策台账](docs/05-open-decisions.md)
- **架构与决策：** [架构规范](docs/03-architecture-spec.md) · [原生终端与 CLI 互调（ADR-0005）](docs/adr/0005-native-terminal-host-and-cli-native-delegation.md) · [Swift 外壳与 Rust 核心（ADR-0006）](docs/adr/0006-swift-shell-rust-core-and-pty-host.md)
- **调研与协作：** [同类产品调研](docs/research/terminal-landscape.md) · [Agent CLI 调用手册](docs/research/agent-cli-invocation-playbook.md) · [设计评议](docs/research/consults/) · [贡献指南](CONTRIBUTING.md) · [AI 协作规范](AGENTS.md)

## 许可证

[MIT](LICENSE)
