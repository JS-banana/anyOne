# CONTRIBUTING.md — 工程与协作规范

## 1. 目录结构

```text
anyOne/
├── crates/
│   ├── anyone-core/     # Rust 核心：会话、VT、IO、状态、存储、FFI（lib + staticlib）
│   ├── anyoned/         # 薄 PTY 宿主与协议，不依赖 anyone-core
│   └── anyone/          # statusLine 串联工具
├── apps/macos/          # Swift 外壳（SwiftPM 包）：窗口、输入、Metal 渲染；分组见下
├── scripts/             # 构建脚本、仓库脚本（提交信息校验等）
├── docs/                # 权威文档（单一真相源）
├── .githooks/           # Git hooks
└── AGENTS.md            # AI Agent 工程约束
```

- **Swift 源码分组**：`apps/macos/Sources/AnyOneApp/` 按职责分目录，`Tests/AnyOneAppTests/` 用同名子目录，新文件放进职责最近的一组。`Marks.xcassets` 留在 `AnyOneApp/` 根部（README、打包脚本和 03 引用它的路径）。

  | 目录 | 职责 |
  | --- | --- |
  | `App/` | 应用入口与委托、启动参数、更新菜单、实例标识、日志、Agent 检测与自检、系统通知与防休眠 |
  | `Shared/` | 跨组共用的主题（`Theme`）与 Agent 外观 |
  | `Terminal/` | 终端视图、键盘与鼠标输入、会话桥接、粘贴、输入法预编辑、查找栏 |
  | `Terminal/Render/` | Metal 渲染器、字形图集、调色板、字体、符号、`Terminal.metal`、`LiveTerminal` |
  | `Workspace/Model/` | 工作区快照、运行时桥、展示判定、Git 改动模型 |
  | `Workspace/Window/` | 主窗口及其扩展、顶栏、终端面板、背景、欢迎页、结束页、快捷键 |
  | `Workspace/Launch/` | 启动选择器及其状态与建议 |
  | `Workspace/Sidebar/` | 侧栏、流向与信号、子调用行 |
  | `Workspace/Panels/` | 历史、改动、活动、额度、快捷键指南等弹层及其互斥协调（`WorkspacePanels`），子调用抽屉、日志与时间线 |
  | `Companion/` | 伙伴形象、提示、气泡与概览 |
  | `Settings/` | 设置窗口、各设置页与偏好、启动预设表单 |
  | `DevTools/` | `--snapshot-ui` 与 `--render-fixture` 的离屏出图 |

- 文件命名：Rust 用 `snake_case.rs`，Swift 用 `PascalCase.swift`，文档用有序前缀或 `kebab-case.md`。
- 测试：Rust 单元测试就近放在 `#[cfg(test)]` 里，集成测试放在 crate 的 `tests/` 下；Swift 测试放在 SwiftPM 的测试 target 里。真实 CLI 录下来的字节流夹具放在 `crates/anyone-core/tests/fixtures/`。

## 2. 工具链与格式

