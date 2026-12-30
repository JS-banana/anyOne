import AppKit
import CAnyoneCore
import SwiftUI

/// Deterministic workspace inputs for --snapshot-ui. The windows use the same layout,
/// model formatting and terminal renderer as the existing density and recovery samples.
enum WorkspaceScenes {
  static let now = Date(timeIntervalSince1970: 1_800_000_480)
  static let root = "/Code/anyOne"

  static var excerpt: [WorkspaceExcerpt.Turn] {
    func at(_ minute: Int) -> Date? {
      Calendar.current.date(
        bySettingHour: minute == 59 ? 15 : 16, minute: minute, second: 0, of: now)
    }
    return [
      .init(
        date: at(8), prompt: "再检查一下连续切换会话的情况。",
        reply: "会加上 A → B → A 连续切换的测试，验证晚到的回调不会把焦点交给旧会话。"),
      .init(
        date: at(6), prompt: "切换会话再回来之后，输入焦点丢了。帮我定位原因并补一个回归测试。",
        reply: "历史面板关闭时，延迟回调可能把焦点交还给旧会话。先核对当前会话，再补上快速切换的测试。"),
      .init(date: at(59), prompt: "先梳理焦点恢复的调用顺序。", reply: "我会先检查会话切换和关闭面板时的焦点恢复顺序。"),
    ]
  }

  static var history: [WorkspaceHistoryRow] {
    let entries: [(String, String, String?, TimeInterval)] = [
      ("检查工作区切换逻辑", "codex", "GPT-6", 1320),
      ("梳理工作树范围与目录校验", "claude", "Opus", 3800),
      ("优化侧栏图标和提示", "agy", "Gemini Neon", 86_400),
      ("本地调试", "shell", nil, 88_800),
      ("验证登录回调", "codex", "GPT-6", 90_000),
    ]
    return entries.enumerated().map { index, entry in
      let name = index == 4 ? "shenfo-atlas" : "anyOne"
      let archived = now.addingTimeInterval(-entry.3)
      return WorkspaceHistoryRow(
        id: UUID(uuidString: String(format: "00000000-0000-4000-8001-%012d", index))!,
        projectID: index == 4 ? 2 : 1, projectName: name, agent: entry.1, title: entry.0,
        model: entry.2, effort: entry.2 == nil ? nil : "High",
        createdAt: archived.addingTimeInterval(-3600), archivedAt: archived,
        cwd: index == 0 ? "/Code/anyOne-wt/focus" : "/Code/" + name,
        recovery: entry.2 == nil ? .shell : .resume)
    }
  }

  static func snapshot(busy: Bool) -> WorkspaceSnapshot {
    let folders: [(String, String?)] = [
      ("anyOne", busy ? "fix/focus" : "main"), ("shenfo-atlas", "main"),
      ("paperplane", "feat/reader"), ("notebook", "main"), ("orbit-ui", "feat/icons"),
      ("studio", "design"), ("tiny-http", "main"), ("atlas-web", "dev"), ("cloud-kit", nil),
      ("mono", "main"),
    ]
    let checkout = "/Code/anyOne-wt/focus"
    let projects = folders.enumerated().map { index, folder in
      let path = "/Code/" + folder.0
      let worktree = busy && index == 0 ? checkout : path
      return WorkspaceSnapshot.Project(
        id: Int64(index + 1), name: folder.0, root: path,
        git: .init(
          state: folder.1 == nil ? AnyoneGitUnknown.rawValue : AnyoneGitReady.rawValue,
          branch: folder.1, changedFiles: busy && index < 2 ? 4 - index * 2 : 0,
          cwd: worktree, worktree: worktree, revision: 1))
    }
    let profiles = Self.profiles
    func session(
      _ id: Int, _ project: Int, _ kind: String, _ title: String, _ age: TimeInterval,
      _ status: UInt32 = AnyoneReady.rawValue, unread: Bool = false, cwd: String? = nil
    ) -> WorkspaceSnapshot.Session {
      let profile = profiles.first { $0.agentKind == kind }
      return .init(
        id: UUID(uuidString: String(format: "00000000-0000-4000-8000-%012d", id))!,
        projectID: projects[project].id, cwd: cwd ?? projects[project].root, agentKind: kind,
        profileID: profile?.id, model: profile?.model, effort: profile?.effort,
        optionAsAlt: AnyoneAltBoth.rawValue, title: title, lifecycle: status, unread: unread,
        coreID: status == AnyoneDormant.rawValue ? nil : UInt64(id),
        exitCode: nil, exitSignal: nil, lastError: nil, visible: false, displaced: false,
        createdAt: now.addingTimeInterval(-604800), lastActiveAt: now.addingTimeInterval(-age))
    }
    var rows =
      if busy {
        [
          session(10, 0, "codex", "修复会话切换时的输入焦点", 360, AnyoneRunning.rawValue, cwd: checkout),
          session(11, 0, "claude", "检查文件访问权限", 120, AnyoneWaitingPermission.rawValue),
          session(12, 0, "agy", "整理启动参数", 540, unread: true),
          session(13, 0, "shell", "开发终端", 17220, cwd: checkout),
          session(14, 1, "claude", "统一侧栏的图标尺寸", 240, AnyoneRunning.rawValue),
          session(15, 1, "codex", "验证历史会话恢复", 6180),
          session(16, 1, "shell", "查看日志", 10140), session(17, 2, "shell", "配置预览服务", 15720),
          session(18, 2, "pi", "处理发布说明", 86400, AnyoneDormant.rawValue),
        ]
      } else {
        [
          session(2, 0, "agy", "hi", 2), session(1, 0, "shell", "开发终端", 172800),
          session(3, 1, "claude", "调试登录回调", 345600), session(4, 1, "shell", "终端", 86400),
          session(5, 1, "codex", "导出图标", 345600, AnyoneDormant.rawValue),
        ]
      }
    rows[0].canExcerpt = true
    rows[0].runUS = 1_800_000_000_000_001
    rows[0].usage = .init(
      observedModel: busy ? "gpt-6" : "Gemini 4 Neon (High)", observedEffort: "high",
      tokens: .init(input: 13000, output: 3000, context: 16000), outputTokensPerSecond: 13.3,
      quotaAccountID: 1, quotaPartner: false, costUSD: 0.07)
    let selected = rows[0].id
    let calls: [WorkspaceSnapshot.Subcall] = ["codex", "pi"].enumerated().map { index, kind in
      .init(
        id: UInt64(index + 1), session: selected, pid: Int32(3911 + index), agentKind: kind,
        model: "sol", effort: "high", cwd: checkout,
        startedAt: now.addingTimeInterval(index == 0 ? -192 : -84), endedAt: nil,
        cpuNS: 1_220_000_000, stdinKind: AnyoneSubcallStdinPipeClosed.rawValue,
        stdoutPath: nil, stderrPath: nil, resultPath: nil,
        warning: AnyoneSubcallNoWarning.rawValue, warningLine: nil)
    }
    func quota(_ window: String, _ used: Double, _ reset: TimeInterval) -> WorkspaceSnapshot.Quota {
      .init(
        agentKind: rows[0].agentKind, accountID: 1, window: window, usedPercent: used,
        resetsAt: now.addingTimeInterval(reset), observedAt: now,
        validUntil: now.addingTimeInterval(reset))
    }
    return .init(
      projects: projects, profiles: profiles, sessions: rows, runningCount: busy ? 2 : 0,
      preventSleep: busy, focused: selected, appActive: true, environmentRefresh: nil,
      subcallsBySession: busy ? [selected: calls] : [:],
      quotas: [quota("5h", busy ? 22 : 0, 16740), quota("7d", busy ? 54 : 5, 583200)])
  }

