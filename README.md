# anyOne

> **Any Agent, One Control Plane.**
> 独立终端质感的多 Agent 层级编排工作台 —— 直连底层 Agent Harness，统一掌控主从规划、并行执行、Worktree 隔离与人工接管。

---

## 核心定位

**anyOne** 不是嵌套渲染 CLI 画面的传统 PTY 终端仿真器，而是面向多模型重度开发者的**本地多 Agent 控制平面（Control Plane）与极简桌面工作台**：

- **复用本机原生 Agent 能力（BYOS）**：直连本机 `claude`（Claude Code）、`codex`（Codex `app-server`）、`agy`（Antigravity CLI，原生承载 Carbon / Neon / Hydrogen 等模型）与 `pi`（Pi RPC）底层结构化协议，在各自原生 Agent 服务内调度对应模型，完整复用既有订阅配额、上下文压缩、工具链与鉴权态。
- **目录树式父子会话总控**：左侧以 `Project → Main Session → Sub-Sessions` 的目录树结构实时呈现任务归属、运行态与冒泡审批计数，随时秒切围观或人工插话接管（Steer / Follow-up / Interrupt）。
- **Worktree 隔离并行与合流闭环**：支持主对话自主派生参谋子会话（如拉起只读态 `agy` 调用 Carbon/Neon 独立评审方案）与多个并行执行子会话（如拉起多个 `codex` 在独立 `git worktree` 并发编码），并提供环境初始化、统一 Diff 审阅与代码合流机制。
- **核心与视图彻底解耦（Swift-Ready）**：平台无关的核心状态机、SQLite 持久化、MCP 编排总线全部收敛于本地独立常驻 `apps/daemon`（Bun + TypeScript）；首版桌面端采用 **Tauri v2 + React 19 + Tailwind CSS v4 + Zustand** 快速闭环，协议层严格保证后续 **macOS 原生 Swift 客户端** 零后端改动直接接入。

---

## 仓库目录拓扑

> 当前处于 **架构定型与工程基建阶段**；业务子包将在决策确认后按 [04-roadmap.md](docs/04-roadmap.md) 自 Phase 0 起渐进创建，不为未开始阶段预置空壳代码。

```text
anyOne/
├── .githooks/                  # Git Hooks（冲突标记拦截、Biome 暂存区校验、Conventional Commits 校验）
├── docs/                       # 项目产品、审查报告、权威架构规范、专题研究与 ADR 库
│   ├── 01-product-vision.md    # 产品构想、四泳道主控编排蓝图与闭环机制
│   ├── 02-architecture-review.md # 路线对比、方案审查、四大 Agent 实测与深水区定案
│   ├── 03-architecture-spec.md # 系统架构与协议权威规范（v0.5 完整版）
│   ├── 04-roadmap.md           # Phase 0 ~ Phase 4 研发路线图与验收标准
│   ├── 05-open-decisions.md    # 决策台账：已锁定基线汇总与待确认事项清单
│   ├── research/               # 竞品解剖与底层架构范式深度研究报告
│   │   ├── orca-analysis.md    # Orca (stablyai/orca) 源码级拆解与取舍借鉴
│   │   └── protocol-vs-pty-mux.md # ACP/JSON-RPC vs Herdr/Rex (PTY+OSC 7501) 深度对比
│   └── adr/                    # 架构决策记录（Architecture Decision Records）
├── scripts/                    # 仓库级工程辅助脚本（提交规范校验等）
├── packages/                   # [Phase 0+] 跨端共享包
│   └── protocol/               # 唯一协议真相源：Zod Schema、严格 JsonValue、JSON-RPC 与事件契约
├── apps/                       # [Phase 0+] 应用与核心服务
│   ├── daemon/                 # 本地独立常驻控制面（Bun + TS + SQLite WAL + MCP 编排 + Adapters）
│   ├── desktop/                # V1 独立桌面端（Tauri v2 极薄壳 + 终端美学高性能 UI）
│   └── macos-swift/            # [Phase 4 演进] 纯原生 SwiftUI/AppKit 客户端（共享同一 daemon）
├── AGENTS.md                   # AI Agent 研发协作宪章与架构红线
├── CONTRIBUTING.md             # 目录管理、代码格式化、分支与 Git 提交规范
├── biome.json                  # Biome 格式化与静态检查统一配置
├── tsconfig.base.json          # TypeScript 严格模式编译基线
└── package.json                # Bun Monorepo 工作区根配置
```

---

## 文档地图（Single Source of Truth）

每份文档聚焦单一职责，避免跨文件重复描述：

| 文档 | 核心内容与用途 |
| :--- | :--- |
| [01-product-vision.md](docs/01-product-vision.md) | 端到端四泳道主控编排蓝图（双盲方案、派活单与自动上线流水线）、目录树交互心智与闭环机制 |
| [02-architecture-review.md](docs/02-architecture-review.md) | 路线核查、原方案 **8 项缺陷修正**、`claude`/`codex`/`agy`/`pi` **实测接入矩阵**与 **4 大深水区定案** |
| [03-architecture-spec.md](docs/03-architecture-spec.md) | **v0.5 系统架构权威规范**（控制流与文件数据流分离、Playbook 路由、APFS CoW 克隆、空闲进程休眠与协议基线） |
| [04-roadmap.md](docs/04-roadmap.md) | Phase 0 ~ Phase 4 分阶段实施计划、边界约束与真实验收标准 |
| [05-open-decisions.md](docs/05-open-decisions.md) | **集中决策台账**：9 项已锁定基线归档 + 4 项待确认工程与交互细节 |
| [orca-analysis.md](docs/research/orca-analysis.md) | 专题研究：`stablyai/orca` 源码级架构拆解、社区真实痛点与高 ROI 可借鉴机制 |
| [protocol-vs-pty-mux.md](docs/research/protocol-vs-pty-mux.md) | 专题研究：协议化无头集成（ACP/JSON-RPC）vs 终端多路复用托管（Herdr/Rex/`OSC 7501`）深度对比与混合架构边界 |
| [0001-control-plane-over-pty.md](docs/adr/0001-control-plane-over-pty.md) | ADR-0001：选择直连底层 Agent Harness 控制面而非 PTY 终端仿真套壳 |
| [0002-detachable-bun-daemon-and-swift-ready-rpc.md](docs/adr/0002-detachable-bun-daemon-and-swift-ready-rpc.md) | ADR-0002：独立常驻 Bun/TS Daemon + Tauri v2 首版外壳 + 原生 Swift 演进契约 |
| [AGENTS.md](AGENTS.md) | AI 编码代理开发本项目时必须遵守的硬性工程边界与验收纪律 |
| [CONTRIBUTING.md](CONTRIBUTING.md) | 工程化工具链、代码风格、分支管理与 Git 提交规范详解 |

---

## 工程命令速查

环境前置要求：`Bun >= 1.4`、`Git >= 2.40`（后续桌面端阶段需 `Rust >= 1.85`）。

```bash
# 安装工作区依赖并自动挂载 .githooks
bun install

# 一键执行格式化修复 + Lint 修复 + Import 排序
bun run check

# CI 只读严格检查（格式化 + Lint）
bun run check:ci

# 全工作区 TypeScript 严格类型检查（Phase 0 子包建立后生效）
bun run typecheck

# 运行全量测试
bun test
```
