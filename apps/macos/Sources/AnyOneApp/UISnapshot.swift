import AppKit
import CAnyoneCore

struct UISnapshot: Sendable {
  static let scale: CGFloat = 2
  let output: URL
  let size: NSSize

  private func output(withSuffix suffix: String) -> URL {
    output.deletingLastPathComponent().appendingPathComponent(
      output.deletingPathExtension().lastPathComponent + "-\(suffix).png")
  }

  private enum Failure: Error {
    case terminal, window, write
  }

  @MainActor func render() async throws {
    let (version, terminal) = await onUtility {
      let image = try? TerminalFixture.image(
        Self.terminalBytes, grid: TerminalGrid(cols: 132, rows: 48), scale: Self.scale)
      return (Core.version(), image)
    }
    guard let terminal else { throw Failure.terminal }
    let now = Date(timeIntervalSince1970: 1_800_000_000)
    let populated = Self.example(at: now)
    guard let focused = populated.focused, let call = populated.subcallsBySession[focused]?.first
    else { throw Failure.window }
    let empty = WorkspaceSnapshot(
      projects: [], profiles: [], sessions: [], runningCount: 0, preventSleep: false,
      focused: nil, appActive: false,
      environmentRefresh: nil)

    let main = MainWindow(size: size)
    main.setVersion(version)
    var outdated = populated
    outdated.daemonOutdated = true
    outdated.daemonAliveSessions = 8
    outdated.daemonGeneration = 1
    outdated.daemonAliveSessionsValid = true
    main.showSnapshot(
      outdated, selected: focused, collapsed: [3], now: now,
      preview: SnapshotTerminal(image: terminal))

    let expanded = MainWindow(size: size)
    expanded.setVersion(version)
    expanded.showSnapshot(
      populated, selected: focused, collapsed: [3], now: now, expandedSubcalls: [focused],
      preview: SnapshotTerminal(image: terminal))
    guard let expandedPNG = expanded.snapshotPNG() else { throw Failure.window }
    expanded.showSnapshotLog(for: call, text: Self.stderrText)

    let mixed = MainWindow(size: size)
    let mixedExample = Self.example(at: now, mixed: true)
    guard let mixedSession = mixedExample.focused else { throw Failure.window }
    mixed.setVersion(version)
    mixed.showSnapshot(
      mixedExample, selected: mixedSession, collapsed: [3], now: now,
      expandedSubcalls: [mixedSession],
      preview: SnapshotTerminal(image: terminal))

    let recovery = MainWindow(size: size)
    recovery.setVersion(version)
    recovery.showSnapshot(
      populated, selected: populated.sessions.first { $0.recoveryConfirmation }?.id,
      collapsed: [3], now: now, preview: nil)

    let welcome = MainWindow(size: size)
    welcome.setVersion(version)
    welcome.showSnapshot(empty, selected: nil, collapsed: [], now: now, preview: nil)
    var welcomeState = WelcomeState()
    welcomeState.read(
      Detection(
        mode: "-lc",
        agents: [
          Agent(kind: "claude", path: "/usr/local/bin/claude", nodeOK: false),
          Agent(kind: "codex", path: "/usr/local/bin/codex", nodeOK: true),
          Agent(kind: "agy", path: "/usr/local/bin/agy", nodeOK: false),
          Agent(kind: "pi", path: nil, nodeOK: false),
        ]))
    welcome.update(welcomeState)

    guard let mainPNG = main.snapshotPNG(), let emptyPNG = welcome.snapshotPNG(),
      let recoveryPNG = recovery.snapshotPNG(), let drawerPNG = expanded.snapshotPNG(),
      let mixedPNG = mixed.snapshotPNG()
    else {
      throw Failure.window
    }
    let changes = Self.exampleChanges
    let gitExample = Self.example(
      at: now,
      git: .init(
        state: AnyoneGitReady.rawValue, branch: "main", changedFiles: changes.total,
        added: changes.files.reduce(0) { $0 + $1.added },
        removed: changes.files.reduce(0) { $0 + $1.removed }))
    main.showSnapshot(
      gitExample, selected: gitExample.focused, collapsed: [3], now: now,
      preview: SnapshotTerminal(image: terminal))
    guard let changesPNG = main.snapshotChangesPNG(project: 1, list: changes) else {
      throw Failure.window
    }
    let written = await onUtility {
      do {
        try mainPNG.write(to: output, options: .atomic)
        try emptyPNG.write(to: output(withSuffix: "empty"), options: .atomic)
        try recoveryPNG.write(to: output(withSuffix: "recovery"), options: .atomic)
        try expandedPNG.write(to: output(withSuffix: "subcalls-expanded"), options: .atomic)
        try drawerPNG.write(to: output(withSuffix: "subcall-log"), options: .atomic)
        try mixedPNG.write(to: output(withSuffix: "mixed"), options: .atomic)
        try changesPNG.write(to: output(withSuffix: "git-changes"), options: .atomic)
        return true
      } catch {
        return false
      }
    }
    if !written { throw Failure.write }
  }

