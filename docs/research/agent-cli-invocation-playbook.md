# 本机 Agent CLI 调用手册（实战整理）

> 来源：2026-11-28 ~ 11-30 在 any-ideas 项目中，Claude Code 作为主控、把开发、审查与盲评派给其他 Agent 的实际做法与踩坑记录。
> 实测版本：`codex-cli 0.172.0`、`agy 1.5.20`（实战时为 1.5.18）、`pi 1.7.0`，macOS（zsh）。
> 与 [AGENTS.md](../../AGENTS.md) §5 的关系：§5 是本仓库的权威约定，本文是补充参考。两者冲突时以 §5 为准，差异处见各节“与 §5 的差异”。

---

## 1. 角色与模型

| 角色 | 承担者 | 模型与思考档位 | 用途 |
| :-- | :-- | :-- | :-- |
| 主控 | Claude Code | — | 规划、写派活单、拍板、验收、合并、推送、部署；不直接写产品代码 |
| 开发 | Codex（Pro 账号） | `gpt-6.2-sol`，常规 `high`，迁移、并发等复杂切片用 `xhigh` | 按派活单实现代码与测试 |
| 开发 / 代码审查 | pi（Plus 账号） | `openai-codex/gpt-6.2-sol`，`high` / `xhigh` | 第二开发通道、独立代码审查；分摊两个账号的额度 |
| 小任务 | pi | `openai-codex/gpt-6.1-terra`，`high` | 文档、机械改动、小 diff |
| 方案、PR 审查、盲评 | agy | `gemini-4-neon-high` | 方案设计、换模型家族的独立审查、上墙质量盲评 |
| 应急开发 | Claude Code 子代理 | Sonnet | Codex 与 pi 都不可用时的兜底 |

模型取舍（用户给定）：

- 默认用 `gpt-6.2-sol`，性价比好。
- `gpt-6.1-terra` 便宜、能力也不错，适合小任务。
- `gpt-6.1-luna` 很便宜，但能力大致与 glm-5.3-flash 相当，基本用不到。
- **不用 `gpt-6.2-astra`**：价格高，和 sol 差距不大。

注意：本机 `~/.codex/config.toml` 的默认模型是 astra，所以每次都要显式传 `-m`。

---

## 2. 通用模式：五件事

1. **派活单写成文件，不在命令行里拼长文本。** 放在仓库外，例如 `/tmp/wo/<slice>.md`，模板见第 8 节。
2. **每个 Agent 一个 git worktree。** 并行开发各用一个分支；审查用 detached worktree；盲评把材料复制到独立目录。
3. **后台运行，并关闭或重定向标准输入。** 结果和日志都写文件，这一条不能省，见第 9 节踩坑 1。
4. **看门狗按进程存活判断是否结束。** 不能只看输出文件是否非空，agy 是边生成边写文件的。同时报告错误关键字和长时间没有进展。
5. **主控亲自复核。** 在 Agent 的 worktree 里重跑类型检查、测试、lint，审阅关键 diff 之后，才合并、推送、部署。这几步始终由主控执行。

---

## 3. Codex

### 3.1 实战用法（提示词作为参数）

```bash
command codex exec \
  -m gpt-6.2-sol \
  -c model_reasoning_effort=xhigh \
  -C /path/to/worktree \
  --add-dir /tmp/wo \
  -o /tmp/wo/g3g.result.md \
  "$(cat /tmp/wo/g3g.md)" \
  < /dev/null > /tmp/wo/g3g.log 2>&1 &
```

| 参数 | 作用 |
| :-- | :-- |
| `command` | 跳过 zsh 里同名的 `codex()` 函数包装（本机为 OTTY 设置的函数），直接调用二进制 |
| `exec` | 非交互模式，跑完退出。审批与沙盒沿用 config；实战时日志头为 `approval: never`、`sandbox: danger-full-access` |
| `-m` / `-c model_reasoning_effort=...` | 显式指定模型与思考档位 |
| `-C` | 工作目录，即 Agent 自己的 worktree |
| `--add-dir` | 额外可写目录，用于派活单、评测材料等 |
| `-o` | 把最终答复写到文件，与过程日志分开 |
| `< /dev/null` | **必须加。** 见下方证据 |

`codex exec --help` 原文：

> If not provided as an argument (or if `-` is used), instructions are read from stdin. **If stdin is piped and a prompt is also provided, stdin is appended as a `<stdin>` block**

也就是说，提示词作为参数传入、而标准输入是一根没关闭的管道时，Codex 会一直读标准输入。实战中它停在 `Reading additional input from stdin...` 空等了 4 小时。

冒烟测试：

```bash
command codex exec -m gpt-6.2-sol --skip-git-repo-check -C /tmp "只回复：ok" < /dev/null
```

