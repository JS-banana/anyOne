import AppKit
import CAnyoneCore
import Observation
import Testing

@testable import AnyOneApp

@MainActor
struct WorkspaceSubcallWindowTests {
  @Test func switchingSessionsClosesDrawerStopsFollowAndReturnsEscapeToTerminal() throws {
    _ = NSApplication.shared
    let (snapshot, call) = fixture()
    let second = snapshot.sessions[1].id
    let terminal = TerminalView(argv: [])
    var commands: [String] = []
    let main = MainWindow(
      size: NSSize(width: 900, height: 600), terminal: terminal,
      submitSubcallCommand: { command, completed in
        switch command {
        case .followSubcallLog(let id, let stream):
          #expect(id == call.id && stream == .stderr)
          commands.append("follow")
        case .stopSubcallLog: commands.append("stop")
        default: Issue.record("Unexpected subcall command")
        }
        completed?(.success(.done))
      })
    defer { main.window.close() }
    main.showSnapshot(snapshot, selected: call.session, collapsed: [], now: Date(), preview: nil)
    main.openSubcall(call)
    let root = try #require(main.window.contentView)
    let drawer = try #require(subcallDrawer(in: root))
    #expect(drawer.window === main.window)
    #expect(main.window.firstResponder is NSTextView)
    #expect(commands == ["follow"])
    #expect(main.window.handleLogEscape?() == false)

    main.selectSession(second)
    #expect(main.selection == second)
    #expect(drawer.superview == nil)
    #expect(commands == ["follow", "stop"])
    #expect(main.window.firstResponder === terminal)

    var input: [TerminalInputEvent] = []
    terminal.sendInput = { input.append($0) }
    let escape = try #require(
      NSEvent.keyEvent(
        with: .keyDown, location: .zero, modifierFlags: [], timestamp: 0,
        windowNumber: main.window.windowNumber, context: nil, characters: "\u{1b}",
        charactersIgnoringModifiers: "\u{1b}", isARepeat: false, keyCode: 53))
    main.window.sendEvent(escape)
    #expect(input.last == .key(.init(escape, action: UInt32(ANYONE_KEY_PRESS))))
    #expect(commands == ["follow", "stop"])
  }

  @Test(arguments: [true, false]) func removalOnlyReturnsFocusFromTheDrawer(drawerFocused: Bool)
    throws
  {
    _ = NSApplication.shared
    let (snapshot, call) = fixture()
    let terminal = TerminalView(argv: [])
    let main = MainWindow(size: NSSize(width: 900, height: 600), terminal: terminal)
    defer { main.window.close() }
    main.showSnapshot(snapshot, selected: call.session, collapsed: [], now: Date(), preview: nil)
    main.openSubcall(call)
    let root = try #require(main.window.contentView)
    let drawer = try #require(subcallDrawer(in: root))
    try #require(main.window.firstResponder is NSTextView)
    let other = NSTextView(frame: NSRect(x: 0, y: 0, width: 100, height: 32))
    if !drawerFocused {
      root.addSubview(other)
      try #require(main.window.makeFirstResponder(other))
    }

    var removed = snapshot
    removed.subcallsBySession = [:]
    main.updateWorkspace(removed)
    #expect(drawer.superview == nil)
    #expect(main.window.firstResponder === (drawerFocused ? terminal : other))
  }

  @Test func sidebarClocksRunIndependentlyAndRefreshWhenVisibleAgain() throws {
    let (snapshot, _) = fixture()
    var withoutCalls = snapshot
    withoutCalls.subcallsBySession = [:]
    let state = SidebarState()
    defer { state.stopTimeRefresh() }
    state.content = WorkspaceSidebarContent(snapshot: withoutCalls)
    state.updateTimeRefresh(windowVisible: true, sidebarVisible: true, runningDrawer: false)
    let sessionTimer = try #require(state.sessionTimeRefresh)
    #expect(sessionTimer.timeInterval == 60)
    #expect(state.subcallTimeRefresh == nil)
    state.now = .distantPast
    sessionTimer.fire()
    #expect(state.now != .distantPast)

    state.content = WorkspaceSidebarContent(snapshot: snapshot)
    state.updateTimeRefresh(windowVisible: true, sidebarVisible: true, runningDrawer: false)
    let subcallTimer = try #require(state.subcallTimeRefresh)
    #expect(subcallTimer.timeInterval == 1)
    #expect(state.sessionTimeRefresh === sessionTimer)

    let observation = ClockObservation()
    withObservationTracking {
      _ = state.now
    } onChange: {
      MainActor.assumeIsolated { observation.sessionChanged = true }
    }
    withObservationTracking {
      _ = state.subcallNow
    } onChange: {
      MainActor.assumeIsolated { observation.subcallChanged = true }
    }
    subcallTimer.fire()
    #expect(observation.subcallChanged && !observation.sessionChanged)

    state.content = WorkspaceSidebarContent(snapshot: snapshot, collapsed: [1])
    state.updateTimeRefresh(windowVisible: true, sidebarVisible: true, runningDrawer: false)
    #expect(state.subcallTimeRefresh == nil && !subcallTimer.isValid)
    state.updateTimeRefresh(windowVisible: true, sidebarVisible: false, runningDrawer: true)
    #expect(state.subcallTimeRefresh?.isValid == true)
    #expect(state.sessionTimeRefresh == nil)

    state.content = WorkspaceSidebarContent(snapshot: snapshot)
    state.updateTimeRefresh(windowVisible: false, sidebarVisible: true, runningDrawer: true)
    #expect(state.sessionTimeRefresh == nil && state.subcallTimeRefresh == nil)
    state.now = .distantPast
    state.subcallNow = .distantPast
    state.updateTimeRefresh(windowVisible: true, sidebarVisible: true, runningDrawer: true)
    let refreshed = (state.now, state.subcallNow)
    #expect(refreshed.0 != .distantPast && refreshed.1 != .distantPast)
    state.updateTimeRefresh(windowVisible: true, sidebarVisible: true, runningDrawer: true)
    #expect(state.now == refreshed.0 && state.subcallNow == refreshed.1)

    state.content = WorkspaceSidebarContent(snapshot: withoutCalls)
    state.updateTimeRefresh(windowVisible: true, sidebarVisible: true, runningDrawer: false)
    #expect(state.sessionTimeRefresh?.isValid == true && state.subcallTimeRefresh == nil)
  }

  @MainActor private final class ClockObservation {
    var sessionChanged = false
    var subcallChanged = false
  }

  private func subcallDrawer(in view: NSView) -> WorkspaceSubcallDrawer? {
    if let drawer = view as? WorkspaceSubcallDrawer { return drawer }
    return view.subviews.lazy.compactMap { subcallDrawer(in: $0) }.first
  }

  private func fixture() -> (WorkspaceSnapshot, WorkspaceSnapshot.Subcall) {
    let now = Date()
    let sessions = ["原会话", "目标会话"].map { title in
      WorkspaceSnapshot.Session(
        id: UUID(), projectID: 1, cwd: "/tmp", agentKind: "shell", profileID: nil,
        model: nil, effort: nil, optionAsAlt: 0, title: title, lifecycle: AnyoneReady.rawValue,
        unread: false, coreID: nil, exitCode: nil, exitSignal: nil, lastError: nil,
        visible: false, displaced: false, createdAt: now, lastActiveAt: now)
    }
    let parent = sessions[0].id
    let call = WorkspaceSnapshot.Subcall(
      id: 1, session: parent, pid: 42, agentKind: "codex", model: "sol", effort: "high",
      cwd: "/tmp", startedAt: now, endedAt: nil, cpuNS: 0, stdinKind: 0,
      stdoutPath: nil, stderrPath: "/tmp/sample", resultPath: nil, warning: 0, warningLine: nil)
    return (
      WorkspaceSnapshot(
        projects: [.init(id: 1, name: "样例", root: "/tmp")], profiles: [], sessions: sessions,
        runningCount: 0, preventSleep: false, focused: parent, appActive: false,
        environmentRefresh: nil, subcallsBySession: [parent: [call]]),
      call
    )
  }
}