  private static let logWarning = "error: usage limit reached for this account"
  private static let stderrText =
    ([
      "[14:37:04] workspace: /projects/one-rust/worktrees/focus",
      "[14:37:04] model: sol · high",
    ]
    + (5...52).map { second in
      "[14:37:\(second.formatted(.number.precision(.integerLength(2))))] checking terminal focus trace"
    }
    + ["[14:37:53] \(logWarning)", "[14:37:53] retry scheduled"]).joined(separator: "\n")

  private static let terminalBytes = Data(
    """
    \u{1b}[38;5;111m◆  Gemini 4 Neon (XHigh)\u{1b}[0m
    \u{1b}[2m   ~/projects/one-rust\u{1b}[0m

    \u{1b}[38;5;111m›\u{1b}[0m 检查会话切换后的输入焦点

    \u{1b}[38;5;150m●\u{1b}[0m 已确认终端视图复用同一个渲染器。
      切换时，新会话在首帧就绪后接收输入。

    \u{1b}[38;5;111m›\u{1b}[0m \u{1b}[?25l
    """.replacingOccurrences(of: "\n", with: "\r\n").utf8)

  private static var exampleChanges: WorkspaceGitChanges {
    let files: [WorkspaceGitChanges.File] = [
      .init(
        path: Array("src/workspace/presenter.rs".utf8), kind: AnyoneGitAdded.rawValue,
        added: 124, removed: 0),
      .init(
        path: Array("src/legacy_status.rs".utf8), kind: AnyoneGitDeleted.rawValue,
        added: 0, removed: 76, available: false),
      .init(
        path: Array("crates/anyone-core/src/workspace/project/session/terminal_activity.rs".utf8),
        kind: AnyoneGitModified.rawValue, added: 57, removed: 18),
      .init(
        path: Array("docs/session states.md".utf8), kind: AnyoneGitRenamed.rawValue,
        added: 3, removed: 1),
      .init(
        path: Array("notes/review.txt".utf8), kind: AnyoneGitUntracked.rawValue,
        added: 0, removed: 0),
    ]
    return WorkspaceGitChanges(files: files, total: files.count)
  }

