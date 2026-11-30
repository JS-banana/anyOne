# PTY 回放夹具（S2，2026-11-30 录制，已脱敏）

四家 CLI 在 120×40 PTY 里的原始输出字节流，录制宿主应答了 OSC 7501 探测和终端查询（03 §9）。

| 文件 | 内容 |
| :-- | :-- |
| `claude2.pty.bin` | claude 恢复会话 + 一次 permission 审批 + 一次 question 提问，SIGHUP 退出 |
| `claude4.pty.bin` | claude 一轮请求失败（`error`），退出 |
| `codex2.pty.bin` | codex 失败回合（`error`），标题转圈动画约 60 次 |
| `agy2.pty.bin` | agy 启动 `blocked:auth` → 回合 → permission 审批 |
| `pi1.pty.bin` | pi 一轮对话，SIGHUP 退出（发 `clear`） |

`expect.json` 是录制时宿主（Python，独立于 libghostty-vt）记下的时间线摘要，作为回放测试的期望值：

- `bytes`：文件字节数；`probes`：7501 探测次数（每次探测应得到一次应答）；
- `reports`：按顺序的 7501 上报，`msg` 已从 base64 解码；
- `title_changes`、`last_title`：OSC 0/2 标题变化次数和最后的标题。

**脱敏**：按字节同长替换了本机用户名、账号邮箱和账号档位，7501 `msg` 里的 base64 先解码、替换再编码。替换不改变任何控制序列。不要加入未脱敏的录制。
