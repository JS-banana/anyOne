# 2026-12-13 工作区评议

主控先封存草案，Claude Opus（xhigh）和 agy Carbon（high）再分别看同一组八张合成界面，从多终端使用、Mac 交互、性能和无障碍三个角度评议。两份回复互不可见。截图取自不同切片，意见须结合代码和前台核验。

| 来源 | 建议与取舍 |
| --- | --- |
| 主控 | 优先让用户看到输入目标、下一项待处理任务和关闭的后果。保留跨项目总览，调用上下文交给发起方 |
| Claude | 采纳快捷定位、区分进程和本轮、写明重开的结果。会话紧凑度先从命名和去重复信息入手 |
| Carbon | 采纳主会话编号与子调用分离、动作和确认文案一致、区分终端与临时 Agent。保持额度来源与时效可查 |

单项目视图和全屏切换器都要牺牲一部分跨项目可见性。沿用用户指定的伙伴、流线和顶栏额度，提供静态反馈与主动定位。子调用不占主会话序号，详情浮层不改终端列宽，历史已有方向键和回车。这些以实测为准。

交互细节参考 Apple 对[侧栏层级](https://developer.apple.com/design/human-interface-guidelines/sidebars)、[反馈动效](https://developer.apple.com/design/human-interface-guidelines/motion)与[应用快捷键](https://developer.apple.com/design/human-interface-guidelines/keyboards)的建议。只给高频动作增加按键，深层调用按需展开，提醒可以静止。

本机材料在 `.tmp/coord/companion/product-findings.md` 和 `.dispatch/product-20261213-1155.*.result.md`。
