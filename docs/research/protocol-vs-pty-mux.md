# 架构范式深度对比：协议化集成（ACP / JSON-RPC）vs 终端多路复用托管（Herdr / Rex / OSC 7501）

本文档深入剖析本地多 Coding Agent 调度客户端的两条主流技术路线，重点回答两者在**状态同步、权限审批拦截、多会话并发控制**上的底层实现差异，梳理 **`PTY + OSC 7501` 的真实能力边界**，并给出场景选型指南与**正交混合架构**设计准则。

---

## 一、两条路线的技术底细与代表实现

### 1. 路线 A：协议化无头集成（ACP / JSON-RPC / SDK）
- **核心思想**：绕过各 CLI 为人类设计的表层终端 TUI，由本地守护进程作为 Headless Host，通过双向结构化协议（`stdio` JSON-RPC 2.0 / JSONL / 官方 SDK）直连底层 Agent Harness，统一接管状态机、工具审批与界面渲染。
- **典型代表与协议矩阵**：
  - **T3 Code / Zed Agent Panel / `anyOne`**：服务端独占会话与 Worktree，客户端消费归一化事件流；
  - **四大主力原生协议**：Claude Code（Agent SDK / 双向 `stream-json` + `--permission-prompt-tool stdio`）、Codex（`codex app-server --listen stdio://`）、Antigravity（`agy acp --stdio --process-per-session` / `stream-json`）、Pi（`pi --mode rpc`）。

### 2. 路线 B：终端多路复用托管（Herdr / Rex / Otty / cmux + `OSC 7501`）
- **核心思想**：内置终端多路复用器与 VT 解析器（如 `libghostty-vt`），在真实伪终端（PTY）中运行原生交互式 CLI TUI；下行向 PTY `stdin` 发送文本或按键序列，上行解析终端字节流中的 **OSC 7501** 转义序列（辅以外部 Hooks 或屏幕正则抓取）感知运行状态。
- **代表项目实查**：
  - **Herdr (`herdrdev/herdr`, Rust, Apache-2.0)**：`herdr-core` 守护进程通过 `portable-pty` + 内嵌 `ghostty-vt` 托管窗格，暴露 Unix Socket JSON API（`agent.prompt --wait`、`pane.read`、`agent.send_keys`）。状态感知采用**三层拼凑**：① Socket 显式上报 / `OSC 7501`；② 向 `~/.claude`、`~/.codex`、`~/.gemini` 注入全局 Hooks；③ 维护针对各 CLI TUI 的正则屏幕检测清单（如 `src/detect/manifests/claude.toml`，仅该单文件在 3 个月内就迭代 10 次以追赶 Claude TUI 样式微调）。
  - **Rex (Superlogical, Mitchell Hashimoto)**：基于 `libghostty` 的 C/S 架构原生终端与多路复用器，提供 `rex run --wait`、`rex send`、`rex capture`，是 **`OSC 7501`（程序状态协议）** 与 **`OSC 7577`（带每 PTY 随机 Token + HMAC-SHA256 签名的防注入会话恢复协议）** 的提出者。
  - **Otty / cmux**：原生 GPU 终端壳，通过 `OSC 7501` + 全局 CLI Hooks 驱动侧栏状态灯、收件箱通知与 `OSC 88` 会话恢复。

### 3. `OSC 7501`（Program Status Protocol, rev 0.4）协议解剖
```text
上报语法：ESC ] 7501 ; state=<state>(:key=value)* ST
探测语法：ESC ] 7501 ; ? ST
终端应答：ESC ] 7501 ; ? : states=idle,working,done,blocked,error : kinds=permission,question,auth ST
```
- **核心载荷**：必填 `state`（`idle` | `working` | `blocked` | `done` | `error` | `clear`），可选 `id`（支持 `/` 层级路径，单终端上限 256 条）、`progress`（0–100）、`kind`（`permission` | `question` | `auth`）、Base64 编码的纯文本 `title`（≤192B）与 `msg`（≤2048B），整包硬上限 **4096 字节**。
- **现实生态现状**：目前多数主流 CLI 尚未全量默认内置完整的 `OSC 7501` 生命周期输出，实际工程仍高度依赖宿主向各 CLI 全局配置注入外部 Hook 脚本向 `/dev/tty` 打印该序列。