### 3.2 与 §5 的差异（推荐按 §5）

§5 让 Codex 从标准输入读派活单（`-`），提示词只有一个来源，就不会出现上面的卡住问题。另外：

- 使用 `--sandbox workspace-write`，按需开放网络与可写根，不用 `danger-full-access`；
- `--json` 输出事件流，便于监控；
- `codex exec resume <thread_id>` 接续同一会话返工，保留上下文。

```bash
codex exec -m gpt-6.2-sol -c model_reasoning_effort='"xhigh"' --sandbox workspace-write \
  -C "$PWD" -o /tmp/wo-last.md --json - < work-order.md > /tmp/wo-events.jsonl
```

### 3.3 已知限制（实测）

- ChatGPT 账号登录的 Codex CLI 拒绝 `gpt-6.1-terra`，报错为 `The 'gpt-6.1-terra' model is not supported when using Codex with a ChatGPT account.`。terra 要走 pi。
- 2026-11-30 下午起，Codex 对 `gpt-6.2-sol` 也报同样的错误。`~/.codex/auth.json` 在 14:18 有更新，疑似 Pro 订阅到期。遇到时用 `codex login status` 检查登录状态，再用冒烟测试确认。

---

## 4. agy（Antigravity）

```bash
cd /tmp/review-wt && \
command agy --dangerously-skip-permissions \
  --model gemini-4-neon-high \
  -p "$(cat /tmp/wo/pr-review.md)" \
  < /dev/null > /tmp/wo/pr-review.result.md 2> /tmp/wo/pr-review.err &
```

- 本机 `agy` 是 alias（自带 `--dangerously-skip-permissions`）。`command agy` 会跳过 alias，所以要自己补上这个参数。
- `-p`：print 模式，结果写到 stdout。当前目录就是它的工作区，需要额外目录时加 `--add-dir`。
- 查看可用模型：`command agy models`。实战用过 `gemini-4-neon-high`，本仓库 §5 另把 `gemini-4-carbon-high` 用于方案讨论。
- 可选参数：`--effort`、`--output-format json`、`--json-schema <schema 或文件>`（强制结构化输出）、`--print-timeout`。
- 不要用 `--mode plan`，它只生成计划并等待确认，见 §5。
- **结果是边生成边写进文件的**：文件非空不代表已经完成，要等进程退出。

### 4.1 盲评隔离

被评对象（卡片、方案）复制到一个独立的新目录。答案、金标、模型结论放在另一个它读不到的位置。在新目录里运行，并在派活单里写明“只读 pack.md，不读其他文件，不联网”：

```bash
mkdir -p /tmp/blind && cp pack.md /tmp/blind/ && cd /tmp/blind && \
command agy --dangerously-skip-permissions --model gemini-4-neon-high \
  -p "$(cat brief.md)" < /dev/null > verdicts.json 2> agy.err
```

要求只输出一个 JSON 数组，主控再用答案对照计分。用不同的模型家族做盲评，可以避免“生成者给自己打分”。

---

## 5. pi

```bash
# 开发 / 修复（在 Agent 自己的 worktree 中）
cd /path/to/worktree-b && \
pi -p --no-session --no-extensions --no-skills \
  --model openai-codex/gpt-6.2-sol --thinking high \
  "$(cat /tmp/wo/g4a.md)" < /dev/null > /tmp/wo/g4a.result.md 2> /tmp/wo/g4a.err &

# 只读代码审查（detached worktree，派活单写明只读）
git worktree add --detach /tmp/review-wt <sha>
cd /tmp/review-wt && pi -p --no-session --no-extensions --no-skills \
  --model openai-codex/gpt-6.2-sol --thinking xhigh "$(cat /tmp/wo/review.md)" \
  < /dev/null > /tmp/wo/review.md.out 2> /tmp/wo/review.err &

# 纯文本问答（不需要工具和仓库上下文）
pi -p --no-session --no-tools --no-context-files --no-extensions --no-skills \
  --model openai-codex/gpt-6.1-terra --thinking low "<问题>" < /dev/null
```

- `--thinking`：`off|minimal|low|medium|high|xhigh|max`。查看模型：`pi --list-models codex`。
- pi 默认会读取 AGENTS.md 等上下文文件；只想要纯文本回答时，加 `--no-context-files`。
- Plus 额度用完时，stderr 会出现 `You have hit your ChatGPT usage limit (plus plan). Try again in ~127 min.`。看门狗要匹配 `usage limit`。

---

## 6. Claude Code 子代理与 `claude -p`

