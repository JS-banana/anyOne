# One 的工作区交互与 anyOne 的取舍

2026-12-15，macOS Apple Silicon。对照 One 0.2.0（构建 8）和 anyOne 0.1.10（构建 109）。本文记录观察和判断。实现约束见 [03 §3.1、§8](../03-architecture-spec.md)，开发顺序见 [04](../04-roadmap.md)。

从普通 Shell、分屏和多 Agent 共同设计整窗时，先看[终端工作区设计参考](terminal-workspace-design.md)。下文保留侧栏取舍与测量证据。

## 从一次切换看侧栏

用户正在看一段终端输出。另一个项目的 Agent 等待确认，还有两个任务在跑。此时最有用的三个信息是当前会话、等待原因、其他任务是否还在继续。只显示一个最紧急的数字，会把其余活动藏起来。为此展开所有项目，又容易丢失刚才阅读的位置。

在 [One 官网的示范工作区](https://one.stormzhang.ai/)中，收起侧栏后，指针移到左缘色条会出现五条运行任务。选择 Codex 后主区切换，移开指针后列表收回，侧栏保持收起。另一次试用中，从项目打开文件改动，再点提示词历史，右边的面板换成当前会话的记录。两次操作都保留了工作区。

anyOne 借鉴这条短路径。展开时按类别直接定位，收起时从顶栏点开活动列表。避免在终端边缘设置悬停触发区，让首列继续响应选区、滚动和 TUI 鼠标事件。列表只需要已有快照中的会话标识、标题、工具、项目和状态。仅移动高亮不改变终端焦点目标、不恢复会话、不清未读。状态变化时按会话身份保留高亮，原目标消失时取消高亮。

| 设计问题 | 对照依据与判断 |
| --- | --- |
| 标识和导航点挤在一起 | 0.1.10 的伙伴按钮高 36pt，拱顶在第 38pt，圆点点击区高 14pt。在正中位置，两者纵向重合约 5pt。240pt 宽度排 16 个点时，每点点击宽度只有约 11.3pt。几何上存在冲突，未测误点率。详见原版[头部](https://github.com/JS-banana/anyOne/blob/987771b/apps/macos/Sources/AnyOneApp/WorkspaceSidebar.swift#L159)和[拱桥](https://github.com/JS-banana/anyOne/blob/987771b/apps/macos/Sources/AnyOneApp/SidebarSignal.swift#L81)。 |
| 如何给标识留白 | 按 2× 截图估算，One 的侧栏约 303pt，首个项目从标题栏下约 197pt 开始。宽度接近 anyOne 的默认值，但同样放入全部入口会占去两行多的会话空间。比较两档头部后，选择把空间留给原有的「a 精灵」、可点击的点和活动按钮。保留隐藏伙伴的设置。 |
| 窄栏保留什么 | 添加项目用文件夹加号，新建会话用项目行加号，终端独立。窄栏先保留项目名，分支可从提示和辅助功能读取。点击目标参考 [Apple 的 macOS 控件尺寸建议](https://developer.apple.com/design/human-interface-guidelines/accessibility)，用栏宽决定是否按状态合并。 |
| 同一个父会话有两种活动 | 例如父会话已完成未读，仍有一个子调用在跑。两类计数都应该能找到它。浮层只列一次，以优先状态说明为何值得查看。项目折叠时仍保留子调用告警。 |
| 是否常驻图标栏 | One 安装包的本地化资源区分显隐、56pt 紧凑栏、拖动吸附和右侧按 Agent 分组的提醒条。对比稿里，同一项目两条 Claude 会话容易只剩相同图标，需再辨认序号或悬停看标题。先保留完整侧栏和收起态列表。 |

## 动效与性能

[早期原型](../assets/ui-prototype-reference.jpeg)和用户提供的新版截图都用弧线串起品牌与工作区。One 的资源里有动效密度、静态省电和完成时的短提示。网页的左缘浮层、截图中的天气背景、安装包里的右侧提醒配置来自不同证据，不能拼成一条已验证的桌面操作路径。

anyOne 已有三种独立反馈。底色表示选中，运行时青色亮段沿线移动，等待时琥珀色静止。新请求只指向一次，之后靠文字和颜色传达。关键是让用户在看代码时能判断哪条状态发生变化，且在关闭动效后仍能找到同一目标。参见 [Apple 动效指南](https://developer.apple.com/design/human-interface-guidelines/motion)和[减少动态效果的验收建议](https://developer.apple.com/help/app-store-connect/manage-app-accessibility/reduced-motion-evaluation-criteria)。

| 层 | 对 One 的核对 | anyOne 的选择 |
| --- | --- | --- |
| 外壳与绘制 | [官网分层图](https://one.stormzhang.ai/#exploded)介绍 Rust、GPUI、Ghostty VT 和 GPU 绘制。安装包主程序的依赖标识有 GPUI 0.2.2 和 libghostty。短时栈采样可见 CVDisplayLink 和 Metal 命令提交。 | 继续用 AppKit / SwiftUI 和 Core Animation。终端独立走 Metal。此前两轮底色合成试验的 GPU 帧时中位数分别增加 9.0% 和 7.1%，继续保持终端不透明。见 [ADR-0006](../adr/0006-swift-shell-rust-core-and-pty-host.md)。 |
| PTY 与状态 | 安装包含 one-hook 和 portable-pty 0.9.0 标识，运行中的主进程打开了 PTY master。未验证 Hook 的安装方式、进程退出后的接管或回放策略。 | anyoned 持有 PTY 和字节环。Rust 维护协议状态和增量转录。Swift 消费现有快照，不为导航增设计时器、读屏或写 CLI 配置。 |
| 数据与指标 | 发现 rusqlite 0.39.0 标识及 one.db、usage-index.db 和对应的 WAL 文件句柄。未读取数据库内容，无法据此确认索引字段及写线程数量。 | 复用状态摘要。仅系统采样变化时继续走[独立指标更新](../../apps/macos/Sources/AnyOneApp/WorkspaceRuntime.swift)，不重算会话列表。 |

**测量边界。** 桌面观察只读检查已安装包的版本与依赖标识、进程和文件句柄。用 macOS 的 `top` 取 One 主进程约一分钟，排除第一条初始化值，48 个样本的 CPU 中位数为 12.6%，第 95 百分位为 15.6%。另一次 3 秒 `sample` 记录的物理占用为 121.1 M。当时有 agy 子进程，样本不含该子进程。窗口可见性、特效开关与输出负载未控制，不能用来比较两款应用或估计特效开销。官网的刷新率、启动与遮挡指标没有独立复测。桌面窗口未能直接操作，交互证据限于官网演示和用户截图。

## 后续验证

- 通过现有 `--snapshot-ui` 检查 `sidebar-narrow`、`sidebar-standard`、`sidebar-wide`、`sidebar-bridge-*`、`activity-toolbar`、`activity` 和 `isolated`。前台分别验证输入法组字、滚动、同名会话、活动消失、连续按键、遮挡和低电量。静态图不能证明焦点、帧率或能耗。
- 文件详情进入下一阶段前，先确认 Git 摘要范围。[采集](../../crates/anyone-core/src/state/git_changes.rs)使用项目根目录，[顶栏](../../apps/macos/Sources/AnyOneApp/WorkspaceTitleBarContent.swift)的分支取自项目，而访达路径优先取会话工作目录。多 worktree 时需明确区分，避免把目录名或项目根分支当成当前工作树的实际分支。
- 统计趋势和多终端预览按[路线图](../04-roadmap.md)单独评估。预览不应唤醒休眠会话。四小时内存增长仍按原口径独立跟踪。远程控制和代答审批不在本次范围。
