# 2026-12-13 工作区评议

主控先封存草案，Claude Opus（xhigh）和 agy Carbon（high）分别从多终端使用、Mac 交互、性能与无障碍三个角度评议，互相看不到回复。第一组是八张分支截图，第二组是同一整合版的十个场景。图片只用合成数据。第二组 Carbon 首次超时，缩小相同图片、缩短回答后重试成功。

| 来源 | 采纳与取舍 |
| --- | --- |
| 主控 | 优先说明输入目标、下一项待处理任务和关闭的后果。保留跨项目列表，调用上下文交给发起方 |
| Claude | 采纳活动定位、区分进程与本轮结束、重开前说明结果。保留未读入口，组字时不取消输入 |
| Carbon | 采纳主会话与子调用分层、关闭提示与实际动作一致、区分终端和临时 Agent。上报过期时不推测额度 |
| 整合复评 | 两家都指出父子双重高亮、关闭时未说明涉及的子调用。按 [03 §3.1](../../03-architecture-spec.md) 区分选中与查看，确认前说明影响范围 |

窄窗里，改变网格会让终端重新折行，另开窗口又增加焦点切换。保留手动覆盖和 Esc 返回，自动详情仅在空间和输入状态允许时出现。静态截图不能证明焦点和持续绘制行为，按真实终端和性能记录判断。

交互参考 Apple 的[侧栏层级](https://developer.apple.com/design/human-interface-guidelines/sidebars)、[反馈动效](https://developer.apple.com/design/human-interface-guidelines/motion)和[应用快捷键](https://developer.apple.com/design/human-interface-guidelines/keyboards)。

本机取证见 `.tmp/coord/companion/product-findings.md` 和 `.tmp/coord/session-clarity/workspace-findings.md`。