- 实战中用的是 Claude Code 内置的 Agent 工具：`model: sonnet`、`subagent_type: general-purpose`、后台运行。提示词里写派活单的路径与关键约束，并要求用中文回报。
- 命令行里的等价写法大致是 `claude -p --model sonnet "$(cat brief.md)" < /dev/null > result.md`。**这条命令在本次实战中没有运行过**，权限与工具相关的参数请先用 `claude --help` 核对。

---

## 7. 并行与合流

```bash
# 开发 A：沿用功能分支；开发 B：从同一提交开新分支
git worktree add -b fix/part-b ../repo-wt-b <base-sha>
ln -s ../repo/.env ../repo-wt-b/.env      # 只有需要真实模型调用的切片才链接
(cd ../repo-wt-b && pnpm install --frozen-lockfile --offline)

# 两边各自提交后，在主分支所在的 worktree 合流
git merge --no-ff fix/part-b -m "merge: combine part B with part A"
# 冲突只出在文档的情况较多（各自追加验收小节），两段都保留即可；代码冲突交回开发 Agent 处理

# 审查用的 detached worktree，用完清理
git worktree remove --force /tmp/review-wt
```

- 并行前先按文件划分边界，每份派活单写明“只改这些文件，必须改别的就停下来说明”。
- 共享状态有：本机数据库、端口、额度。每个 Agent 使用自己的临时 schema 或端口，用完只删除自己创建的部分。

---

## 8. 派活单模板

```markdown
你负责 <项目> 的切片 **<编号：一句话目标>**。你只写代码和测试，不做产品决策；
下面没写明的取舍，选最保守、最小的做法，并在报告里说明。

## 工作区
- 工作树 <路径>，分支 <名>，HEAD <sha>。只在这里改动；不要碰 <其他工作树>。
- 并行：<另一个 Agent> 在 <路径> 改 <文件>，你不要改。
- 密钥：<.env 说明>，绝不打开、打印或写入。测试零真实请求。
- 运行环境：<Node 版本 PATH、数据库、端口>。

## 先读
- <规则文件、决策、设计文档的章节>；<代码入口与行号>；<上游审查报告路径>

## 背景（已核实的事实）
- <数据、实测结果、事故经过，注明来源>

## 要做的事
1. <具体到行为与边界>
2. ...

## 不做
<不推送、不部署、不改的文件或迁移、不改旧提示词文件……>

## 调用上限（如涉及真实模型）
真实请求 ≤ N 次，token ≤ M；用尽就停下，报告还剩多少。

## 验收
- 测试：<要覆盖的具体场景>
- 检查：<typecheck / test / lint / 浏览器测试 / 部署替身测试 的完整命令>

## 提交与报告
本地提交（Conventional Commits），不推送。报告（中文）：逐条核实结论、修法、测试名；
改动文件清单；验证结果；剩余风险。
```

写好派活单的要点：

- 每条要求都附上依据（文件:行号、实测输出、审查报告路径）。
- 要求 Agent “先核实再修”，确认不成立的就说明理由并跳过。
- 验收命令写完整，包括“测试前移开 `.env`”这类细节。

---

## 9. 踩坑记录

| # | 现象 | 原因 | 对策 |
| :-- | :-- | :-- | :-- |
| 1 | Codex 与 pi 后台挂起 4 小时，CPU 0% | 提示词作为参数传入，但标准输入是未关闭的管道，Codex 在等 stdin（见 3.1 的 help 原文） | 一律加 `< /dev/null`，或让派活单本身从 stdin 输入；启动后一分钟内确认已经开始工作 |
| 2 | 看门狗报“完成”，但审查文本只写了一半 | agy 边生成边写文件 | 按进程退出判断完成 |
| 3 | Codex 秒退 | ChatGPT 账号不支持 terra；后来 sol 也被拒（账号问题） | terra 走 pi；冒烟测试先于派活 |
| 4 | pi 中途退出且没有输出 | Plus 额度用完（约 2 小时后恢复） | 看门狗匹配 `usage limit`；切换通道或延后 |
| 5 | Codex 不提交，等主控决定 | lint 报错出在主控自己改的文档上，而派活单写了“不改总控文件” | 主控提交前先跑 lint；派活单写明“与你无关的既有错误，说明后照常提交” |
| 6 | 测试意外发出 31 次真实模型请求 | 测试拉起的子进程带 `--env-file-if-exists=.env`，读到了真实密钥 | 测试给子进程显式清空密钥，并加“测试模式下禁止真实请求”的护栏；跑测试时移开 `.env` 链接 |
| 7 | 只跑服务端测试，CI 的浏览器测试挂了 | 派活单没有要求跑 `test:browser`；本地浏览器测试还依赖先构建前端 | 涉及发布或界面的切片，派活单必须包含“先构建前端，再跑浏览器测试” |
| 8 | Agent 改了旧版本的提示词文件 | 统一参数来源时顺手删了参数行 | 主控复核 `git diff -- prompts/`，确认正文没变 |
| 9 | 生产迁移容器读不到 `package.json` | 部署手册在 `umask 077` 下执行 `git merge`，文件变成 600，镜像里的非 root 用户读不到 | `umask 077` 只包住写密钥、写备份的步骤；构建与检出用 `umask 022` |
| 10 | 一次审查后又出现新问题 | 修复本身会引入新缺陷 | 涉及生产数据或上线流程的修复，换一个模型家族再复核一轮；问题越来越边缘时，主控按风险决定是否收敛 |

