# AGENTS.md

anyOne 是原生 macOS 多 Agent 终端工作台：Swift 外壳 + Rust 核心 + `anyoned` PTY 守护进程。参与研发的 AI Agent 都要遵守本文件。

## 1. 项目现状

核心功能（多会话、守护进程与恢复、状态与通知、子调用观察、额度、签名更新）已完成，main 上是日常可用的版本。新功能只做用户在对话中给出的范围。以代码和下列文档为准；旧方案归档在标签 `archive/docs-v1`，不作为依据。

### 仓库地图

```text
anyOne/
├── crates/
│   ├── anyone-core/              # Rust 核心：全部业务逻辑，编成静态库链接进 App（模块约束见 03 §2.2）
│   │   ├── src/vt/               # libghostty-vt 封装：终端回调、渲染帧、键盘与鼠标编码、选区、查找、模式恢复
│   │   ├── src/io/               # 单 IO 线程：kqueue、守护进程客户端、挂接回放与重连
│   │   ├── src/state/            # state 线程：工作区、状态机、启动与恢复、关闭与历史、子调用、转录与摘录撤回、git 改动、伙伴事件
│   │   ├── src/store/            # SQLite：表与迁移、额度、转录游标
│   │   ├── src/agents/           # 各家 CLI 的启动与恢复参数、厂商 ID、标题与用量解析、按需主转录摘录、tap 注入
│   │   ├── src/observe/          # libproc 观察：进程树、子调用识别、前台进程、系统指标
│   │   ├── src/env/              # 登录 shell 环境水合与缓存
│   │   ├── src/git/              # 只读 Git 探测、工作树清单、单文件预览与统一差异
│   │   ├── src/ffi/              # 给 Swift 的 C ABI；头文件生成到 include/anyone_core.h
│   │   ├── src/profile.rs        # 启动预设的校验、分词、预览与建议
│   │   └── tests/                # 集成测试；fixtures/ 是脱敏的真实 CLI 字节流与转录
│   ├── anyoned/                  # 守护进程：pty.rs、ring.rs（字节环）、protocol.rs、server/（服务循环）
│   └── anyone/                   # anyone tap：串联用户的 statusLine，投递额度与费用
├── apps/macos/                   # Swift 外壳（SwiftPM 包）
│   ├── Sources/AnyOneApp/
│   │   ├── App/                  # 入口与委托、启动参数、更新菜单、实例标识、日志、Agent 检测、通知与防休眠
│   │   ├── Terminal/             # 终端视图、键盘、鼠标、粘贴、输入法、查找栏；Render/ 是 Metal 渲染器
│   │   ├── Workspace/Window/     # 主窗口、顶栏、终端面板、欢迎页、结束页、快捷键
│   │   ├── Workspace/Sidebar/    # 侧栏、连线与信号、子调用行
│   │   ├── Workspace/Panels/     # 历史、活动、额度、改动与只读摘录，单文件预览与 Diff、子调用抽屉与时间线
│   │   ├── Workspace/Launch/     # 项目启动选择器、预设草稿、悬停与键盘导航
│   │   ├── Workspace/Model/      # 工作区快照、运行时桥、展示判定
│   │   ├── Companion/            # 小卷像素舞台、项目引导、提示与「此刻」面板
│   │   ├── Settings/             # 设置窗口各页、伙伴外观与启动预设表单
│   │   ├── Shared/               # 主题、Agent 外观、搜索框、按钮与动效
│   │   ├── DevTools/             # --snapshot-ui、--render-fixture 离屏出图
│   │   └── Marks.xcassets/       # 应用与 Agent 图标（打包脚本引用此路径）
│   └── Tests/AnyOneAppTests/     # 与 Sources 同名分组；TestSupport/ 是测试辅助
├── scripts/                      # check.sh、format.sh、bundle-app.sh、发布（release.py 等）、浸泡 soak.sh
├── docs/                         # 01 产品方向、03 架构规范、adr/、releasing.md
├── .github/workflows/            # ci.yml（检查与发布草稿）、publish.yml（手动公开发布）
├── .githooks/                    # pre-commit 格式检查、commit-msg 校验
└── .tmp/（不入库）                # 本机进度文件 handover/PROGRESS.md 与配置哈希脚本
```