- **Rust**：由 `rust-toolchain.toml` 锁定精确版本，首次使用时执行 `rustup toolchain install <版本> --profile minimal -c rustfmt -c clippy`。如果配置的 rustup 镜像上没有这个精确版本，这一条命令临时设 `RUSTUP_DIST_SERVER=https://static.rust-lang.org` 再装。提交前必须通过 `cargo fmt --all --check` 和 `cargo clippy --all-targets -- -D warnings`。
- **Swift**：使用 Xcode 自带的工具链，开启 Swift 6 严格并发检查；警告即错误（三个 Swift target 都开了 `treatAllWarnings(as: .error)`）；格式化用 `swift-format`。**需要 Xcode 27 或更新版本，并安装 Metal 工具链**（`xcodebuild -downloadComponent metaltoolchain`）：Xcode 26 的 SwiftPM 命令行只会拷贝 `.metal` 文件，不会编译它，构建脚本会因为缺少 `default.metallib` 而失败。CI 使用 `xcode-27` 镜像。`CAnyoneCore` 的 module map 不能标 `[system]`：clang 默认不校验系统模块头文件的变化，`anyone_core.h` 加字段后 Swift 增量构建会沿用旧的结构体布局，读错字段甚至崩溃（E2，2026-12-06）。
- **格式化配置**：`.swift-format` 是完整配置，因为 `rules` 里没列出的规则不会沿用默认值（实测）。它以 `swift format dump-configuration` 的输出为底，只改了 `NeverUseForceTry` 和 `NeverUseImplicitlyUnwrappedOptionals` 两条（开启）。升级 Xcode 后先对比新的 `swift format dump-configuration` 与 `.swift-format`，再决定是否同步新增的规则。Rust 侧在根 `Cargo.toml` 的 `[workspace.lints.clippy]` 里禁用 `dbg!`、`todo!`、`unimplemented!` 和没有 `// SAFETY:` 的 `unsafe` 块。
- **一键格式化**：`scripts/format.sh` 依次执行 `cargo fmt --all` 和 `swift format format --in-place --recursive apps/macos`；提交前跑一次，`scripts/check.sh` 只检查不改写。
- **日志（Swift）**：所有 `Logger` 和 `OSSignposter` 只在 `apps/macos/Sources/AnyOneApp/App/Log.swift` 的 `Log` 命名空间里创建，不在别处直接 `Logger(...)`。subsystem 固定为 bundle id `dev.anyone.app`，category 按模块命名（如 `TerminalInput`）。插值默认私有；常量、枚举、状态码和计数显式标 `privacy: .public`，输入、路径、命令和终端文本等用户内容保持默认，signpost 同样不记录终端内容。Rust 核心不写 stderr，用 `diag::report` 记录阶段、错误类别和 errno（规则见 03 §10），App 写入 `Log.core`。查看：`log stream --predicate 'subsystem == "dev.anyone.app"'`；性能区间（`BindToFirstFrame`、`DrawFrame`）用 Instruments 的 os_signpost 查看。
- **libghostty-vt**：使用官方预编译 xcframework 里的静态库，版本和 sha256 在 M0 的获取脚本里锁定，日常构建不需要 Zig。只有要从源码复核时才用 Zig（1.0.x 要求 0.17.x）。
- **通用**：UTF-8，LF 换行（见 `.editorconfig` 和 `.gitattributes`）；Rust 缩进 4 个空格，其余 2 个空格。

首次构建先安装完整工具链。全量检查使用 Python 3 标准库、macOS 自带工具和一次性更新密钥。[更新验签](scripts/verify-update.mjs)复用提交钩子所需的 Node.js 或 Bun，使用内置的 Ed25519 支持。开发包无需安装 Sparkle 或配置签名密钥。

```sh
scripts/check.sh --quick   # 日常：格式、Clippy、Rust 测试、C 头校验、Swift 构建与测试
scripts/check.sh           # 完整：另加打包、LaunchServices、启动保护和签名分发冒烟
```

PR 的 CI 跑 `--quick`，推到 `main` 后跑完整版，通过后才进入草稿任务。改打包、更新、守护进程启动或发布流程时，本地也跑完整版。脚本自建短路径的临时 `ANYONE_HOME`，退出时清理。完整版才生成检查包。检查包 `build/check/anyOne.app` 和日常构建 `build/anyOne.app` 分开。试用请用以下命令单独指定目录，确认窗口标题带有测试 PID。从访达直接打开检查包会进入日常工作区。

```sh
work=$(mktemp -d /tmp/ah.XXXX) &&
  ANYONE_HOME="$work" build/check/anyOne.app/Contents/MacOS/anyOne
```

用 `--snapshot-ui` 和 `--render-fixture` 对照外观时，两种命令都可附加 `--appearance dark|light|dark-contrast|light-contrast`（四选一，默认 `dark`）。离屏图使用给定的配色，不写入日常实例的设置。终端夹具会保留程序指定的真彩色，因此应同时核对按浅色环境启动的 CLI 样本。

改动前后比对离屏图：分别在两个构建上用新的临时 `ANYONE_HOME` 出图到不同目录，再运行 `swift scripts/compare-snapshots.swift <改动前> <改动后>`。脚本按解码后的像素逐张比较，有差异、缺图或没有可比的图时退出码为 1。出图时固定时区（UTC+8）和关于页的构建提交号，语言区域和日历跟随本机（按简体中文、公历的环境出图）。已登记的动态区会单列为 `known`，目前只有一处：设置窗口侧栏的主文字色会随时间在两种状态间切换，外观页的主题勾选标记和启动预设列表边缘随之变化。只有侧栏内的变化像素在 15,000 到 17,000 之间、通道差不超过 16，且其余变化都落在对应页面的这两处时才算 known，其他任何变化仍按差异报告。遗留风险：抖动出现的那次比对里，侧栏内同时发生的小幅（不超过 16 级）变化会被一起归为 known，改动设置侧栏的切片要人工查看这几张图。同一构建、同一次出图中途也会切换，推测与侧栏 vibrancy 随桌面背景着色有关，出图代码无法固定。`--render-fixture` 输出的 PNG 在描述字段里记录输入的 SHA-256、网格、字号、字体、缩放和配色，比对前先确认两边一致。

