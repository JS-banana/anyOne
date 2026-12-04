import AppKit
import CAnyoneCore

struct UISnapshot: Sendable {
  static let scale: CGFloat = 2
  let output: URL
  let size: NSSize

  var emptyOutput: URL {
    let base = output.deletingLastPathComponent()
    return base.appendingPathComponent(
      output.deletingPathExtension().lastPathComponent + "-empty.png")
  }

  var recoveryOutput: URL {
    output.deletingLastPathComponent().appendingPathComponent(
      output.deletingPathExtension().lastPathComponent + "-recovery.png")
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
    let empty = WorkspaceSnapshot(
      projects: [], profiles: [], sessions: [], runningCount: 0, preventSleep: false,
      focused: nil, appActive: false,
      environmentRefresh: nil)

    let main = MainWindow(size: size)
    main.setVersion(version)
    main.showSnapshot(
      populated, selected: populated.focused, collapsed: [3], now: now,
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
      let recoveryPNG = recovery.snapshotPNG()
    else {
      throw Failure.window
    }
    let written = await onUtility {
      do {
        try mainPNG.write(to: output, options: .atomic)
        try emptyPNG.write(to: emptyOutput, options: .atomic)
        try recoveryPNG.write(to: recoveryOutput, options: .atomic)
        return true
      } catch {
        return false
      }
    }
    if !written { throw Failure.write }
  }

  private static let terminalBytes = Data(
    """
    \u{1b}[38;5;111m◆  Gemini 4 Neon (XHigh)\u{1b}[0m
    \u{1b}[2m   ~/projects/one-rust\u{1b}[0m

    \u{1b}[38;5;111m›\u{1b}[0m 检查会话切换后的输入焦点

    \u{1b}[38;5;150m●\u{1b}[0m 已确认终端视图复用同一个渲染器。
      切换时，新会话在首帧就绪后接收输入。

    \u{1b}[38;5;111m›\u{1b}[0m \u{1b}[?25l
    """.replacingOccurrences(of: "\n", with: "\r\n").utf8)

  private static func example(at now: Date) -> WorkspaceSnapshot {
    let projects: [WorkspaceSnapshot.Project] = [
      .init(id: 1, name: "one-rust", root: "/projects/one-rust"),
      .init(id: 2, name: "js-motion", root: "/projects/js-motion"),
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
    return WorkspaceSnapshot(
      projects: projects, profiles: [], sessions: sessions, runningCount: 1, preventSleep: true,
      focused: sessions[1].id,
      appActive: false, environmentRefresh: nil)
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
