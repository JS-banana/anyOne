# CONTRIBUTING.md — 工程化与协作维护规范

为保证 `anyOne` 具备清晰的模块边界、稳定的高性能表现与可持续演进的代码质量，仓库在目录组织、代码格式化、静态检查与 Git 提交上执行统一标准。

---

## 1. 目录结构与文件管理准则

### 1.1 Monorepo 职责分层

- **`packages/protocol`**：跨语言、跨客户端的**唯一协议契约层**。只放数据模型、Zod Schema、JSON-RPC 协议类型与 JSON Schema 导出工具，**零平台/Node/DOM 依赖**。
- **`apps/daemon`**：本地核心守护进程。内部按真实领域职责内聚拆分（`server/`、`db/`、`session/`、`mcp/`、`worktree/`、`adapters/`），**零 UI 依赖**。
- **`apps/desktop`**：V1 桌面客户端（Tauri v2 `src-tauri/` + 前端 `src/`）。只做状态订阅、交互控制与高性能视图渲染。
- **`apps/macos-swift`**（Phase 4）：macOS 原生 SwiftUI/AppKit 客户端，直接复用 `apps/daemon` 单文件产物与 `packages/protocol` 导出的协议模型。
- **`docs/`**：产品与工程权威文档库。遵守**单一真相源（Single Source of Truth）**原则——入口文件只放摘要与链接，详细设计集中在对应专题文档，杜绝多处拷贝导致后续失步。

### 1.2 反过度工程原则

- **按阶段建目录**：仅在正式进入对应开发阶段时创建业务子包（如 `packages/protocol` 在 Phase 0 创建），不在仓库中保留长期闲置的空目录或示例占位文件。
- **文件命名约定**：
  - TypeScript 源码与脚本统一使用 `kebab-case.ts`（React 组件文件可使用 `PascalCase.tsx` 或按模块统一 `kebab-case.tsx`，同一子包内保持一致）；
  - 测试文件就近放置（`*.test.ts`）或置于包内 `test/` 目录；
  - 文档统一使用有序前缀或小写 `kebab-case.md`。

---

## 2. 代码格式化与静态检查

### 2.1 跨语言基础约定（`.editorconfig` & `.gitattributes`）

- 全仓统一 `UTF-8` 编码与 `LF` 换行符（防止 Git Worktree 跨工具操作时产生 CRLF 脏 Diff）。
- TypeScript / JSON / YAML / Markdown / Swift 使用 **2 空格**缩进；Rust（`*.rs`）使用 **4 空格**缩进。

### 2.2 TypeScript / JSON 工具链（Biome + Strict TS）

本项目使用 **Biome** 替代传统的 ESLint + Prettier 组合，实现毫秒级统一格式化、Import 排序与静态检查：

- 行宽上限：`100` 字符；JS/TS 单引号、JSX 双引号、尾随逗号 `all`、必带分号。
- **严格禁止 `any`（`noExplicitAny: "error"`）**、禁止未使用导入与变量、强制 `node:` 协议前缀导入内置模块（如 `import { readFileSync } from 'node:fs'`）、强制 `import type` 区分类型导入。
- TypeScript 编译继承根级 [tsconfig.base.json](tsconfig.base.json)，默认启用 `strict`、`noUncheckedIndexedAccess`、`exactOptionalPropertyTypes` 与 `verbatimModuleSyntax`。

常用命令：

```bash
bun run format        # 自动格式化全仓文件
bun run lint          # 执行静态规则检查
bun run check         # 自动修复格式 + Import 排序 + 安全 Lint 项
bun run check:ci      # CI / 提交前零修改严格校验
```

### 2.3 Rust 与 Swift 规范（对应模块启用时生效）

- **Rust (`apps/desktop/src-tauri`)**：提交前须通过 `cargo fmt --check` 与 `cargo clippy -- -D warnings`。
- **Swift (`apps/macos-swift`)**：启用 Swift 6 Strict Concurrency，使用 `swift-format` 保持统一代码风格。

---

## 3. Git 分支与提交规范

### 3.1 分支约定

- `main`：主干分支，始终保持可构建与校验通过状态。
- 功能/修复分支：`<type>/<topic>`，例如 `feat/protocol-schema`、`feat/claude-adapter`、`fix/worktree-cleanup`、`docs/arch-v0.2`。
- 产品运行期由 Daemon 自动创建的隔离分支统一使用 `agent/<session-short-id>` 命名空间，人工开发分支避免占用 `agent/*` 前缀。

### 3.2 Conventional Commits 提交格式

每次提交必须原子、聚焦，提交信息遵循 Conventional Commits 规范：

```text
<type>(<scope>): <subject>

[可选正文：说明「为什么这样改」、关键权衡与兼容性影响]

[可选页脚：BREAKING CHANGE 或关联 Issue/ADR]
```

- **允许的 `type`**：
  - `feat`：新增产品或架构功能
  - `fix`：缺陷修复
  - `docs`：文档、注释或 ADR 变更
  - `refactor`：不改变外部行为的代码重构
  - `perf`：性能优化（流式吞吐、内存、SQLite、渲染帧率等）
  - `test`：新增或修正测试
  - `build`：构建系统、打包脚本、依赖变更
  - `ci`：持续集成与自动化工作流变更
  - `chore`：仓库基建、工具配置维护
  - `style`：纯代码格式调整（不影响逻辑）
  - `revert`：回滚历史提交
- **推荐 `scope`**：`repo` | `docs` | `arch` | `protocol` | `daemon` | `adapter` | `mcp` | `worktree` | `desktop` | `swift`
- **首行要求**：动词开头，简明扼要，不超过 72 个描述字符（中文或英文均可，同一系列提交保持自然清晰），末尾不加句号。

### 3.3 自动化 Git Hooks

运行 `bun install` 时会通过 `prepare` 脚本自动将 `core.hooksPath` 指向 [.githooks](.githooks)：

1. **`pre-commit`**：拦截未解决的冲突标记（`<<<<<<<`），并对暂存区文件执行 `biome check --staged`。
2. **`commit-msg`**：调用 [verify-commit-msg.mjs](scripts/verify-commit-msg.mjs) 校验提交信息首行格式。

---

## 4. 架构决策记录（ADR）维护

凡涉及以下变更，必须在 `docs/adr/` 下新增 `NNNN-title.md` 记录背景、备选方案、最终决策与代价：

- 跨进程通信协议、存储引擎或核心表结构破坏性变更；
- 引入新的重型运行时依赖或改变桌面外壳技术路线；
- 修改 Agent 编排模型、权限边界或 Worktree 合流机制。