只构建日常开发版可运行 `scripts/fetch-ghostty-vt.sh && scripts/bundle-app.sh`。打包前先校验生成头、签名和资源。目标仍有进程在使用时不覆盖，保留原包和会话。应用退出后，`anyoned` 仍可能持有会话。

发布元数据测试可单跑 `python3 -B scripts/test_release.py`。涉及分发和更新时，按[发布说明](docs/releasing.md)验证候选和升级路径。里程碑另跑 `scripts/soak.sh --out <独立文件>`，默认四小时，增长达到 5% 即失败。十分钟以内的短跑只能验证负载和采样，不能得出稳态结论。

### 调试

调试包 `scripts/bundle-app.sh --debug` 输出 `build/debug/anyOne.app`：Swift 用 debug 配置，Rust 仍按 release 优化但带行表（`line-tables-only`），使用独立的 `build/debug/rust` 与 `build/debug/swift`，不影响日常包、检查包和分发包。按上面的方式用临时 `ANYONE_HOME` 启动，再用 `lldb -p <PID>` 或 Xcode 的 Debug → Attach to Process 附加。Rust 帧有文件和行号，但优化后的局部变量常常看不到。

用 Xcode 打开 `apps/macos/Package.swift` 直接运行前：

- 先执行 `scripts/fetch-ghostty-vt.sh && cargo build --locked --release --target-dir target --workspace`，Swift 包链接的是 `target/release/libanyone_core.a`。改了 Rust 要重新构建它。
- scheme 的 Run 环境变量必须设 `ANYONE_HOME` 为短的临时目录，否则会进入日常工作区。
- 未打包运行时没有 `Contents/Helpers/anyoned.app`，核心只连接同一 `ANYONE_HOME` 下已在运行的守护进程，不会自己拉起；守护进程要等新建会话时才启动。需要会话时，先用调试包在同一目录新建一个 Shell 会话，再退出调试包（守护进程和会话保留，释放工作区独占锁），然后运行 scheme；或者直接附加调试包。

性能区间与日志按上面的“日志”约定，用 Instruments 的 os_signpost 或 Logging 模板，按 subsystem `dev.anyone.app` 过滤。单跑测试：`swift test --package-path apps/macos --filter <套件或测试名>`，`cargo test --locked -p <crate> <测试名片段>`（ignored 的基准加 `-- --ignored`）。两者都要先把 `ANYONE_HOME` 指向临时目录。Swift 测试链接 release 静态库，涉及守护进程的用例也只用同一配置的 `release/anyoned`，单跑前先执行 `cargo build --locked --release --target-dir target --workspace`（只跑过 `cargo test` 时只有 debug 产物）。

## 3. Git 分支与提交

- `main` 始终保持可构建、校验通过。每个切片从最新 `main` 拉出 `wo/<slice>`，在独立工作树中开发。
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

1. 由用户指定的主控（见 [04 执行计划](docs/04-roadmap.md)）负责开发、验收和提 PR，文档同样走 PR。子代理只做本地提交。
2. PR 正文简要写目标、改动、验证和剩余风险；做过独立审查的写上结论。
3. 合入权限与条件见 [AGENTS.md §5](AGENTS.md)：常规流程与严格流程的区别、哪些改动需要另一模型审查都在那里。主控核对后用 merge commit 合并，缺项时保留 PR 并通知用户。

### Git hooks

clone 之后执行一次：

```bash
git config core.hooksPath .githooks
```

- `pre-commit`：拦截暂存区里未解决的冲突标记；按暂存内容（不是工作区）检查格式，Rust 用锁定工具链的 `rustfmt --edition 2024`，Swift 用暂存的 `.swift-format` 执行 `swift format lint --strict`。不通过时运行 `scripts/format.sh` 后重新暂存。
- `commit-msg`：调用 [verify-commit-msg.mjs](scripts/verify-commit-msg.mjs) 校验提交信息首行，有 `bun` 就用 `bun`，否则用 `node`。CI 的 `commits` 任务对 PR 带来的每个提交跑同一个脚本，所以绕过本地 hook 的提交也会被拦下。

## 4. 架构决策记录（ADR）

以下变更必须在 `docs/adr/` 下新增 `NNNN-title.md`，写明背景、备选方案、决策和代价：

- 进程模型、FFI 方式、守护进程协议、存储结构发生破坏性变化；
- 更换 VT 引擎、渲染方式或外壳技术；
- 改变产品边界，例如引入任何形式的编排、改写 CLI 配置。