---

## 10. 可复用的封装脚本（示例）

下面的脚本把“关闭 stdin、日志、看门狗、退出码”统一起来。已通过 `bash -n` 语法检查，**尚未在本仓库端到端运行过**；使用前先用一个小派活单试跑一次。

```bash
#!/usr/bin/env bash
# 用法：run-agent.sh <codex|agy|pi> <工作目录> <派活单.md> <输出前缀> [模型] [思考档位]
# 例：  run-agent.sh pi ~/repo-wt-a /tmp/wo/g4.md /tmp/wo/g4 openai-codex/gpt-6.2-sol high
set -uo pipefail
agent=$1 dir=$2 brief=$3 out=$4 model=${5:-} effort=${6:-high}
[[ -d "$dir" && -s "$brief" ]] || { echo "工作目录或派活单不存在" >&2; exit 2; }
cd "$dir" || exit 2

case "$agent" in
  codex)
    command codex exec -m "${model:-gpt-6.2-sol}" -c "model_reasoning_effort=\"$effort\"" \
      -C "$dir" -o "$out.result.md" - < "$brief" > "$out.log" 2>&1 &
    ;;
  agy)
    command agy --dangerously-skip-permissions --model "${model:-gemini-4-neon-high}" \
      -p "$(cat "$brief")" < /dev/null > "$out.result.md" 2> "$out.log" &
    ;;
  pi)
    pi -p --no-session --no-extensions --no-skills \
      --model "${model:-openai-codex/gpt-6.2-sol}" --thinking "$effort" \
      "$(cat "$brief")" < /dev/null > "$out.result.md" 2> "$out.log" &
    ;;
  *) echo "未知代理：$agent" >&2; exit 2 ;;
esac
pid=$!
echo "已启动 $agent（pid=$pid），输出前缀 $out"

# 看门狗：以进程是否存活判断结束；工作区与日志都 20 分钟无变化则报停滞；错误关键字立即报告。
stamp() { { git -C "$dir" status --porcelain 2>/dev/null; wc -c < "$out.log" 2>/dev/null; } | shasum; }
prev=$(stamp); idle=0
while kill -0 "$pid" 2>/dev/null; do
  sleep 30
  if grep -q -i -E "usage limit|not supported|unauthorized|quota|rate limit" "$out.log" 2>/dev/null; then
    echo "⚠ 日志出现错误关键字："; grep -i -m 3 -E "usage limit|not supported|unauthorized|quota|rate limit" "$out.log"
  fi
  now=$(stamp)
  if [[ "$now" == "$prev" ]]; then idle=$((idle + 1)); else idle=0; prev=$now; fi
  (( idle == 40 )) && echo "⚠ 20 分钟无进展（工作区与日志均未变化），请检查是否卡住"
done
wait "$pid"; code=$?
echo "结束，退出码 $code"
[[ -s "$out.result.md" ]] && tail -c 800 "$out.result.md" || echo "⚠ 没有最终输出，查看 $out.log"
exit "$code"
```

说明：

- Codex 分支按 §5 的方式从 stdin 读派活单（`-`），不会卡住。如果要用 `workspace-write` 沙盒，按 3.2 自行加上 `--sandbox` 与可写根。
- agy 和 pi 的提示词作为参数传入，因此标准输入固定接 `/dev/null`。
- 读写同一工作区的 Agent 不要同时跑多个；并行时每个 Agent 用自己的工作目录。

---

## 11. 主控复核清单

- [ ] 读 Agent 的报告，逐条对照派活单：哪些已做、哪些跳过、跳过的理由是否成立。
- [ ] `git log` / `git diff --stat` 核对改动范围是否越界：旧迁移、旧提示词、其他 Agent 负责的文件。
- [ ] 移开 `.env` 后，亲自重跑类型检查、测试、lint、浏览器测试、部署替身测试。
- [ ] 抽看关键 diff：迁移、并发与事务、错误处理、上线脚本。
- [ ] 确认临时 schema、临时 worktree、临时文件已清理，日志里没有密钥（按真实密钥的格式 grep）。
- [ ] 推送、合并、部署由主控执行；对外或不可逆的动作先征得用户确认。
