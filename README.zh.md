# anyOne

**Any Agent, One Window.** 原生 macOS 多 Agent 终端工作台：在一个窗口里按项目管理 Claude Code、Codex、Antigravity CLI（agy）、pi 和普通终端。

[English](README.md) · **中文**

> 项目仍在开发阶段，功能和界面会持续调整。

## 特点

- **原生终端**　按 ⌘T 在项目中打开登录 Shell，或按 ⇧⌘N 选择 Agent、模型和思考档位。Agent 在 Metal 终端里显示自己的命令行界面。
- **启动预设**　预设保存在 anyOne 内部。anyOne 不修改各 CLI 的配置，也不在项目里留文件。
- **会话状态**　anyOne 通过终端协议、进程事件和只读转录文件判断状态，不读屏。审批由你在 CLI 中处理。
- **退出与关闭**　按 ⌘Q 退出应用后，守护进程继续托管会话。重开应用即可接回。按 ⌘W 并确认结束会话后，可按 ⌘Y 查看历史。重开已结束的 Shell 会在原目录启动新进程。

## 安装

需要 Apple 芯片 Mac、macOS 14 及以上。从 [Releases](https://github.com/JS-banana/anyOne/releases/latest) 下载 DMG，拖入「应用程序」。安装包未经 Apple 公证，首次打开若被拦截，见 [Apple 说明](https://support.apple.com/zh-cn/102445)。校验与更新见[安装与发布](docs/releasing.md)。

> 首次使用当前源码版时，agy 预设保留权限确认。升级会沿用已有预设。若要保留确认，请在「设置 → 启动预设」中检查 agy，移除旧预设中可能存在的 `--dangerously-skip-permissions`。

从源码构建见[贡献指南](CONTRIBUTING.md)。

## 文档

[产品方向](docs/01-product-vision.md) · [架构规范](docs/03-architecture-spec.md) · [更新记录](CHANGELOG.md) · [AI 协作规范](AGENTS.md)

## 许可证

Copyright (c) 2026 anyOne contributors。项目整体采用 [AGPL-3.0-only](LICENSE)。此前按 MIT 发布的版本仍适用原授权；第三方材料保留各自的许可证，详见[许可证与源码说明](docs/licensing.md)。