---

## 二、三大核心维度的底层实现差异对比

| 核心维度 | 路线 A：协议化集成（ACP / JSON-RPC） | 路线 B：终端多路复用托管（PTY + OSC 7501） |
| :--- | :--- | :--- |
| **1. 状态同步粒度** | **全量结构化语义流**：精确区分 `thinking_delta`、`text_delta`、`tool_call`（工具名、结构化入参、执行耗时、返回结果）、行级 `unifiedDiff`、明确结束原因与权威 Token 用量 | **粗粒度状态信号灯**：`OSC 7501` 仅通告 5 种宏观状态 + ≤2KB 纯文本提示；无推理块边界、无工具调用结构、无代码 Diff、无 Token 账单 |
| **历史回放与结果提取** | 事件落库 SQLite，切换节点 `< 32ms` 无损重放；回合结束直接获得干净 Markdown 结论文本 | 主流 CLI TUI 使用 **Alternate Screen（备用屏幕）**，`rex capture`/抓屏只能拿当前可见一屏；Herdr 甚至只能在 `idle` 时模拟鼠标滚轮翻页抓历史，混杂 UI 边框与软换行截断 |
| **2. 权限审批拦截** | **双向挂起回调（确定性拦截）**：工具执行前协程挂起（如 `canUseTool`、`requestApproval`、`session/request_permission`），Daemon 可基于精确路径与命令 AST 做 `worktree_auto` 自动放行或冒泡审批 | **单向告警（被动观察）**：`OSC 7501` 无法反向回传审批结果！要么切回终端手敲，要么靠 `send-keys` 盲注按键（选项序号变动或弹窗超时消失即导致误敲回车执行危险操作） |
| **3. 多会话并发开销** | **极轻无头管道**：每会话仅为无头子进程 + `stdio` 流，无虚拟屏幕矩阵与高频排版开销，支持空闲进程无感休眠与 `sessionId` 热恢复 | **重资源栈**：每会话需持有 `PTY fd + Shell + TUI 进程 + 内存 VT 细胞网格 + 渲染画布`，多路刷屏重绘 CPU/内存开销显著 |
| **下行调度与父子编排** | JSON 参数或本地文件路径直传，任意长度多行文本 100% 原子准确送达，天然支持有界等待与中途 `steer` | 往 PTY `stdin` 注入多行 Prompt 面临 **Bracketed Paste 时序吞回车、Windows ConPTY 突发粘贴切分误提交、macOS `MAX_CANON` 单行截断、崩溃后 SGR 鼠标模式泄漏** 等底层深坑 |

---

## 三、`PTY + OSC 7501` 方案的 7 条真实边界与痛点

