# anyOne

**Any Agent, One Window.** 原生 macOS 多 Agent 终端工作台：在一个窗口里按项目管理 Claude Code、Codex、Antigravity CLI（agy）、pi 和普通终端。

[English](README.md) · **中文**

> 项目仍在开发阶段，功能和界面会持续调整。

## 特点

- **原生终端**：Agent 在 Metal 终端里以原生界面运行，不套 WebView，也不重画聊天界面。
- **不改 CLI 配置**：不写 `~/.claude`、`~/.codex`、`~/.gemini`、`~/.pi`，也不在你的仓库里留文件。启动预设保存在 anyOne 内部。
- **只托管，不编排**：会话状态来自终端协议、进程事件和只读转录文件，不读屏，也不替你回答审批请求。
- **退出不断线**：后台守护进程继续托管会话，重开应用即可接回。

## 安装

需要 Apple 芯片 Mac、macOS 14 及以上。从 [Releases](https://github.com/JS-banana/anyOne/releases/latest) 下载 DMG，拖入「应用程序」。安装包未经 Apple 公证，首次打开若被拦截，见 [Apple 说明](https://support.apple.com/zh-cn/102445)。校验与更新见[安装与发布](docs/releasing.md)。

> 内置 agy 预设带有 `--dangerously-skip-permissions`。要保留权限确认，请先在「设置 → 启动预设」里删掉它。

从源码构建见[贡献指南](CONTRIBUTING.md)。

## 文档

[产品方向](docs/01-product-vision.md) · [架构规范](docs/03-architecture-spec.md) · [更新记录](CHANGELOG.md) · [AI 协作规范](AGENTS.md)

## 许可证

Copyright (c) 2026 anyOne contributors。项目整体采用 [AGPL-3.0-only](LICENSE)。此前按 MIT 发布的版本仍适用原授权；第三方材料保留各自的许可证，详见[许可证与源码说明](docs/licensing.md)。