新文件放进职责最近的目录；目录或职责变了，同步这棵树。

**必读**：接入或启动 CLI 前读 03 §9 与 §4.2；改 IO、渲染、git 探测前读 03 §8。

## 2. 硬约束

1. **只托管，不编排**：不派活，不拦截或代答 Agent 的审批；Agent 之间的调用由它们自己完成，产品只观察（03 §7）。
2. **不写 CLI 配置**：不改 `~/.claude`、`~/.codex`、`~/.gemini`、`~/.pi`，不在用户仓库留文件；只通过启动参数、环境变量、终端协议应答和只读读取转录接入（03 §10）。
3. **业务逻辑只在 Rust 核心**：Swift 只做界面、输入和渲染；`anyoned` 不做 VT 解析、状态判断、SQLite、git（03 §1）。
4. **状态只来自协议和进程**：禁止读屏识别状态，禁止为应答 Agent 的提示而合成按键（03 §5）。

## 3. 开发约定

- **最小完整实现**：优先用标准库、系统能力和已有模块，不写没有调用方的抽象或配置项。性能纪律以 03 §8.1 为准。
- **实测优先**：CLI 参数、协议行为和库能力的结论要有 `--help`、文档或实验输出作证据；CLI 升级后先复核 03 §9。
- **验证**：日常跑 `scripts/check.sh --quick`；改打包、更新、守护进程启动或发布流程时跑完整的 `scripts/check.sh`。界面改动附 `--snapshot-ui` 离屏图。
- **测试隔离**：测试不读写真实的 `~/.anyone` 或 CLI 配置，用短路径的 `ANYONE_HOME` 临时目录（socket 路径 ≤ 104 字节）。实测真实 CLI 前后用 `.tmp/coord/cfghash.sh` 比对配置哈希；发现可能写入真实配置时立即停下报告。
- **文档**：架构变了同步 03，目录或模块变了同步仓库地图与 03 §2.2，重大方向变化写 ADR；同一细节只写一处。
- **Git**：Conventional Commits，原子化提交，严禁 `--no-verify`。

## 4. 流程与合入

- **主控**由用户在对话中指定，负责实现或委派、验收与合入。产品决定、硬约束或 ADR 变更、超出批准范围的事交给用户。
- **工作树**：每片从最新 `main` 建 `../anyOne-wt/<slice>`，分支 `wo/<slice>`，不动主检出和他人的改动。
- **测试实例与真实 CLI**：前台检查只在独立 `ANYONE_HOME` 的测试实例里做，只操作带测试标识的窗口，守护进程用 `lsof -t "$ANYONE_HOME/run/anyoned.sock"` 定位，禁止按进程名或 bundle ID 操作。真实 CLI 只在已信任的测试目录运行，输入前看清屏幕，不代答信任、升级或登录。
- **审查**：涉及并发与 IO 线程、守护进程协议、FFI 或快照布局、存储迁移、进程与信号、安全与隐私的改动，由不同于开发者的模型在被审 SHA 的 detached worktree 只读审查一轮（默认 codex `gpt-6.3-astra`，开发者用它时改用 `gpt-6.2-sol`），只修阻断问题。其余改动主控自审。发版前或用户要求时加严。
- **合入**：只能经 PR，禁止直推 `main`。范围已批准、本地验证完成、需要的审查无阻断、CI `check` 与 `commits` 通过、PR 头就是验收的提交时，主控用 merge commit 合并，否则停在 PR 通知用户。合入后删远端分支、同步 `main`、清理工作树、更新进度文件。
- **偶发失败**：与本次改动无关、单跑能过的测试失败记进进度文件，不阻塞合入；CI 因此失败时重跑一次。
- **委派**：子代理只在指定工作树内本地提交，不碰 CLI 配置，不推送、开 PR 或合并；推送与合并权限不下放。CLI 派活用 agent-dispatch skill。