1. **本质是「单向状态灯」，不是「双向控制面」**：Mitchell Hashimoto 设计 `OSC 7501` 的初衷就是让终端标签栏知道“里面跑的程序忙不忙、卡没卡”，它从协议定义上就不承担下发结构化指令、回复审批决策、中断单轮生成或切换模型的工作。
2. **高度依赖侵入式全局 Hooks 与脆弱屏幕正则兜底**：为了补足 `OSC 7501` 缺失的 `session_id`、Prompt 与工具信息，路线 B 工具普遍被迫修改用户的 `~/.claude/settings.json`、`~/.codex/hooks.json` 等全局配置，甚至维护追赶 CLI TUI 改版的正则匹配表。
3. **安全策略两难（审批瘫痪 vs Yolo 裸奔）**：由于无法在后台对 PTY 内的工具调用做细粒度路径/命令级自动策略裁决（如“Worktree 内写文件放行，跨目录拦截”），许多基于 PTY 的多 Agent 工具被迫默认注入 `--dangerously-skip-permissions` 全权放行。
4. **Alternate Screen 历史黑盒与上行脏文本**：在「主控派发子会话并汇总对比双盲方案」场景下，主控需要读取子会话干净完整的方案或回执，而从 PTY 屏幕缓冲区提取去除了 TUI 装饰框、折行与进度条的纯净文本极度不可靠（连 Herdr 和 Orca 官方文档都建议长输出改写临时文件）。
5. **下行 `stdin` 键入竞态难以根除**：当目标 TUI 正在重绘、弹出未预期提示框或处于特殊 Raw Mode 时，程序化注入文本 + 延迟回车极易出现吞字、提前提交半截指令或误点确认。
6. **嵌套多路复用透传折损**：在 `tmux` / Zellij 内部运行时，`OSC 7501` / `OSC 7577` 需额外包裹 DCS Passthrough 才能穿透，兼容性链路长。
7. **多端与纯原生 UI 演进受阻**：如果核心业务绑定在 PTY 画面上，无论是当前 Tauri 端还是未来 `apps/macos-swift` 原生端，都必须捆绑一套重型终端渲染引擎（`xterm.js` 或 `libghostty`），且移动端/Web 端极难获得一致的结构化阅读与批注体验。

---

## 四、场景选型矩阵与「正交混合架构」结论

### 1. 什么场景该选哪条路？

- **适合选「终端多路复用托管（PTY + OSC 7501）」的产品**：
  - 本质想做**下一代极客终端模拟器**（替代 iTerm2 / tmux）：用户习惯亲手在每个分屏里操作各家原汁原味的 CLI TUI，核心诉求是“多开分屏 + 远程 SSH 保活 + 哪个窗格停了亮个灯提醒我切过去敲键盘”（如 Rex、Otty、cmux、Herdr）。
- **适合选「协议化无头集成（ACP / JSON-RPC）」的产品**：
  - 本质想做**主控统领的多 Agent 自动化研发工作台**（如 **`anyOne`**）：用户 95% 时间只与主控单点对话（说需求、拍板方案），背后由控制面自动驱动跨模型双盲方案、派活单并发开发、`worktree_auto` 细粒度安全放行、结构化方案/Diff 审阅与有界审查上线流水线，且要求低内存、零全局配置污染、支持平滑演进至纯原生 Swift UI。

### 2. 是否存在混合架构？如何设计才不会“两边踩坑”？

业界实践证明，**存在高价值的混合架构，但唯一正确的混合方式是「职责正交分层」，绝不是「用 PTY 跑编排子 Agent」**：

- **推荐的正交混合模式（主干协议化 + 伴生观测终端可选）**：
  1. **编排主干层（100% 路线 A 协议化无头引擎）**：`anyOne` 的主控、参谋、派活单 Worker 与 PR 审查员全部走原生结构化协议（Claude SDK/`stream-json`、Codex `app-server`、`agy acp`、`pi --mode rpc`）+ 本地 `artifacts/` 文件交换。这样主核心彻底免疫 PTY 输入竞态、Alternate Screen 丢历史与审批失控问题。
  2. **伴生工具层（按需正交隔离）**：
     - **首版（最轻最稳）**：通过 `worktree.openExternal` 一键在用户已装的外部主力终端（如 Otty / Ghostty）打开对应 Worktree 跑交互式调试；
     - **远期可选扩展（正交伴生通道）**：若后续确实需要接入某个**完全没有协议接口的纯 TUI 长尾工具**，或在界面底部挂一个看 Dev Server 的小窗格，在 Daemon 中将其作为独立的 `CompanionPty` 通道隔离管理——解析 `OSC 7501` 仅用于点亮状态灯；一旦收到 `state=blocked`，**严禁控制面自动 `send-keys` 代按确认**，只允许展开终端视图由人工按键，且禁止将同一会话在协议通道与 PTY 通道间混写。
