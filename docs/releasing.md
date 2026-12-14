# 安装、更新与发布

## 安装与更新

适用于 Apple 芯片和 macOS 14 及以上。首次安装请从 [GitHub Releases](https://github.com/JS-banana/anyOne/releases) 的正式版下载 `anyOne-版本-macos-arm64.dmg`。将应用拖到「应用程序」，从安装位置打开。不要在磁盘映像里更新。旧的源码开发包需要手动安装一次分发版。

分发包采用 ad hoc 完整性签名，未经 Apple 公证。首次打开前核对来源和下载文件散列。系统提示无法验证开发者时，参阅 [Apple 安全打开应用说明](https://support.apple.com/zh-cn/102445)。遇到文件损坏、来源不明或校验失败请停止安装。

- **anyOne → 关于 anyOne** 显示版本。分发版还显示构建号和源码提交。
- **检查更新…** 显示新版说明，由你决定是否下载安装。**自动检查更新** 默认关闭，开启后定期检查，仍需确认安装。**版本记录…** 打开 GitHub Releases。
- 安装前保存未提交的输入。应用重启后会尝试接回后台会话。若侧栏提醒旧版守护进程仍在运行，可等任务结束再更新它。手动确认重启守护进程会结束其正在托管的进程。
- 查不到更新时先确认安装的是分发版，且 GitHub 有正式 Latest。开发包和测试实例不会启动更新。网络或签名验证失败时保留当前应用，稍后重试。不要删除工作区、替换验签公钥或关闭系统保护。

## 准备候选

[CI](../.github/workflows/ci.yml) 对 PR 和主线运行[统一检查](../scripts/check.sh)。PR、开发机和测试使用一次性密钥，不需要正式私钥。只有本仓库主线通过检查后才进入草稿任务。也可以在 Actions 手动对当前 `main` 运行 CI。

1. 在 [CHANGELOG.md](../CHANGELOG.md) 顶部添加 `## X.Y.Z`，按版本倒序，不重复。优先写升级前的注意事项，再列用户可见变化和操作。使用短段落和列表。签名清单采用[纯文本说明](https://sparkle-project.org/documentation/publishing/)，安装包和更新窗口都不执行日志中的标记。
2. 首个候选使用最新的记录版本。后续候选从现有草稿和标签的最高版本递增补丁号，更新记录给出的版本更高时采用该版本。普通 PR 无需改版本。没有对应段落时，自动补丁版使用合入的 PR 标题或提交摘要。正式发版前核对更新窗口将展示的文字。修改草稿正文不会修改签名摘要。
3. 构建号来自该提交在 `main` 上沿第一父提交回溯的提交数。主应用、内嵌守护应用和更新清单共享打包版本与构建号。核心版本查询和终端报告也使用打包版本。协议兼容性仍由协议号决定。
4. 生成 ZIP，解压后验签并检查资源、架构、版本和静态 VT 链接。每次运行两次隔离会话查询。GitHub 托管的 Mac 还运行两次启动报告，检查 VT 往返及第二次启动的缓存。由同一份解压结果生成 DMG。正式密钥只在签名步骤使用。
5. 上传前再次核对 `main`。主线已推进则跳过，交给新提交的检查处理。草稿以完整 SHA 绑定源码，使用草稿 ID 上传，预设为预发布。**不创建公开标签，也不公开文件**。在任务摘要查看草稿链接和 manifest SHA-256。

同一提交重跑复核已有草稿的资产，不覆盖已有草稿或正式版。若上传中断导致草稿不完整，流程会停止。确认未公开、无人正在验收且没有手改内容需要保留后，维护者可删除残缺草稿，在该提交仍是主线最新时重跑 CI。已公开的版本通过新版本修复。

## 验收与公开

从草稿下载五个文件到同一目录。DMG 供首次安装，ZIP 供 Sparkle 更新。`appcast.xml` 是签名更新清单。`release-manifest.json` 记录提交、版本、构建号、公钥、说明及三个文件的散列。`SHA256SUMS` 覆盖其余四份。

```sh
shasum -a 256 -c SHA256SUMS
shasum -a 256 release-manifest.json
```

将 manifest 散列与 CI 摘要核对。记录实际系统、硬件、提交、散列、验证范围及未验证项。自动启动报告不能证明窗口交互、系统首次打开、覆盖升级或会话接续正常。用独立 macOS 测试用户、合成项目和可写安装目录做以下验收。

- 从 DMG 安装，冷启、退出、重开，核对项目和历史。从旧版升级时保留一条无账号的长任务，检查应用重启后会话 PID、内容和输入仍能接续。确认只在明确同意后才重启有存活会话的守护进程。
- 用相同测试公钥的两个连续构建做升级演练，核对默认开关、手动检查、中文说明、取消、安装、重启和新版本。错误密钥及改动过的 ZIP 或清单必须失败。测试清单和密钥不得进入正式渠道。
- 在草稿正文补充实际验收结果。不要重建、重签或替换已验收资产。首次公开之前不存在可供用户检查的线上清单。

**公开前**请在仓库设置核对 [不可变发行版](https://docs.github.com/en/code-security/how-tos/secure-your-supply-chain/establish-provenance-and-integrity/prevent-release-changes)。建议首次公开前启用。开启后，未来已发布的文件和标签受 GitHub 保护。若未开启，有写权限的人仍能在发布后替换下载文件。发布检查只能证明核对时的内容，不能阻止之后修改。

**推荐从 Actions 发布。** 在 `main` 运行 [Publish accepted Mac draft](../.github/workflows/publish.yml)，填写不带 v 的版本号及验收记录中的 manifest SHA-256。流程要求标签尚未被占用，复核原草稿、主线祖先、版本顺序、提交、说明、资产身份和散列。通过后才在原提交创建标签并将同一份草稿设为正式 Latest。发布后还会比对 Latest 的资产 ID、摘要和标签提交，检查发行版的冻结状态。任何一项不符时先排查原因，切勿仅把输入改成新的散列。

网页直接公开会绕过自动复核，尤其要防止将草稿的目标提交改成当前分支。只有正式 Latest 才是更新来源。发布后核对 [Latest 清单](https://github.com/JS-banana/anyOne/releases/latest/download/appcast.xml) 与已验收文件的散列，并从旧版实测检查更新。[GitHub 的 Latest 资产地址](https://docs.github.com/en/repositories/releasing-projects-on-github/linking-to-releases)直接指向发行资产，无需另推清单分支。

## 密钥与本机验证

[固定版本及校验值](../scripts/sparkle.py)来自 [Sparkle 正式发行包](https://github.com/sparkle-project/Sparkle/releases/tag/2.11.0)。维护者在登录钥匙串用专用账户 `dev.anyone.app` 保存 Ed25519 密钥。用仓库 Actions 变量 `SPARKLE_PUBLIC_ED_KEY` 保存公钥。私钥只存入 [GitHub 环境](https://docs.github.com/en/actions/how-tos/deploy/configure-and-manage-deployments/manage-environments) `mac-signing` 的 Secret `SPARKLE_PRIVATE_ED_KEY`。在添加密钥前将该环境的部署来源设为指定分支，唯一规则为分支 `main`，不授权同名标签。发布任务不读取私钥。

首次配置使用 [Sparkle 的 generate_keys](https://sparkle-project.org/documentation/) 和单独账户，将公钥设为变量，通过标准输入导入私钥，独立安全备份。不要将私钥放入参数、源码、日志或 artifact。

[更新安全设置](https://sparkle-project.org/documentation/customization/)要求清单签名、应用标识匹配及解压前验签。关闭签名失效宽限和自动安装。丢失密钥或直接更换公钥可能让旧版无法升级，须另行规划手动迁移。

```sh
scripts/fetch-ghostty-vt.sh
python3 -B scripts/test_release.py
python3 -B scripts/release.py test
```

最后一条构建临时分发包、签署并验证清单和 ZIP，检查错误密钥及篡改。只保留 `build/check/report.json` 和构建缓存。GitHub 的 `mac-check` 摘要保留七天，不上传测试目录、用户数据或原始私有日志。