  static var profiles: [WorkspaceSnapshot.Profile] {
    let values: [(String, String, String?, String?)] = [
      ("codex", "Codex", "gpt-6.2-sol", "high"), ("claude", "Claude Code", "opus", nil),
      ("agy", "Gemini", "gemini-4-neon-high", nil),
      ("pi", "pi", "openai-codex/gpt-6.2-sol", "high"), ("shell", "终端", nil, nil),
    ]
    return values.enumerated().map { i, v in
      .init(
        id: Int64(i + 1), agentKind: v.0, name: v.1, model: v.2, effort: v.3,
        optionAsAlt: AnyoneAltBoth.rawValue, isDefault: true, sortOrder: Int64(i))
    }
  }

  static func terminal(busy: Bool) -> Data {
    let content =
      busy
      ? """

        \u{1b}[1m>_ OpenAI Codex\u{1b}[0m

        model:       gpt-6 high       \u{1b}[34m/model\u{1b}[0m
        directory:   ~/Code/anyOne-wt/focus


      › 切换会话再回来之后，输入焦点丢了。帮我定位原因并补一个回归测试。


      • 我会先检查会话切换和关闭面板时的焦点恢复顺序。

      • \u{1b}[1mExplored\u{1b}[0m
        └ \u{1b}[34mSearch\u{1b}[0m restoreTerminalFocus in Workspace
          \u{1b}[34mRead\u{1b}[0m MainWindow.swift, WorkspaceWindow.swift

      • 找到原因了。历史面板关闭时，延迟回调可能把焦点交还给旧会话。
        先核对当前会话，再补上快速切换的测试。

      • \u{1b}[1mEdited\u{1b}[0m \u{1b}[34mWorkspace/MainWindow.swift\u{1b}[0m (+2 -1)
          418     func restoreFocus() {
      \u{1b}[31m    419 −       window.makeFirstResponder(terminal)\u{1b}[0m
      \u{1b}[32m    419 +       guard let terminal, isCurrent(terminal) else { return }
          420 +       window.makeFirstResponder(terminal)\u{1b}[0m
          421     }

      • \u{1b}[1mRunning\u{1b}[0m swift test --filter WorkspaceFocusTests
        └ Building for debugging…

      \u{1b}[36m✳\u{1b}[0m Working (6m 12s • esc to interrupt)

      \u{1b}[2m›  Send a follow-up

        gpt-6 high · 78% context left · ~/Code/anyOne-wt/focus\u{1b}[0m
      """
      : """

       \u{1b}[36m        ▟██▙\u{1b}[1;34m        Antigravity CLI 1.6.5\u{1b}[0m
       \u{1b}[36m       ▟█\u{1b}[33m███▙\u{1b}[0m       developer@example.com (Google AI Pro)
       \u{1b}[34m      ▟██▘\u{1b}[31m▝██▙\u{1b}[0m      Gemini Neon (High)
       \u{1b}[34m    ▄███▘\u{1b}[35m  ▝███▄\u{1b}[0m    ~/Code/anyOne

      \u{1b}[34m›\u{1b}[0m hi


      你好！今天在 anyOne 项目中有什么我可以帮你的吗？


      \u{1b}[34m› ▏\u{1b}[0m

      \u{1b}[36m[Gemini Neon ● high]\u{1b}[0m anyOne git:(main) | Cost ≈ $0.07
      Context  ▏░░░░░░░░░  4% | Usage   ░░░░░░░░░░  0% (resets in 4h 39m)
      Weekly   ▏░░░░░░░░░  5% (resets in 6d 18h)
      """
    return Data(("\u{1b}[?25l" + content.replacingOccurrences(of: "\n", with: "\r\n")).utf8)
  }
}