  private static func example(
    at now: Date, mixed: Bool = false,
    git: WorkspaceGitSummary = .init(
      state: AnyoneGitReady.rawValue, branch: "main", changedFiles: 12, added: 1887, removed: 909)
  ) -> WorkspaceSnapshot {
    let projects: [WorkspaceSnapshot.Project] = [
      .init(id: 1, name: "one-rust", root: "/projects/one-rust", git: git),
      .init(
        id: 2, name: "js-motion", root: "/projects/js-motion",
        git: .init(state: AnyoneGitReady.rawValue, branch: "feature/sidebar-keyboard-navigation")),
      .init(id: 3, name: "rust-tui", root: "/projects/rust-tui"),
    ]
    func session(
      _ project: Int, _ agent: String, _ title: String?, _ lifecycle: UInt32,
      age: TimeInterval, model: String? = nil, effort: String? = nil, exitCode: Int32? = nil,
      unread: Bool = false, recoveryConfirmation: Bool = false
    ) -> WorkspaceSnapshot.Session {
      WorkspaceSnapshot.Session(
        id: UUID(), projectID: projects[project].id, cwd: projects[project].root,
        agentKind: agent, profileID: nil, model: model, effort: effort,
        optionAsAlt: AnyoneAltBoth.rawValue, title: title, lifecycle: lifecycle, unread: unread,
        coreID: nil,
        exitCode: exitCode, exitSignal: nil,
        lastError: recoveryConfirmation ? "无法确认上次启动的进程已经退出" : nil,
        recoveryConfirmation: recoveryConfirmation, visible: false, displaced: false,
        createdAt: now.addingTimeInterval(-3 * 86_400), lastActiveAt: now.addingTimeInterval(-age))
    }
    let sessions = [
      session(0, "claude", nil, AnyoneStarting.rawValue, age: 4),
      session(
        0, "agy", "检查会话切换后的输入焦点", AnyoneRunning.rawValue, age: 185,
        model: "gemini-4-neon-xhigh", effort: "xhigh"),
      session(
        0, "codex", "Review workspace startup behavior and session identity after a daemon restart",
        AnyoneReady.rawValue, age: 55_000, model: "gpt-6.2-sol", effort: "high", unread: true),
      session(0, "claude", "检查测试权限", AnyoneWaitingPermission.rawValue, age: 120, unread: true),
      session(0, "shell", nil, AnyoneExited.rawValue, age: 178_000, exitCode: 0),
      session(
        1, "pi", "回看动画帧率", AnyoneDormant.rawValue, age: 63, model: "openai-codex/gpt-6.2-sol",
        recoveryConfirmation: true),
      session(1, "pi", "选择输入方式", AnyoneWaitingQuestion.rawValue, age: 20),
      session(1, "agy", "检查账户", AnyoneWaitingAuth.rawValue, age: 22, unread: true),
      session(1, "shell", "构建", AnyoneError.rawValue, age: 5, exitCode: 1),
      session(1, "codex", "检查渲染夹具", AnyoneClosing.rawValue, age: 25, model: "gpt-6.2-sol"),
      session(2, "shell", "终端", AnyoneReady.rawValue, age: 600),
    ]
    let parent = sessions[1].id
    let subcalls: [WorkspaceSnapshot.Subcall] = [
      .init(
        id: 1, session: parent, pid: 3911, agentKind: "codex", model: "sol", effort: "high",
        cwd: "/projects/one-rust/worktrees/focus", startedAt: now.addingTimeInterval(-240),
        endedAt: nil, cpuNS: 1_220_000_000, stdinKind: AnyoneSubcallStdinPipeClosed.rawValue,
        stdoutPath: "/tmp/focus.stdout", stderrPath: "/tmp/focus.stderr",
        resultPath: "/tmp/focus.md",
        warning: mixed ? AnyoneSubcallNoWarning.rawValue : AnyoneSubcallWarningLog.rawValue,
        warningLine: mixed ? nil : logWarning),
      .init(
        id: 2, session: parent, pid: 4023, agentKind: "pi", model: "sol", effort: "low",
        cwd: "/projects/one-rust/worktrees/sidebar", startedAt: now.addingTimeInterval(-70),
        endedAt: mixed ? now.addingTimeInterval(-20) : nil,
        cpuNS: 130_000_000, stdinKind: AnyoneSubcallStdinPipeOpen.rawValue,
        stdoutPath: "/tmp/sidebar.stdout", stderrPath: nil, resultPath: nil,
        warning: mixed
          ? AnyoneSubcallWarningLog.rawValue : AnyoneSubcallWarningWaitingStdin.rawValue,
        warningLine: mixed ? logWarning : nil),
    ]
    return WorkspaceSnapshot(
      projects: projects, profiles: [], sessions: sessions, runningCount: 1, preventSleep: true,
      focused: parent, appActive: false, environmentRefresh: nil,
      subcallsBySession: [parent: subcalls])
  }
}

@MainActor
private final class SnapshotTerminal: NSImageView {
  init(image: CGImage) {
    super.init(frame: .zero)
    let size = NSSize(
      width: CGFloat(image.width) / UISnapshot.scale,
      height: CGFloat(image.height) / UISnapshot.scale)
    self.image = NSImage(cgImage: image, size: size)
    imageScaling = .scaleNone
    imageAlignment = .alignTopLeft
    wantsLayer = true
    layer?.backgroundColor = NSColor(srgbRed: 0.10, green: 0.106, blue: 0.16, alpha: 1).cgColor
  }

  override var intrinsicContentSize: NSSize {
    NSSize(width: NSView.noIntrinsicMetric, height: NSView.noIntrinsicMetric)
  }

  required init?(coder: NSCoder) { nil }
}
