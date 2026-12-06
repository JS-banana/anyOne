# CONTRIBUTING.md — 工程与协作规范

## 1. 目录结构

> 代码目录在 M0 建立（见 [04](docs/04-roadmap.md)）。只在进入对应阶段时才创建目录，不留空壳。

```text
anyOne/
├── crates/
│   ├── anyone-core/     # Rust 核心：会话、VT、IO、状态、存储、FFI（lib + staticlib）
│   └── anyoned/         # （M2）薄 PTY 宿主守护进程（bin + lib，lib 含协议、pty、服务循环，见 03 §2.1），不依赖 anyone-core
├── apps/macos/          # Swift 外壳（SwiftPM 包）：窗口、输入、Metal 渲染
├── scripts/             # 构建脚本、仓库脚本（提交信息校验等）
├── docs/                # 权威文档（单一真相源）
├── .githooks/           # Git hooks
└── AGENTS.md            # AI Agent 工程约束
```

- 文件命名：Rust 用 `snake_case.rs`，Swift 用 `PascalCase.swift`，文档用有序前缀或 `kebab-case.md`。
- 测试：Rust 单元测试就近放在 `#[cfg(test)]` 里，集成测试放在 crate 的 `tests/` 下；Swift 测试放在 SwiftPM 的测试 target 里。真实 CLI 录下来的字节流夹具放在 `crates/anyone-core/tests/fixtures/`。

## 2. 工具链与格式

- **Rust**：由 `rust-toolchain.toml` 锁定精确版本，首次使用时执行 `rustup toolchain install <版本> --profile minimal -c rustfmt -c clippy`。如果配置的 rustup 镜像上没有这个精确版本，这一条命令临时设 `RUSTUP_DIST_SERVER=https://static.rust-lang.org` 再装。提交前必须通过 `cargo fmt --all --check` 和 `cargo clippy --all-targets -- -D warnings`。
- **Swift**：使用 Xcode 自带的工具链，开启 Swift 6 严格并发检查；格式化用 `swift-format`。**需要 Xcode 27 或更新版本，并安装 Metal 工具链**（`xcodebuild -downloadComponent metaltoolchain`）：Xcode 26 的 SwiftPM 命令行只会拷贝 `.metal` 文件，不会编译它，构建脚本会因为缺少 `default.metallib` 而失败。CI 使用 `xcode-27` 镜像。`CAnyoneCore` 的 module map 不能标 `[system]`：clang 默认不校验系统模块头文件的变化，`anyone_core.h` 加字段后 Swift 增量构建会沿用旧的结构体布局，读错字段甚至崩溃（E2，2026-12-06）。
- **libghostty-vt**：使用官方预编译 xcframework 里的静态库，版本和 sha256 在 M0 的获取脚本里锁定，日常构建不需要 Zig。只有要从源码复核时才用 Zig（1.0.x 要求 0.17.x）。
- **通用**：UTF-8，LF 换行（见 `.editorconfig` 和 `.gitattributes`）；Rust 缩进 4 个空格，其余 2 个空格。

常用命令（M0 之后可用，以实际脚本为准）：

```bash
cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
cargo test
scripts/check.sh   # M0 建立：以上三条 + swift format lint、swift build/test、打包 anyOne.app
```

## 3. Git 分支与提交

- `main` 始终保持可构建、校验通过。功能和修复分支命名为 `<type>/<topic>`，例如 `feat/pty-host`、`fix/ime-candidate`。
- 提交信息遵循 Conventional Commits：

  ```text
  <type>(<scope>): <subject>

  [可选正文：为什么这样改、关键权衡]
  ```

  - `type`：`feat`、`fix`、`docs`、`refactor`、`perf`、`test`、`build`、`ci`、`chore`、`style`、`revert`
  - 推荐 `scope`：`repo`、`docs`、`arch`、`core`、`vt`、`io`、`session`、`status`、`store`、`ffi`、`daemon`、`macos`、`render`、`input`
  - 冒号后的描述以动词开头，不超过 72 个字符，末尾不加句号
- 严禁 `--no-verify`。

### PR 流程

仓库托管在 GitHub（公开，MIT 许可）。`main` 受仓库规则保护：只能通过 PR 合入，禁止强推和删除。

1. 每张派活单一个分支 `wo/<wo>`，在独立的 worktree 里开发，开发 Agent 只做本地提交。
2. 主控验收通过后，推送分支并开 PR。PR 正文写明目标、改动范围、验证命令的结果、审查结论和剩余风险。
3. CI 的 `check` 是仓库规则要求的必需检查，不通过不能合并。用 merge commit 合并，保留原子提交；合并后删除分支，清理 worktree。
4. 文档类改动也走 PR。

### Git hooks

clone 之后执行一次：

```bash
git config core.hooksPath .githooks
```

- `pre-commit`：拦截暂存区里未解决的冲突标记。
- `commit-msg`：调用 [verify-commit-msg.mjs](scripts/verify-commit-msg.mjs) 校验提交信息首行，有 `bun` 就用 `bun`，否则用 `node`。CI 的 `commits` 任务对 PR 带来的每个提交跑同一个脚本，所以绕过本地 hook 的提交也会被拦下。

## 4. 架构决策记录（ADR）

以下变更必须在 `docs/adr/` 下新增 `NNNN-title.md`，写明背景、备选方案、决策和代价：

- 进程模型、FFI 方式、守护进程协议、存储结构发生破坏性变化；
- 更换 VT 引擎、渲染方式或外壳技术；
- 改变产品边界，例如引入任何形式的编排、改写 CLI 配置。
