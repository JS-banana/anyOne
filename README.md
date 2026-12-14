# anyOne

> **Any Agent, One Window.**

在一个 macOS 窗口里按项目管理 Claude、Codex、agy、pi 和普通终端。主区运行各家 CLI 的原生界面，侧栏显示谁在工作、谁需要你处理。启动预设保存在 anyOne 里，不改这些工具的配置。

![同一项目里的多个会话，以及一次子调用的本轮时间线](docs/assets/workspace.png)

*图为真实界面，使用内置示例数据。*

## 开始使用

适用于 Apple 芯片、macOS 14 及以上。到 [GitHub Releases](https://github.com/JS-banana/anyOne/releases) 下载正式版 DMG，将 anyOne 拖入「应用程序」。首次安装和系统提示见[安装与更新](docs/releasing.md)。没有正式版时可按[构建说明](CONTRIBUTING.md#2-工具链与格式)从源码运行。

打开 **anyOne → 检查更新…** 查看新版和更新说明。需要定期提醒时勾选「自动检查更新」，默认关闭。安装前会请你确认。开发版及标有「测试实例」的窗口只提供「版本记录…」，不检查更新。测试实例使用独立数据目录。

1. 点「添加项目」用系统选择器打开文件夹，或把文件夹拖到侧栏。测试实例可用拖放或输入路径添加项目。
2. 按 **⌘N** 快速新建会话，或按 **⌘T** 打开终端。用 **⇧⌘N** 为本次启动选择 Agent、模型和思考档位。按 **⌘,** 编辑常用预设。
3. 点侧栏顶部的活动计数或按 **⇧⌘J**，优先前往等你输入的会话。已选中会话时，点小伙伴能定位会话行或输入位置。
4. 用 **⌘+**、**⌘-** 调整所有终端的字号，**⌘0** 复位。按 **⌘/** 查看快捷键。

顶栏显示当前 Agent 账号的**剩余额度**。选中终端或未选会话时，每家显示剩余比例最低的一项。没有有效数据时隐藏。点击额度或选择「显示 → 订阅额度…」可查看各账号的更新时间和重置时间。数据来自 CLI 已有的本地记录，anyOne 不额外轮询账号。

点顶栏左侧的路径菜单，可在访达中显示当前工作目录。需要查看系统负载时，在「显示」菜单开启「显示系统 CPU 与内存」。

## 怎样离开和接续

- **退出应用**后，后台的 `anyoned` 继续托管存活的会话。重新打开应用即可接回。
- 直接启动的 Agent 退出后，结束页会显示退出原因。主屏还有输出时，这些操作显示在最后一屏上方。按 **回车** 继续对话，或在原目录打开终端。没有可恢复记录时，原 CLI 会按原预设新开对话。
- 在终端里手动启动 Agent 时，侧栏会在确认前台身份后显示对应图标。退出 Agent 通常会回到原来的 shell。
- 右键点项目，选择「将已结束的会话移入历史…」可批量整理。确认框显示移入数量，仍有子调用在运行的会话会保留。
- 按 **⌘W** 或从右键菜单**关闭会话**。主进程或 anyOne 观察到的子调用仍在运行时，会先提示影响范围，请你确认。关闭后按 **⌘Y** 查看历史，或按 **⇧⌘T** 打开最近关闭的会话。有可恢复记录时由原 CLI 接续，普通终端会在原目录重新启动。

## 当 Agent 互相调用

例如 Claude 通过 `codex exec` 发起任务，侧栏会在父会话下显示子调用。有可读日志时，点开即可查看。能核实归属时，还能看到 Codex 的本轮时间线或 agy 的本轮事件。调用结束后，条目通常保留 10 分钟。可在设置里单独开启自动显示详情和后台告警。

是否复用已有对话由调用方决定，上下文和缓存由原 CLI 与模型服务管理。详情中的「在此目录新建会话」只沿用工作目录，不传入任务或上文。详见[子调用观察](docs/03-architecture-spec.md#7-跨-agent-调用观察只看不管)和[调用手册](docs/research/agent-cli-invocation-playbook.md)。

## 项目文档

- [更新记录](CHANGELOG.md) · [安装、验收与发版](docs/releasing.md)
- [产品定位](docs/01-product-vision.md) · [路线图](docs/04-roadmap.md) · [决策台账](docs/05-open-decisions.md)
- [架构规范](docs/03-architecture-spec.md) · [原生终端与 CLI 互调](docs/adr/0005-native-terminal-host-and-cli-native-delegation.md) · [Swift 外壳与 Rust 核心](docs/adr/0006-swift-shell-rust-core-and-pty-host.md)
- [同类产品调研](docs/research/terminal-landscape.md) · [设计评议](docs/research/consults/) · [协作规范](AGENTS.md) · [贡献指南](CONTRIBUTING.md)

## 许可证

[MIT](LICENSE)
