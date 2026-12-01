# anyOne

> **Any Agent, One Window.**
> macOS 原生的多 Agent 终端工作台：直接运行 `claude`、`codex`、`agy`、`pi` 的原生界面，让每家模型在自家 Agent 里发挥全部能力；anyOne 负责组织会话、显示状态、恢复会话和汇总遥测。

---

## 核心定位

- **原生 TUI，零损耗**：主区直接运行各家 CLI 的原生界面（PTY + 自写 Metal 渲染），它们的新能力零成本可用。
- **只托管，不编排**：Agent 之间的协作由它们自己用命令行完成（例如 Claude 调用 `codex exec`）；anyOne 只观察，不干预。
- **项目 → 会话**：按启动预设一键新建会话；每个会话的运行中、等你处理、就绪状态一目了然，后台会话有变化就通知。
- **不中断、可恢复**：薄 PTY 守护进程让 App 重启时 Agent 不中断；机器重启后点开会话即可接续。
- **零配置写入**：通过终端协议（OSC 7501）和单会话启动参数接入，不碰 `~/.claude`、`~/.codex`、`~/.gemini`。
- **技术栈**：Swift（AppKit）外壳 + Rust 核心 + Metal 渲染；不用 WebView。

界面基准见[原型参考图](docs/assets/ui-prototype-reference.jpeg)。

## 当前状态

M1（单会话原生终端）已完成：VT 核心、Metal 渲染器、键盘与中文输入法、粘贴、鼠标选区与滚动都已合入，并通过用户前台试用。正在进行 M2（守护进程与多会话，达成后用 anyOne 开发 anyOne），见[路线图](docs/04-roadmap.md)。开发期可用 `anyOne --run --cwd <目录> "$(whence -p claude)"` 在主区直接运行一个 CLI（左栏的新建入口在 M2-c）。CLI 由后台的守护进程 `anyoned` 托管：关闭窗口只断开 App，CLI 仍在后台运行（重新挂接在 M2-a3）；调试结束前请在 CLI 里正常退出。

## 文档地图

| 文档 | 内容 |
| :-- | :-- |
| [01-product-vision.md](docs/01-product-vision.md) | 问题、服务的工作方式、产品形态、核心能力与不做的事 |
| [03-architecture-spec.md](docs/03-architecture-spec.md) | **架构与实现约束的权威规范**：进程拓扑、Rust 核心、Swift 渲染、会话与启动、状态感知、恢复、子调用观察、性能、CLI 接入事实 |
| [04-roadmap.md](docs/04-roadmap.md) | 开工前验证、M0~M3 里程碑与验收标准、推迟清单 |
| [05-open-decisions.md](docs/05-open-decisions.md) | 已锁定的决策与待你确认的事项 |
| [ADR-0005](docs/adr/0005-native-terminal-host-and-cli-native-delegation.md) | 做原生终端宿主，跨 Agent 调用交给 CLI 自己 |
| [ADR-0006](docs/adr/0006-swift-shell-rust-core-and-pty-host.md) | Swift 外壳 + Rust 核心 + 薄 PTY 守护进程 |
| [terminal-landscape.md](docs/research/terminal-landscape.md) | Otty 拆包、cmux、Herdr、Orca 与终端库调研 |
| [agent-cli-invocation-playbook.md](docs/research/agent-cli-invocation-playbook.md) | Agent 之间用命令行互相调用的实战手册 |
| [consults/](docs/research/consults/) | 双盲咨询记录（非权威） |
| [AGENTS.md](AGENTS.md) | AI Agent 研发的红线与协作流程 |
| [CONTRIBUTING.md](CONTRIBUTING.md) | 目录、工具链、提交规范 |

> 数字 02 已空缺：原有的 02 审查报告属于 v0.6 方案，已经删除。

## 许可证

[MIT](LICENSE)
