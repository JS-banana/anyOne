import AppKit
import CAnyoneCore
import SwiftUI

struct UISnapshot: Sendable {
  static let scale: CGFloat = 2
  let output: URL
  let size: NSSize
  var appearance: SnapshotAppearance = .dark

  private func output(withSuffix suffix: String) -> URL {
    output.deletingLastPathComponent().appendingPathComponent(
      output.deletingPathExtension().lastPathComponent + "-\(suffix).png")
  }

  private enum Failure: Error {
    case terminal, window, write
  }

  @MainActor static func png(for view: NSView) -> Data? {
    view.layoutSubtreeIfNeeded()
    guard
      let bitmap = NSBitmapImageRep(
        bitmapDataPlanes: nil, pixelsWide: Int(view.bounds.width * scale),
        pixelsHigh: Int(view.bounds.height * scale),
        bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
        colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)
    else { return nil }
    bitmap.size = view.bounds.size
    view.cacheDisplay(in: view.bounds, to: bitmap)
    return bitmap.representation(using: .png, properties: [:])
  }

  @MainActor func render() async throws {
    let original = NSApp.appearance
    let originalContrast = Theme.previewContrast
    let originalTimeZone = NSTimeZone.default
    NSApp.appearance = appearance.native
    Theme.previewContrast = appearance.terminal.increasedContrast ? .increased : .standard
    // Clock and reset times follow Calendar.current. Pin it so images match on any Mac.
    NSTimeZone.default = TimeZone(identifier: "Asia/Shanghai")!
    defer {
      NSTimeZone.default = originalTimeZone
      Theme.previewContrast = originalContrast
      NSApp.appearance = original
    }
    let (terminal, telemetryTerminal) = await onUtility {
      let image = try? TerminalFixture.image(
        Self.terminalBytes(heading: "Gemini 4 Neon (XHigh)"),
        grid: TerminalGrid(cols: 132, rows: 48), scale: Self.scale, style: appearance.terminal)
      let telemetryImage = try? TerminalFixture.image(
        Self.terminalBytes(heading: "anyOne"), grid: TerminalGrid(cols: 132, rows: 48),
        scale: Self.scale, style: appearance.terminal)
      return (image, telemetryImage)
    }
    guard let terminal, let telemetryTerminal else { throw Failure.terminal }
    let now = Date(timeIntervalSince1970: 1_800_000_000)
    let populated = Self.example(at: now)
    guard let focused = populated.focused, let call = populated.subcallsBySession[focused]?.first
    else { throw Failure.window }
    let empty = WorkspaceSnapshot(
      projects: [], profiles: [], sessions: [], runningCount: 0, preventSleep: false,
      focused: nil, appActive: false,
      environmentRefresh: nil)

    let main = MainWindow(size: size)
    var outdated = populated
    outdated.daemonOutdated = true
    outdated.daemonAliveSessions = 8
    outdated.daemonGeneration = 1
    outdated.daemonAliveSessionsValid = true
    main.showSnapshot(
      outdated, selected: focused, collapsed: [3], now: now,
      preview: SnapshotTerminal(image: terminal))

    let picked = MainWindow(size: size)
    guard let destination = populated.projects.first else { throw Failure.window }
    picked.sidebarState.pickedDirectory = .init(
      project: destination.id, root: destination.root, cwd: "/projects/one-rust-wt/topic/src")
    picked.showSnapshot(
      populated, selected: focused, collapsed: [3], now: now,
      preview: SnapshotTerminal(image: terminal))
    guard let pickedPNG = picked.snapshotPNG() else { throw Failure.window }

    let expanded = MainWindow(size: size)
    expanded.showSnapshot(
      populated, selected: focused, collapsed: [3], now: now, expandedSubcalls: [focused],
      preview: SnapshotTerminal(image: terminal))
    guard let expandedPNG = expanded.snapshotPNG() else { throw Failure.window }
    expanded.showSnapshotLog(for: call, text: Self.stderrText)

    let repeated = Self.example(at: now, telemetry: true, repeatedTitles: true)
    let repeatedWindow = MainWindow(size: NSSize(width: 720, height: size.height))
    repeatedWindow.showSnapshot(
      repeated, selected: repeated.sessions.last?.id, collapsed: [2, 3], now: now,
      preview: SnapshotTerminal(image: telemetryTerminal))
    repeatedWindow.setSidebarPreferences(.init(width: 240, collapsed: [2, 3]), persist: false)
    guard let repeatedPNG = repeatedWindow.snapshotPNG() else { throw Failure.window }

    let embedded = Self.example(at: now, mixed: true, shellAgent: true)
    guard let owner = embedded.focused else { throw Failure.window }
    let shellWindow = MainWindow(size: size)
    shellWindow.showSnapshot(
      embedded, selected: owner, collapsed: [3], now: now, expandedSubcalls: [owner],
      preview: SnapshotTerminal(image: telemetryTerminal))
    guard let shellPNG = shellWindow.snapshotPNG(),
      let shellNarrowPNG = shellWindow.snapshotSidebarPNG(width: 240)
    else { throw Failure.window }

    let mixed = MainWindow(size: size)
    let mixedExample = Self.example(at: now, mixed: true)
    guard let mixedSession = mixedExample.focused else { throw Failure.window }
    mixed.showSnapshot(
      mixedExample, selected: mixedSession, collapsed: [3], now: now,
      expandedSubcalls: [mixedSession],
      preview: SnapshotTerminal(image: terminal))

    let replayWindow = MainWindow(size: size)
    let replay = Self.example(at: now, replay: AnyoneReplayTruncated.rawValue)
    replayWindow.showSnapshot(
      replay, selected: replay.focused, collapsed: [3], now: now,
      preview: SnapshotTerminal(image: terminal))
    guard let replayPNG = replayWindow.snapshotPNG() else { throw Failure.window }
    let recovery = MainWindow(size: size)
    recovery.showSnapshot(
      populated, selected: populated.sessions.first { $0.lifecycle == AnyoneStarting.rawValue }?.id,
      collapsed: [3], now: now, preview: nil)
    guard let connectingPNG = recovery.snapshotPNG() else { throw Failure.window }
    let adopted = Self.example(at: now, adopted: true)
    recovery.showSnapshot(
      adopted, selected: adopted.sessions.first { $0.adopted }?.id,
      collapsed: [3], now: now, preview: nil)
    guard let adoptedPNG = recovery.snapshotPNG() else { throw Failure.window }
    recovery.showSnapshot(
      populated, selected: populated.sessions.first { $0.recoveryConfirmation }?.id,
      collapsed: [3], now: now, preview: nil)

    let welcome = MainWindow(size: size)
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
    let compact = MainWindow(size: NSSize(width: 720, height: 440))
    compact.showSnapshot(empty, selected: nil, collapsed: [], now: now, preview: nil)
    compact.setSidebarPreferences(SidebarPreferences(width: 420), persist: false)
    compact.update(welcomeState)
    guard let compactPNG = compact.snapshotPNG() else { throw Failure.window }
    let added = WorkspaceSnapshot(
      projects: [.init(id: 1, name: "one-rust", root: "/projects/one-rust")],
      profiles: [], sessions: [], runningCount: 0, preventSleep: false,
      focused: nil, appActive: false, environmentRefresh: nil)
    compact.updateWorkspace(added)
    guard let projectPNG = compact.snapshotPNG() else { throw Failure.window }
    let populatedNarrow = MainWindow(size: NSSize(width: 720, height: 440))
    populatedNarrow.showSnapshot(
      populated, selected: nil, collapsed: [1, 3], now: now, preview: nil)
    populatedNarrow.setSidebarPreferences(.init(width: 420, collapsed: [1, 3]), persist: false)
    populatedNarrow.projectContext = 2
    let recent = MainWindow(size: size)
    recent.showSnapshot(populated, selected: nil, collapsed: [2, 3], now: now, preview: nil)
    guard let recentPNG = recent.snapshotPNG(),
      let recentNarrow = populatedNarrow.snapshotPNG()
    else { throw Failure.window }

    guard let mainPNG = main.snapshotPNG(), let emptyPNG = welcome.snapshotPNG(),
      let recoveryPNG = recovery.snapshotPNG(), let drawerPNG = expanded.snapshotPNG(),
      let mixedPNG = mixed.snapshotPNG(),
      let waiting = mixedExample.sessions.first(where: {
        WorkspaceSessionStatus($0.displayedStatus).needsInput
      }),
      let companionPNG = mixed.snapshotCompanionPNG(.waiting(waiting.id))
    else {
      throw Failure.window
    }
    expanded.showSnapshotLog(
      for: call, text: Self.stderrText.split(separator: "\n").suffix(4).joined(separator: "\n"),
      stopped: true)
    guard let stoppedDrawerPNG = expanded.snapshotPNG() else { throw Failure.window }
    guard let example = mixedExample.subcallsBySession[mixedSession]?.first else {
      throw Failure.window
    }
    mixed.openSubcall(example)
    guard let drawer = mixed.subcallDrawer, let subscription = drawer.timeline?.subscription else {
      throw Failure.window
    }
    drawer.receive(
      WorkspaceSubcallTimeline(
        id: example.id, subscription: subscription, status: .complete, model: "gpt-6.2-sol",
        effort: "high", tokens: 34_395,
        items: [
          .init(id: 1, kind: .task, text: "检查切换终端会话时的焦点恢复，补一个回归测试。"),
          .init(id: 2, kind: .message, text: "已定位到关闭详情时的焦点切换，正在验证快捷键行为。"),
          .init(
            id: 3, kind: .command, text: "swift test --filter FocusTests", exitCode: 1,
            succeeded: false),
          .init(id: 4, kind: .files, text: "Tests/FocusTests.swift", succeeded: true),
          .init(
            id: 5, kind: .command, text: "swift test --filter FocusTests", exitCode: 0,
            succeeded: true),
          .init(id: 6, kind: .reply, text: "修复了切换会话后的焦点恢复，相关测试已通过。"),
        ]))
    guard let timelinePNG = mixed.snapshotPNG() else { throw Failure.window }
    drawer.receive(
      WorkspaceSubcallTimeline(id: example.id, subscription: subscription, status: .conflict))
    guard let conflictPNG = mixed.snapshotPNG() else { throw Failure.window }
    var agyExample = mixedExample
    let agy = WorkspaceSnapshot.Subcall(
      id: 5, session: mixedSession, pid: 4832, agentKind: "agy", model: "gemini-4-neon-high",
      effort: "high",
      cwd: "/projects/one-rust/worktrees/sidebar", startedAt: now.addingTimeInterval(-24),
      endedAt: now.addingTimeInterval(-6), cpuNS: 257_000_000,
      stdinKind: AnyoneSubcallStdinDevNull.rawValue,
      stdoutPath: "/tmp/sidebar.json", stderrPath: nil, resultPath: nil,
      warning: AnyoneSubcallNoWarning.rawValue, warningLine: nil, eventLog: true)
    agyExample.subcallsBySession[mixedSession] = [agy]
    mixed.showSnapshot(
      agyExample, selected: mixedSession, collapsed: [3], now: now,
      expandedSubcalls: [mixedSession],
      preview: SnapshotTerminal(image: terminal))
    mixed.openSubcall(agy)
    guard let agyDrawer = mixed.subcallDrawer, let agyToken = agyDrawer.timeline?.subscription
    else {
      throw Failure.window
    }
    agyDrawer.receive(
      WorkspaceSubcallTimeline(
        id: agy.id, subscription: agyToken, status: .complete, model: "gemini-4-neon-high",
        effort: "high",
        tokens: 928,
        items: [
          .init(id: 1, kind: .task, text: "核对侧栏展开后键盘焦点的位置。"),
          .init(id: 2, kind: .reply, text: "展开不改变焦点，相关用例全部通过。"),
        ]))
    guard let agyPNG = mixed.snapshotPNG() else { throw Failure.window }
    let changes = Self.exampleChanges
    let gitExample = Self.example(
      at: now,
      git: .init(
        state: AnyoneGitReady.rawValue, branch: changes.branch, changedFiles: changes.total,
        added: changes.files.reduce(0) { $0 + $1.added },
        removed: changes.files.reduce(0) { $0 + $1.removed },
        cwd: changes.cwd, worktree: changes.worktree, revision: changes.revision))
    main.showSnapshot(
      gitExample, selected: gitExample.focused, collapsed: [3], now: now,
      preview: SnapshotTerminal(image: terminal))
    guard let changesPNG = main.snapshotChangesPNG(project: 1, list: changes) else {
      throw Failure.window
    }
    let readingPNGs = try filePreviews(in: main, list: changes)
    main.updateSystemMetrics(Self.exampleSystem)
    let history = Self.exampleHistory(at: now)
    guard let historyPNG = main.snapshotHistoryPNG(history, now: now) else { throw Failure.window }
    main.toggleSidebar(nil)
    guard let collapsedPNG = main.snapshotPNG() else { throw Failure.window }
    var activity = WorkspaceActivityView(
      WorkspaceSidebarContent(
        snapshot: gitExample, collapsed: [2, 3], selected: gitExample.focused))
    let activityPNG = try panelPNG(activity)
    activity.receive(Array(activity.items.dropFirst()), selected: gitExample.focused)
    let staleActivity = try panelPNG(activity)
    let quietActivity = try panelPNG(WorkspaceActivityView(.init()))
    let terminals = try await terminalPNGs(at: now, agent: terminal)
    let endings = try endPNGs(at: now, terminal: telemetryTerminal)
    let sidebars = try sidebarPNGs(at: now)
    let scenes = try await workspacePNGs()
    let moments = try companionPNGs(at: now, terminal: terminal)
    let telemetry = try telemetryPNGs(at: now, terminal: telemetryTerminal)
    let quotas = try quotaPNG(at: now)
    let balances = try quotaPNG(at: now, selected: false)
    let launch = try pickerPNG(kind: "codex", tools: welcomeState)
    let launchClaude = try pickerPNG(kind: "claude", tools: welcomeState)
    let launchAgy = try pickerPNG(kind: "agy", tools: welcomeState)
    let launchFirst = try pickerPNG(kind: "claude", tools: welcomeState, directory: nil)
    let launchMissing = try pickerPNG(kind: "pi", tools: welcomeState, directory: nil)
    let launchShell = try pickerPNG(kind: "shell", tools: welcomeState)
    let launchEmpty = try pickerPNG(kind: "", tools: welcomeState, profiles: [])
    let launchInvalid = try pickerPNG(
      kind: "codex", tools: welcomeState, draft: "invalid model", effort: "xhigh")
    let launchSearch = try pickerPNG(kind: "codex", tools: welcomeState, filter: "astra")
    let alternatives = (1...5).map { index in
      WorkspaceSnapshot.Profile(
        id: 10 + Int64(index), agentKind: "codex", name: "评审工作树与发布前检查 \(index)",
        model: "team/review-\(index)", effort: "medium", optionAsAlt: AnyoneAltBoth.rawValue,
        isDefault: false, sortOrder: 10 + Int64(index))
    }
    let launchMany = try pickerPNG(
      kind: "codex", tools: welcomeState, profiles: Self.presets() + alternatives, effort: "ultra")
    var unavailable = WelcomeState()
    unavailable.finish(nil, ms: 0)
    let launchUnknown = try pickerPNG(kind: "codex", tools: unavailable)
    unavailable.finish(
      .init(
        mode: "-lc",
        agents: [
          .init(kind: "codex", path: "/usr/local/bin/codex", nodeOK: false)
        ]), ms: 120)
    let launchNode = try pickerPNG(kind: "codex", tools: unavailable)
    let shortcuts = try panelPNG(WorkspaceShortcutGuide())
    let settings = try await settingsPNG(error: false)
    let settingsError = try await settingsPNG(error: true)
    var pages: [(String, Data)] = []
    for page in SettingsPage.allCases where page != .profiles {
      let png = try await settingsPNG(error: false, page: page)
      pages.append(("settings-" + String(describing: page), png))
    }
    pages.append(
      ("settings-quotas-narrow", try await settingsPNG(error: false, page: .quotas, compact: true)))
    pages.append(("settings-profiles-narrow", try await settingsPNG(error: true, compact: true)))
    for page in SettingsPage.allCases where page != .quotas && page != .profiles {
      let png = try await settingsPNG(error: false, page: page, compact: true)
      pages.append(("settings-" + String(describing: page) + "-narrow", png))
    }
    let settingsPages = pages
    let settingsLong = try await settingsPNG(
      error: false, args: "--no-daemon --sandbox read-only -c check_for_update_on_startup=false")
    let isolated = WorkspaceInstance.isolated(12345)
    let testWindow = MainWindow(size: NSSize(width: 720, height: size.height), instance: isolated)
    let isolatedSample = Self.example(at: now, telemetry: true)
    testWindow.showSnapshot(
      isolatedSample, selected: isolatedSample.focused, collapsed: [], now: now,
      preview: SnapshotTerminal(image: terminal))
    testWindow.toggleSidebar(nil)
    let testSettings = try await settingsPNG(error: false, instance: isolated)
    func sheetPNG(_ alert: NSAlert) throws -> Data {
      alert.window.appearance = testWindow.window.appearance
      alert.layout()
      guard let view = alert.window.contentView else { throw Failure.window }
      // The sheet's backdrop is normally composited by the window server.
      view.wantsLayer = true
      view.layer?.backgroundColor = Theme.popover.native.cgColor
      guard let png = Self.png(for: view) else { throw Failure.window }
      return png
    }
    guard let testPNG = testWindow.snapshotPNG(),
      let prompt = MainWindow.isolatedDirectoryPrompt(
        prompt: "添加项目", directory: nil, instance: isolated)
    else { throw Failure.window }
    let confirmation = try sheetPNG(
      MainWindow.daemonRestartAlert(aliveSessions: 3, instance: isolated))
    guard let active = isolatedSample.sessions.first(where: { $0.id == isolatedSample.focused }),
      case .confirm(let running) = testWindow.closeAction(for: active)
    else { throw Failure.window }
    let closing = try sheetPNG(
      MainWindow.closeAlert(
        for: active, instance: isolated, running: running,
        context: testWindow.closeContext(for: active.id)))
    let directoryPrompt = try sheetPNG(prompt.alert)
    let launchRisk = try sheetPNG(
      MainWindow.launchAlert(
        .init(agent: "agy", risks: UInt32(ANYONE_LAUNCH_BYPASS), recovery: UUID()),
        instance: isolated))
    let storeRebuilt = try sheetPNG(MainWindow.storeRebuiltAlert(instance: isolated))
    let pastePrompt = try sheetPNG(
      TerminalPaste.warningAlert(
        detail: TerminalPaste.text("one\r\ntwo\n").warningDetail, instance: isolated))
    let sheet = CompanionArtSheet(frame: NSRect(origin: .zero, size: CompanionArtSheet.size))
    guard let artwork = Self.png(for: sheet) else { throw Failure.window }
    let written = await onUtility {
      do {
        try mainPNG.write(to: output, options: .atomic)
        try testPNG.write(to: output(withSuffix: "isolated"), options: .atomic)
        try testSettings.write(to: output(withSuffix: "isolated-settings"), options: .atomic)
        try confirmation.write(to: output(withSuffix: "isolated-confirmation"), options: .atomic)
        try closing.write(to: output(withSuffix: "isolated-close"), options: .atomic)
        try directoryPrompt.write(to: output(withSuffix: "isolated-directory"), options: .atomic)
        try launchRisk.write(to: output(withSuffix: "isolated-launch-risk"), options: .atomic)
        try storeRebuilt.write(to: output(withSuffix: "isolated-rebuilt"), options: .atomic)
        try pastePrompt.write(to: output(withSuffix: "paste-warning"), options: .atomic)
        try emptyPNG.write(to: output(withSuffix: "empty"), options: .atomic)
        try compactPNG.write(to: output(withSuffix: "empty-compact"), options: .atomic)
        try projectPNG.write(to: output(withSuffix: "project-empty"), options: .atomic)
        try connectingPNG.write(to: output(withSuffix: "connecting"), options: .atomic)
        try adoptedPNG.write(to: output(withSuffix: "adopted"), options: .atomic)
        try recentPNG.write(to: output(withSuffix: "project-recent"), options: .atomic)
        try pickedPNG.write(to: output(withSuffix: "picked-directory"), options: .atomic)
        try recentNarrow.write(to: output(withSuffix: "project-recent-narrow"), options: .atomic)
        try recoveryPNG.write(to: output(withSuffix: "recovery"), options: .atomic)
        try replayPNG.write(to: output(withSuffix: "replay"), options: .atomic)
        try expandedPNG.write(to: output(withSuffix: "subcalls-expanded"), options: .atomic)
        try drawerPNG.write(to: output(withSuffix: "subcall-log"), options: .atomic)
        try stoppedDrawerPNG.write(to: output(withSuffix: "subcall-log-stopped"), options: .atomic)
        try repeatedPNG.write(to: output(withSuffix: "repeated-title"), options: .atomic)
        try shellPNG.write(to: output(withSuffix: "shell-agent"), options: .atomic)
        try shellNarrowPNG.write(to: output(withSuffix: "shell-agent-narrow"), options: .atomic)
        try mixedPNG.write(to: output(withSuffix: "mixed"), options: .atomic)
        try companionPNG.write(to: output(withSuffix: "companion"), options: .atomic)
        try artwork.write(to: output(withSuffix: "companion-art"), options: .atomic)
        try timelinePNG.write(to: output(withSuffix: "subcall-timeline"), options: .atomic)
        try conflictPNG.write(to: output(withSuffix: "subcall-conflict"), options: .atomic)
        try agyPNG.write(to: output(withSuffix: "subcall-agy"), options: .atomic)
        try changesPNG.write(to: output(withSuffix: "git-changes"), options: .atomic)
        for (suffix, png) in readingPNGs {
          try png.write(to: output(withSuffix: suffix), options: .atomic)
        }
        try historyPNG.write(to: output(withSuffix: "history"), options: .atomic)
        try collapsedPNG.write(to: output(withSuffix: "activity-toolbar"), options: .atomic)
        try activityPNG.write(to: output(withSuffix: "activity"), options: .atomic)
        try staleActivity.write(to: output(withSuffix: "activity-stale"), options: .atomic)
        try quietActivity.write(to: output(withSuffix: "activity-empty"), options: .atomic)
        try quotas.write(to: output(withSuffix: "quotas"), options: .atomic)
        try balances.write(to: output(withSuffix: "remaining-details"), options: .atomic)
        try launch.write(to: output(withSuffix: "launch"), options: .atomic)
        try launchClaude.write(to: output(withSuffix: "launch-claude"), options: .atomic)
        try launchAgy.write(to: output(withSuffix: "launch-agy"), options: .atomic)
        try launchFirst.write(to: output(withSuffix: "launch-first"), options: .atomic)
        try launchMissing.write(to: output(withSuffix: "launch-missing"), options: .atomic)
        try launchShell.write(to: output(withSuffix: "launch-shell"), options: .atomic)
        try launchEmpty.write(to: output(withSuffix: "launch-empty"), options: .atomic)
        try launchInvalid.write(to: output(withSuffix: "launch-invalid"), options: .atomic)
        try launchSearch.write(to: output(withSuffix: "launch-search"), options: .atomic)
        try launchMany.write(to: output(withSuffix: "launch-many"), options: .atomic)
        try launchUnknown.write(to: output(withSuffix: "launch-unknown"), options: .atomic)
        try launchNode.write(to: output(withSuffix: "launch-node"), options: .atomic)
        try shortcuts.write(to: output(withSuffix: "shortcuts"), options: .atomic)
        try settings.write(to: output(withSuffix: "settings"), options: .atomic)
        try settingsError.write(to: output(withSuffix: "settings-error"), options: .atomic)
        try settingsLong.write(to: output(withSuffix: "settings-long"), options: .atomic)
        for (suffix, png) in telemetry + sidebars + endings + settingsPages + moments + terminals
          + scenes
        {
          try png.write(to: output(withSuffix: suffix), options: .atomic)
        }
        return true
      } catch {
        return false
      }
    }
    if !written { throw Failure.write }
  }

  @MainActor private func terminalPNGs(at now: Date, agent: CGImage) async throws -> [(
    String, Data
  )] {
    let query = "ERROR"
    let capture = await onUtility {
      Result { () throws -> (CGImage, Int, Int) in
        let fonts = TerminalFonts(scale: Self.scale)
        let grid = TerminalGrid(cols: 112, rows: 42)
        let runtime = try TerminalRuntime()
        guard appearance.terminal.apply(to: runtime) else { throw Failure.terminal }
        let log = """
          \u{1b}[36m➜  Studio\u{1b}[0m  tail -f log/development.log

          10:11:58.214  \u{1b}[32mINFO \u{1b}[0m  server listening on 127.0.0.1:3000
          10:11:59.206  \u{1b}[32mINFO \u{1b}[0m  GET   /health      200     2 ms
          10:12:00.162  \u{1b}[31mERROR\u{1b}[0m  POST  /orders      500   813 ms   req_7f32
          10:12:00.165  \u{1b}[33mWARN \u{1b}[0m  retrying transaction
          10:12:00.522  \u{1b}[32mINFO \u{1b}[0m  POST  /orders      201   350 ms   req_7f32
          10:12:01.285  \u{1b}[32mINFO \u{1b}[0m  GET   /api/cart    200    23 ms
          10:12:02.008  \u{1b}[33mWARN \u{1b}[0m  pool limit reached
          10:12:02.441  \u{1b}[31mERROR\u{1b}[0m  POST  /orders      500   841 ms   req_7f3a
                               DatabaseTimeout: waiting for a connection
                               at createOrder (src/orders.ts:84:16)
                               at checkout (src/cart.ts:126:9)
          10:12:02.482  \u{1b}[32mINFO \u{1b}[0m  GET   /health      200     3 ms
          10:12:03.014  \u{1b}[32mINFO \u{1b}[0m  GET   /api/items   200    10 ms
          """
        let id = try runtime.replay(
          Data(log.replacingOccurrences(of: "\n", with: "\r\n").utf8), grid: grid,
          metrics: fonts.metrics)
        let input = TerminalInputSession(runtime: runtime, id: id)
        guard let hit = input.find(query, action: UInt32(ANYONE_FIND_FIRST)) else {
          throw Failure.terminal
        }
        let image = try TerminalRenderer().image(
          runtime: runtime.raw, id: id, grid: grid, fonts: fonts)
        return (image, hit.index, hit.total)
      }
    }
    let (image, index, total) = try capture.get()
    let atlas = WorkspaceSnapshot.Project(id: 4, name: "Atlas", root: "/projects/Atlas")
    let rows = ["本地服务", "请求日志", "请求日志"].enumerated().map { i, title in
      WorkspaceSnapshot.Session(
        id: UUID(), projectID: atlas.id,
        cwd: atlas.root + (i == 2 ? "/archive/Studio" : "/client/Studio"),
        agentKind: "shell", profileID: nil, model: nil, effort: nil,
        optionAsAlt: AnyoneAltBoth.rawValue, title: title, lifecycle: AnyoneReady.rawValue,
        unread: false, coreID: 100 + UInt64(i), exitCode: nil, exitSignal: nil, lastError: nil,
        visible: i == 1, displaced: false, createdAt: now,
        lastActiveAt: now.addingTimeInterval(-60 * Double(i)))
    }
    let log = rows[1].id
    let shell = MainWindow(size: size)
    shell.showSnapshot(
      .init(
        projects: [atlas], profiles: [], sessions: rows, runningCount: 0, preventSleep: false,
        focused: log, appActive: false, environmentRefresh: nil),
      selected: log, collapsed: [], now: now, preview: SnapshotTerminal(image: image),
      find: (query, index, total))
    let sample = Self.example(at: now, mixed: true, telemetry: true)
    let cards = Self.example(at: now, cards: true)
    let main = MainWindow(size: size)
    let running = sample.sessions[1]
    let projects = [atlas, sample.projects[0], cards.projects[2]]
    let sessions = [rows[1], running, sample.sessions[2], sample.sessions[3], cards.sessions[4]]
    let interrupted = WorkspaceSnapshot(
      projects: projects, profiles: [], sessions: sessions,
      runningCount: 1, preventSleep: true, focused: log, appActive: false,
      environmentRefresh: nil,
      subcallsBySession: sample.subcallsBySession, quotas: sample.quotas, system: sample.system)
    let alert = MainWindow(size: size)
    alert.showSnapshot(
      interrupted, selected: log, collapsed: [running.projectID], now: now,
      preview: SnapshotTerminal(image: image))
    alert.visitActivity(running.id)
    guard let call = alert.subcallDrawer?.call else { throw Failure.window }
    alert.showSnapshotLog(for: call, text: Self.stderrText)
    guard let child = alert.snapshotPNG() else { throw Failure.window }
    main.showSnapshot(
      interrupted, selected: log, collapsed: [], now: now, expandedSubcalls: [running.id],
      preview: SnapshotTerminal(image: agent))
    main.visitActivity(running.id, filter: .working)
    main.setSystemMetrics(true)
    guard let find = shell.snapshotPNG(), let back = main.snapshotPNG() else {
      throw Failure.window
    }
    main.updateWorkspace(
      .init(
        projects: projects, profiles: [], sessions: Array(sessions.dropFirst()),
        runningCount: 1, preventSleep: true, focused: running.id, appActive: false,
        environmentRefresh: nil, subcallsBySession: sample.subcallsBySession, quotas: sample.quotas,
        system: sample.system))
    guard let lost = main.snapshotPNG() else { throw Failure.window }
    return [
      ("terminal-find", find), ("activity-return", back),
      ("activity-subcall", child), ("activity-return-unavailable", lost),
    ]
  }

  @MainActor private func endPNGs(at now: Date, terminal: CGImage) throws -> [(String, Data)] {
    var result: [(String, Data)] = []
    for (suffix, empty, compact, signal) in [
      ("ended", true, false, false), ("ended-narrow", true, true, true),
      ("ended-output", false, false, true), ("ended-output-narrow", false, true, false),
    ] {
      let sample = Self.example(at: now, telemetry: true)
      let id = UUID()
      let session = WorkspaceSnapshot.Session(
        id: id, projectID: 1, cwd: "/projects/one-rust", agentKind: "codex", profileID: 2,
        model: "gpt-6.2-sol", effort: "high", optionAsAlt: AnyoneAltBoth.rawValue,
        title: compact ? "检查多个工作目录之间切换后的中文输入焦点和历史记录" : "重构 IO 线程",
        lifecycle: signal ? AnyoneError.rawValue : AnyoneExited.rawValue,
        unread: false, coreID: nil, exitCode: signal ? nil : 0, exitSignal: signal ? 15 : nil,
        lastError: signal ? "信号 15" : nil, visible: false, displaced: false,
        createdAt: now.addingTimeInterval(-7200), lastActiveAt: now,
        finishedRunUS: Int64((now.timeIntervalSince1970 - 2520) * 1_000_000),
        exitScreenEmpty: empty, usage: .init(quotaAccountID: 2, quotaPartner: false))
      var rows = sample.sessions
      rows[2] = session
      let snapshot = WorkspaceSnapshot(
        projects: sample.projects, profiles: sample.profiles, sessions: rows,
        runningCount: sample.runningCount, preventSleep: sample.preventSleep,
        focused: id, appActive: false, environmentRefresh: nil, quotas: sample.quotas)
      let main = MainWindow(size: compact ? NSSize(width: 720, height: 440) : size)
      main.showSnapshot(
        snapshot, selected: id, collapsed: [3], now: now,
        preview: empty ? nil : SnapshotTerminal(image: terminal))
      if compact { main.setSidebarPreferences(.init(width: 420), persist: false) }
      guard let png = main.snapshotPNG() else { throw Failure.window }
      result.append((suffix, png))
    }
    return result
  }

  @MainActor private func sidebarPNGs(at now: Date) throws -> [(String, Data)] {
    let cards = Self.example(at: now, cards: true)
    guard let selected = cards.focused else { throw Failure.window }
    let reference = MainWindow(
      size: NSSize(width: 1280, height: 812 + WorkspaceToolbarLayout.height))
    reference.showSnapshot(
      cards, selected: selected, collapsed: [], now: now, expandedSubcalls: [selected], preview: nil
    )
    guard let cardPNG = reference.snapshotSidebarPNG(width: 336) else { throw Failure.window }
    reference.showSnapshot(
      cards, selected: nil, collapsed: [], now: now, expandedSubcalls: [selected], preview: nil)
    guard let unselected = reference.snapshotSidebarPNG(width: 336) else { throw Failure.window }
    let terminal = cards.sessions[1]
    let project = WorkspaceSnapshot.Project(
      id: terminal.projectID, name: "preview", root: terminal.cwd)
    let single = WorkspaceSnapshot(
      projects: [project], profiles: cards.profiles, sessions: [terminal],
      runningCount: 0, preventSleep: false, focused: terminal.id, appActive: true,
      environmentRefresh: nil)
    let solo = MainWindow(size: NSSize(width: 1280, height: 812 + WorkspaceToolbarLayout.height))
    solo.showSnapshot(
      single, selected: terminal.id, collapsed: [], now: now, preview: nil)
    guard let one = solo.snapshotSidebarPNG(width: 336) else { throw Failure.window }

    let window = MainWindow(size: NSSize(width: 1100, height: 870 + WorkspaceToolbarLayout.height))
    let sample = Self.example(at: now, mixed: true, longNames: true)
    guard let parent = sample.focused else { throw Failure.window }
    window.showSnapshot(
      sample, selected: parent, collapsed: [3], now: now, expandedSubcalls: [parent], preview: nil)
    guard let narrow = window.snapshotSidebarPNG(width: 240),
      let standard = window.snapshotSidebarPNG(width: 300),
      let expanded = window.snapshotSidebarPNG(width: 390),
      let wide = window.snapshotSidebarPNG(width: 420),
      let contrast = window.snapshotSidebarPNG(width: 300, contrast: .increased)
    else { throw Failure.window }

    func boundary(_ height: Int) throws -> Data {
      let short = MainWindow(
        size: NSSize(width: 1100, height: height + Int(WorkspaceToolbarLayout.height)))
      short.showSnapshot(
        sample, selected: parent, collapsed: [3], now: now, expandedSubcalls: [parent], preview: nil
      )
      guard let png = short.snapshotSidebarPNG(width: 300) else { throw Failure.window }
      return png
    }

    let idle = sample.sessions.first { $0.lifecycle == AnyoneReady.rawValue }
    window.showSnapshot(
      sample, selected: idle?.id, collapsed: [3], now: now, expandedSubcalls: [parent], preview: nil
    )
    guard let idlePNG = window.snapshotSidebarPNG(width: 300) else { throw Failure.window }

    var tree = sample
    tree.subcallsBySession[parent]?[1].parentID = 1
    tree.subcallsBySession[parent]?[2].parentID = 3
    for (id, owner): (UInt64, UInt64?) in [(4, 1), (5, nil)] {
      let call = WorkspaceSnapshot.Subcall(
        id: id, session: parent, pid: 18032 + Int32(id), agentKind: "codex", model: "sol",
        effort: "high", cwd: "/projects/one-rust", startedAt: now.addingTimeInterval(-97),
        endedAt: nil, cpuNS: 0, stdinKind: AnyoneSubcallStdinPipeClosed.rawValue,
        stdoutPath: "/tmp/focus.stdout", stderrPath: nil, resultPath: nil,
        warning: AnyoneSubcallNoWarning.rawValue, warningLine: nil, parentID: owner)
      tree.subcallsBySession[parent]?.append(call)
    }
    window.showSnapshot(
      tree, selected: parent, collapsed: [3], now: now, expandedSubcalls: [parent], preview: nil)
    guard let deep = window.snapshotSidebarPNG(width: 420),
      let deepNarrow = window.snapshotSidebarPNG(width: 240)
    else { throw Failure.window }

    var overflow = Self.example(at: now, extraRunning: 2)
    guard let focused = overflow.focused, let first = overflow.subcallsBySession[focused]?.first
    else { throw Failure.window }
    for i in 3...8 {
      let call = WorkspaceSnapshot.Subcall(
        id: UInt64(i), session: focused, pid: first.pid + Int32(i),
        agentKind: i.isMultiple(of: 2) ? "claude" : "codex", model: nil, effort: nil,
        cwd: "/projects/one-rust/task-\(i)", startedAt: now.addingTimeInterval(Double(-i)),
        endedAt: nil, cpuNS: 0, stdinKind: AnyoneSubcallStdinPipeClosed.rawValue,
        stdoutPath: nil, stderrPath: nil, resultPath: nil, warning: 0, warningLine: nil)
      overflow.subcallsBySession[focused]?.append(call)
    }
    window.showSnapshot(
      overflow, selected: focused, collapsed: [3], now: now, expandedSubcalls: [focused],
      preview: nil)
    guard let many = window.snapshotSidebarPNG(width: 300) else { throw Failure.window }
    window.showSnapshot(
      overflow, selected: nil, collapsed: [1, 3], now: now, preview: nil)
    guard let collapsed = window.snapshotSidebarPNG(width: 240) else { throw Failure.window }

    let repeated = Self.example(at: now, repeatedTitles: true)
    window.showSnapshot(
      repeated, selected: repeated.sessions.last?.id, collapsed: [2, 3], now: now, preview: nil)
    guard let repeatedPNG = window.snapshotSidebarPNG(width: 240) else { throw Failure.window }
    let sixteen = Self.example(at: now, extraProjects: 13)
    window.showSnapshot(
      sixteen, selected: sixteen.focused, collapsed: [2, 3], now: now, preview: nil)
    guard let individual = window.snapshotSidebarPNG(width: 420) else { throw Failure.window }
    let limit = SidebarArch(width: 240).capacity
    let full = Self.example(at: now, extraProjects: limit - sample.projects.count)
    window.showSnapshot(full, selected: full.focused, collapsed: [2, 3], now: now, preview: nil)
    guard let dense = window.snapshotSidebarPNG(width: 240) else { throw Failure.window }
    let grouped = Self.example(at: now, extraProjects: limit + 1 - sample.projects.count)
    window.showSnapshot(
      grouped, selected: grouped.focused, collapsed: [2, 3], now: now, preview: nil)
    guard let buckets = window.snapshotSidebarPNG(width: 240) else { throw Failure.window }
    window.setCompanionVisible(false)
    guard let hidden = window.snapshotSidebarPNG(width: 300) else { throw Failure.window }
    return [
      ("sidebar-cards", cardPNG),
      ("sidebar-unselected", unselected), ("sidebar-single", one),
      ("sidebar-bridge-dense", dense), ("sidebar-bridge-grouped", buckets),
      ("sidebar-bridge-individual", individual),
      ("sidebar-bridge-hidden", hidden),
      ("sidebar-narrow", narrow), ("sidebar-standard", standard), ("sidebar-wide", wide),
      ("sidebar-expanded", expanded),
      ("sidebar-499", try boundary(499)), ("sidebar-500", try boundary(500)),
      ("sidebar-idle", idlePNG), ("sidebar-overflow", many),
      ("sidebar-collapsed", collapsed), ("sidebar-contrast", contrast),
      ("sidebar-deep", deep), ("sidebar-deep-narrow", deepNarrow),
      ("sidebar-repeated", repeatedPNG),
    ]
  }

  @MainActor private func workspacePNGs() async throws -> [(String, Data)] {
    var result: [(String, Data)] = []
    var tools = WelcomeState()
    tools.read(
      Detection(
        mode: "-lc",
        agents: AgentAppearance.kinds.filter { $0 != "shell" }.map {
          Agent(kind: $0, path: "/bin/\($0)", nodeOK: true)
        }))
    for busy in [false, true] {
      let terminal = await onUtility {
        try? TerminalFixture.image(
          WorkspaceScenes.terminal(busy: busy), grid: .init(cols: 160, rows: 55),
          scale: Self.scale, style: appearance.terminal)
      }
      guard let terminal else { throw Failure.terminal }
      let snapshot = WorkspaceScenes.snapshot(busy: busy)
      let collapsed: Set<Int64> = [busy ? 3 : 2]
      let main = MainWindow(size: size)
      main.showSnapshot(
        snapshot, selected: snapshot.focused, collapsed: collapsed, now: WorkspaceScenes.now,
        preview: SnapshotTerminal(image: terminal))
      let sizes: [(String, CGFloat)] =
        busy
        ? [("busy", 308), ("busy-narrow", 240), ("busy-wide", 420)] : [("idle", 308)]
      for (name, width) in sizes {
        main.setSidebarPreferences(
          .init(width: width, quotas: .init(style: .ring), collapsed: collapsed), persist: false)
        guard let png = main.snapshotPNG() else { throw Failure.window }
        result.append((name, png))
      }
      if busy {
        main.setSidebarPreferences(
          .init(width: 308, quotas: .init(style: .ring), collapsed: collapsed), persist: false)
        guard
          let archive = main.snapshotHistoryPNG(WorkspaceScenes.history, now: WorkspaceScenes.now)
        else { throw Failure.window }
        result.append(("history-project", archive))
        let excerpt = WorkspaceExcerptPanel(
          session: snapshot.sessions[0], project: snapshot.projects[0].name)
        main.titleBarState.excerptOpen = true
        excerpt.show(in: main.window, trigger: nil)
        let turns = WorkspaceScenes.excerpt
        let variants: [(String, WorkspaceExcerpt)] = [
          ("recent", .ready(turns)), ("prompts", .ready(turns)),
          ("question", .ready([.init(date: turns[0].date, prompt: turns[0].prompt, reply: nil)])),
          ("excerpt-empty", .ready([])), ("excerpt-denied", .denied), ("excerpt-changed", .changed),
        ]
        for (name, body) in variants {
          excerpt.receive(body)
          excerpt.selectPrompts(name == "prompts")
          guard let png = main.snapshotPNG() else { throw Failure.window }
          result.append((name, png))
        }
        excerpt.close()
        main.titleBarState.excerptOpen = false
        main.showSnapshot(
          snapshot, selected: snapshot.focused, collapsed: collapsed, now: WorkspaceScenes.now,
          preview: nil, find: ("焦点", 3, 3))
        main.setSidebarPreferences(
          .init(width: 308, quotas: .init(style: .ring), collapsed: collapsed), persist: false)
        guard let find = main.snapshotPNG() else { throw Failure.window }
        result.append(("search", find))
      } else {
        for (index, kind) in [(0, "codex"), (1, "agy")] {
          let project = snapshot.projects[index]
          guard
            let key = main.sidebarState.launchAnchors.object(forKey: NSNumber(value: project.id))
          else {
            throw Failure.window
          }
          let picker = LaunchPickerState(
            profiles: snapshot.profiles, preferred: kind, fallback: nil,
            directory: project.root, fromSubcall: false, tools: tools)
          picker.targetName = project.name
          picker.verified = .init(request: 1, worktree: project.root, branch: "main")
          picker.locations = [project.root]
          picker.onChooseDirectory = {}
          main.showPicker(picker, at: key.bounds, in: key, edge: .maxX, project: project.id)
          guard let profile = picker.selected else { throw Failure.window }
          func capture(_ name: String) throws {
            guard let png = main.snapshotPNG() else { throw Failure.window }
            result.append((name, png))
          }
          if index == 0 { try capture("menu") }
          picker.expand(profile.id, keyboard: false)
          try capture(index == 0 ? "hover" : "second-hover")
          if index == 0 {
            if let target = picker.models.first(where: { $0.id == "gpt-6.2-astra" }) {
              picker.choose(target)
            }
            picker.setEffort("xhigh")
            try capture("edited")
          }
          main.closePicker()
        }
      }
    }
    result.append(
      (
        "launch-project",
        try pickerPNG(
          kind: "codex", tools: tools, directory: WorkspaceScenes.root,
          profiles: WorkspaceScenes.profiles)
      ))
    return result
  }

  @MainActor private func pickerPNG(
    kind: String, tools: WelcomeState,
    directory: String? = "/projects/one-rust-wt/topic/src",
    profiles: [WorkspaceSnapshot.Profile]? = nil, draft: String? = nil, effort: String? = nil,
    filter: String? = nil
  ) throws -> Data {
    var profiles = profiles ?? Self.presets()
    if kind == "agy", let index = profiles.firstIndex(where: { $0.agentKind == kind }) {
      profiles[index].extraArgs = "--dangerously-skip-permissions"
      profiles[index].launchRisks = UInt32(ANYONE_LAUNCH_BYPASS)
    }
    let state = LaunchPickerState(
      profiles: profiles, preferred: kind, fallback: nil,
      directory: directory, fromSubcall: kind == "agy", tools: tools)
    if directory != WorkspaceScenes.root, let selected = state.selected,
      selected.agentKind != "shell"
    {
      state.expand(selected.id, keyboard: false)
    }
    if let draft { state.model = draft }
    state.modelQuery = filter
    if let effort { state.setEffort(effort) }
    if directory == WorkspaceScenes.root {
      state.verified = .init(request: 1, worktree: WorkspaceScenes.root, branch: "main")
    } else if directory != nil {
      state.verified = .init(request: 1, worktree: "/projects/one-rust-wt/topic", branch: "topic")
    }
    let view = NSHostingView(rootView: LaunchPicker(state: state))
    let window = NSWindow(
      contentRect: NSRect(origin: .zero, size: view.fittingSize), styleMask: .borderless,
      backing: .buffered, defer: false)
    window.isReleasedWhenClosed = false
    defer { window.close() }
    window.contentView = view
    guard let image = Self.png(for: view) else { throw Failure.window }
    return image
  }

  private static func presets(args: String = "--no-daemon") -> [WorkspaceSnapshot.Profile] {
    AgentAppearance.kinds.enumerated().map { index, kind in
      WorkspaceSnapshot.Profile(
        id: Int64(index + 1), agentKind: kind, name: AgentAppearance.name(kind),
        model: kind == "codex" ? "gpt-6.2-sol" : kind == "agy" ? "gemini-4-neon-high" : nil,
        effort: kind == "codex" ? "high" : nil, optionAsAlt: AnyoneAltBoth.rawValue,
        isDefault: true, extraArgs: kind == "codex" ? args : "",
        extraEnv: kind == "codex" ? "RUST_LOG=warn\nTZ=Asia/Taipei" : "",
        sortOrder: Int64(index))
    }
  }

  @MainActor private func settingsPNG(
    error: Bool, args: String = "--no-daemon", instance: WorkspaceInstance = .standard,
    page: SettingsPage = .profiles, compact: Bool = false
  ) async throws -> Data {
    let settings = ProfileSettingsWindow(instance: instance, page: page)
    defer { settings.window.close() }
    settings.state.sourceRevision = "0123abcdef"
    settings.state.appearance.mode = appearance.terminal.palette == .paper ? .light : .dark
    if compact {
      settings.window.setContentSize(settings.window.contentMinSize)
      settings.state.quotas.style = .bar
      settings.state.quotas.value = .used
      settings.state.metrics = true
    }
    if instance != .standard { settings.subcallPreferences.autoOpen = true }
    let presets = Self.presets(args: args)
    settings.receive(presets)
    settings.select(2)
    if error {
      let value = "--no-daemon '未闭合"
      settings.setValue(value, for: .extraArgs)
      settings.commit(.extraArgs, value: value)
    }
    settings.window.contentView?.layoutSubtreeIfNeeded()
    settings.window.displayIfNeeded()
    guard let view = settings.window.contentView, let png = Self.png(for: view) else {
      throw Failure.window
    }
    return png
  }

  @MainActor private func companionPNGs(at now: Date, terminal: CGImage) throws -> [(String, Data)]
  {
    var sample = Self.example(at: now, telemetry: true, pending: false)
    sample.completedToday = 12
    sample.completedYesterday = 8
    var active = Self.example(at: now, telemetry: true)
    active.completedToday = sample.completedToday
    active.completedYesterday = sample.completedYesterday
    let panel = CompanionOverview(
      activity: WorkspaceSidebarContent(snapshot: active, selected: active.focused).activity,
      snapshot: active, display: .init(), recap: true, now: now)
    let window = MainWindow(size: size)
    let narrow = MainWindow(size: NSSize(width: 720, height: size.height))
    guard let parent = sample.focused,
      let done = sample.sessions.first(where: { $0.unread && $0.lifecycle == AnyoneReady.rawValue }
      ),
      let call = sample.subcallsBySession[parent]?.first(where: {
        $0.warning == AnyoneSubcallWarningWaitingStdin.rawValue
      }),
      let limit = sample.quotas.first(where: { $0.usedPercent == 75 })
    else { throw Failure.window }
    for (main, width) in [(window, 420), (narrow, 240)] {
      main.showSnapshot(
        sample, selected: parent, collapsed: [3], now: now, expandedSubcalls: [parent],
        preview: SnapshotTerminal(image: terminal))
      main.setSidebarPreferences(.init(width: CGFloat(width), collapsed: [3]), persist: false)
    }
    guard let donePNG = window.snapshotCompanionPNG(.finished(done.id, 720)),
      let stalled = window.snapshotCompanionPNG(.stalled(parent, call.id)),
      let rest = window.snapshotCompanionPNG(.rest),
      let recap = window.snapshotCompanionPNG(.recap(20_261_215)),
      let quota = narrow.snapshotCompanionPNG(.low(limit))
    else { throw Failure.window }
    return [
      ("companion-now", try panelPNG(CompanionOverviewView(content: panel))),
      ("companion-done", donePNG), ("companion-stalled", stalled), ("companion-quota", quota),
      ("companion-rest", rest), ("companion-recap", recap),
    ]
  }

  private static func quotaWorkspace(at now: Date) -> WorkspaceSnapshot {
    let sample = Self.example(at: now, cards: true)
    var sessions = sample.sessions
    sessions[0].usage = .init(outputTokensPerSecond: 72.4, quotaAccountID: 1, quotaPartner: false)
    sessions[2].usage = .init(quotaAccountID: 2, quotaPartner: false)
    sessions[3].usage = .init(outputTokensPerSecond: 48.5)
    sessions[4].usage = .init(quotaAccountID: 3, quotaPartner: false)
    var observations: [WorkspaceSnapshot.Quota] = []
    for (id, kind, five, week, age): (UInt32, String, Double, Double, TimeInterval) in [
      (1, "claude", 37, 72, 0), (2, "codex", 63, 91, 120), (3, "agy", 19, 54, 360),
    ] {
      let seen = now.addingTimeInterval(-age)
      observations.append(
        .init(
          agentKind: kind, accountID: id, window: "5h", usedPercent: five,
          resetsAt: now.addingTimeInterval(8100), observedAt: seen,
          validUntil: now.addingTimeInterval(8100)))
      observations.append(
        .init(
          agentKind: kind, accountID: id, window: "7d", usedPercent: week,
          resetsAt: kind == "codex" ? nil : now.addingTimeInterval(280800), observedAt: seen,
          validUntil: kind == "codex"
            ? seen.addingTimeInterval(604800) : now.addingTimeInterval(280800)))
    }
    return WorkspaceSnapshot(
      projects: sample.projects, profiles: sample.profiles, sessions: sessions,
      runningCount: sample.runningCount, preventSleep: true, focused: sample.focused,
      appActive: false, environmentRefresh: nil, subcallsBySession: sample.subcallsBySession,
      quotas: observations)
  }

  @MainActor private func quotaPNG(at now: Date, selected: Bool = true) throws -> Data {
    let sample = selected ? Self.quotaWorkspace(at: now) : Self.example(at: now, telemetry: true)
    let content = WorkspaceQuotaContent(
      session: selected ? sample.sessions.first : nil, quotas: sample.quotas, now: now)
    return try panelPNG(WorkspaceQuotaView(content: content))
  }

  @MainActor private func panelPNG(_ panel: some View) throws -> Data {
    let view = NSHostingView(rootView: panel)
    let window = NSWindow(
      contentRect: NSRect(origin: .zero, size: view.fittingSize), styleMask: .borderless,
      backing: .buffered, defer: false)
    window.isReleasedWhenClosed = false
    defer { window.close() }
    window.contentView = view
    guard let image = Self.png(for: view) else { throw Failure.window }
    return image
  }

  @MainActor private func telemetryPNGs(at now: Date, terminal: CGImage) throws -> [(String, Data)]
  {
    let full = MainWindow(size: size)
    let narrow = MainWindow(size: NSSize(width: 900, height: size.height))
    let overview = MainWindow(size: size)
    let overviewNarrow = MainWindow(size: NSSize(width: 720, height: size.height))
    let overviewCompact = MainWindow(size: NSSize(width: 940, height: size.height))
    let long = MainWindow(size: NSSize(width: 720, height: size.height))
    let longNames = Self.example(
      at: now, telemetry: true, longNames: true,
      git: .init(
        state: AnyoneGitReady.rawValue, branch: "feature/restore-workspace-selection-and-history",
        changedFiles: 12))
    let sample = Self.example(at: now, telemetry: true)
    let expired = Self.example(at: now, telemetry: true, expired: true)
    let cards = Self.quotaWorkspace(at: now)
    let compact = MainWindow(size: .init(width: 888, height: size.height))
    let limits = [
      WorkspaceSnapshot.Quota(
        agentKind: "codex", accountID: 2, window: "5h", usedPercent: 44,
        resetsAt: now.addingTimeInterval(-1), observedAt: now.addingTimeInterval(-7200),
        validUntil: now.addingTimeInterval(-1)),
      .init(
        agentKind: "codex", accountID: 2, window: "7d", usedPercent: 100,
        resetsAt: nil, observedAt: now, validUntil: now.addingTimeInterval(604800)),
      .init(
        agentKind: "codex", accountID: 5, window: "5h", usedPercent: 15,
        resetsAt: now.addingTimeInterval(5400), observedAt: now,
        validUntil: now.addingTimeInterval(5400)),
    ]
    let details = WorkspaceQuotaContent(session: cards.sessions[2], quotas: limits, now: now)
    let edgeCases = try panelPNG(WorkspaceQuotaView(content: details))
    let multiAccount = MainWindow(
      size: NSSize(width: 720, height: size.height), instance: .isolated(12345))
    var many = longNames
    for agent in ["claude", "agy", "codex"] {
      many.quotas.append(
        .init(
          agentKind: agent, accountID: 12, window: "5h", usedPercent: 2.5,
          resetsAt: now.addingTimeInterval(60), observedAt: now,
          validUntil: now.addingTimeInterval(60)))
    }

    return try [
      ("remaining", overview, sample, "", false),
      ("remaining-compact", overviewCompact, sample, "", false),
      ("remaining-narrow", overviewNarrow, longNames, "", false),
      ("remaining-accounts", multiAccount, many, "", false),
      ("quota-used-bar", full, sample, "codex", true),
      ("quota-used-bar-narrow", overviewNarrow, longNames, "", false),
      ("quota-text", full, sample, "claude", false),
      ("quota-ring", full, sample, "claude", false),
      ("quota-session", MainWindow(size: size), cards, "claude", true),
      ("quota-codex-narrow", compact, cards, "claude", true),
      ("quota-pi", MainWindow(size: size), cards, "pi", true),
      ("telemetry-claude", full, sample, "claude", true),
      ("telemetry-codex", full, sample, "codex", false),
      ("telemetry-expired", full, expired, "claude", false),
      ("telemetry-terminal", full, sample, "shell", false),
      ("telemetry-agy", full, sample, "agy", false),
      ("telemetry-system", full, sample, "claude", false),
      ("telemetry-narrow", narrow, sample, "claude", true),
      ("telemetry-long", long, longNames, "claude", true),
    ].map { suffix, window, snapshot, kind, installPreview in
      let reference = suffix == "quota-session"
      window.showSnapshot(
        snapshot, selected: snapshot.sessions.first { $0.agentKind == kind }?.id,
        collapsed: reference ? [] : [3], now: now,
        expandedSubcalls: reference ? [cards.sessions[0].id] : [],
        preview: installPreview ? SnapshotTerminal(image: terminal) : nil)
      if suffix.hasPrefix("quota-used-bar") {
        window.setQuotaPreferences(.init(value: .used, style: .bar))
      } else if suffix == "quota-text" {
        window.setQuotaPreferences(.init(window: .automatic, style: .text))
      } else if suffix == "quota-ring" {
        window.setQuotaPreferences(.init(style: .ring))
      } else if reference {
        window.setSidebarPreferences(.init(width: 336), persist: false)
      } else if suffix == "quota-codex-narrow" {
        window.setSidebarPreferences(.init(width: 282, collapsed: [1]), persist: false)
        window.visitActivity(cards.sessions[2].id)
      }
      if suffix == "telemetry-system" || suffix == "telemetry-narrow" {
        window.setSystemMetrics(true)
      }
      guard let png = window.snapshotPNG() else { throw Failure.window }
      return (suffix, png)
    } + [("quota-configurations", edgeCases)]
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

  private static func terminalBytes(heading: String) -> Data {
    Data(
      """
      \u{1b}[34m◆  \(heading)\u{1b}[0m
      \u{1b}[2m   ~/projects/one-rust\u{1b}[0m

      \u{1b}[34m›\u{1b}[0m 检查会话切换后的输入焦点

      \u{1b}[32m●\u{1b}[0m 已确认终端视图复用同一个渲染器。
        切换时，新会话在首帧就绪后接收输入。

      \u{1b}[34m›\u{1b}[0m \u{1b}[?25l
      """.replacingOccurrences(of: "\n", with: "\r\n").utf8)
  }

  @MainActor
  private func filePreviews(in main: MainWindow, list: WorkspaceGitChanges) throws -> [String: Data]
  {
    guard let tree = list.worktree else { throw Failure.window }
    var results: [String: Data] = [:]
    defer { main.terminalPane.showFile(nil) }
    let head = "93ab7c79d73f8e8f9c56c1ef00a5910a3eed0c80"
    let rows: [WorkspaceFileDocument.Line] = [
      .init(kind: .hunk, old: 0, new: 0, text: "@@ -112,7 +112,10 @@"),
      .init(kind: .context, old: 112, new: 112, text: "impl Activity {"),
      .init(kind: .context, old: 113, new: 113, text: "    fn visible(&self) -> bool {"),
      .init(kind: .removed, old: 114, new: 0, text: "        self.active"),
      .init(kind: .added, old: 0, new: 114, text: "        self.active && self.focused"),
      .init(kind: .context, old: 115, new: 115, text: "    }"),
      .init(kind: .context, old: 116, new: 116, text: ""),
      .init(kind: .context, old: 117, new: 117, text: "    fn acknowledge(&mut self) {"),
      .init(kind: .removed, old: 118, new: 0, text: "        self.pending = false;"),
      .init(kind: .added, old: 0, new: 118, text: "        if self.visible() {"),
      .init(kind: .added, old: 0, new: 119, text: "            // 等待当前帧可见"),
      .init(kind: .added, old: 0, new: 120, text: "            self.mark_seen();"),
      .init(kind: .added, old: 0, new: 121, text: "        }"),
    ]
    let view = WorkspaceFilePreviewView(
      file: list.files[2], worktree: tree, branch: list.branch, canOpen: true)
    func capture(_ name: String) throws {
      guard let image = main.snapshotPNG() else { throw Failure.window }
      results[name] = image
    }
    main.terminalPane.showFile(view)
    view.show(
      .init(
        token: 5, mode: .diff, head: head, previousPath: nil,
        allowsDiff: true, truncated: false, lines: rows))
    try capture("git-preview")
    main.terminalPane.showFile(view, expanded: true)
    try capture("git-preview-expanded")
    let note = WorkspaceFilePreviewView(
      file: list.files[3], worktree: tree, branch: list.branch, canOpen: true)
    main.terminalPane.showFile(note)
    let markdown = [
      "# 会话状态", "", "## 等待用户", "", "- 确认权限", "- 回答问题", "- 登录工具", "", "## 查看结果", "", "返回工作树，检查实际改动。",
    ]
    note.show(
      .init(
        token: 6, mode: .source, head: head, previousPath: Array("docs/status.md".utf8),
        allowsDiff: true, truncated: true,
        lines: markdown.enumerated().map {
          .init(kind: .text, old: 0, new: $0.offset + 1, text: $0.element)
        }))
    try capture("git-preview-markdown")
    note.setOpenEnabled(false)
    note.showIssue(WorkspaceFileIssue.changed.message, canRefresh: true)
    try capture("git-preview-stale")
    return results
  }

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
      .init(
        path: Array("resources/preview.png".utf8), kind: AnyoneGitModified.rawValue,
        added: 0, removed: 0, binary: true),
      .init(
        path: Array("src/workspace/sidebar.rs".utf8), kind: AnyoneGitConflicted.rawValue,
        added: 0, removed: 0),
    ]
    return WorkspaceGitChanges(
      files: files, total: files.count, revision: 8, cwd: "/projects/one-rust-wt/panels/src",
      worktree: "/projects/one-rust-wt/panels", branch: "feat/panels")
  }

  private static func exampleHistory(at now: Date) -> [WorkspaceHistoryRow] {
    [
      .init(
        id: UUID(), projectID: 1, projectName: "one-rust", agent: "codex",
        title: "检查终端恢复后的输入焦点", model: "gpt-6.2-sol", effort: "high",
        createdAt: now.addingTimeInterval(-4_800), archivedAt: now.addingTimeInterval(-360),
        cwd: "/projects/one-rust/worktrees/input", recovery: .resume),
      .init(
        id: UUID(), projectID: 1, projectName: "one-rust", agent: "claude",
        title: nil, model: "claude-opus-4-8", effort: "medium",
        createdAt: now.addingTimeInterval(-10_800), archivedAt: now.addingTimeInterval(-7_200),
        cwd: "/projects/one-rust", recovery: .fresh),
      .init(
        id: UUID(), projectID: 2, projectName: "js-motion", agent: "pi",
        title: "回看动画帧率", model: "gpt-6.2-sol", effort: "low",
        createdAt: now.addingTimeInterval(-2_160), archivedAt: now.addingTimeInterval(-40),
        cwd: "/projects/js-motion/src", recovery: .unavailable("无法核实原对话")),
    ]
  }

  private static func example(
    at now: Date, mixed: Bool = false, telemetry: Bool = false, expired: Bool = false,
    longNames: Bool = false, extraRunning: Int = 0, shellAgent: Bool = false,
    repeatedTitles: Bool = false, extraProjects: Int = 0, cards: Bool = false, pending: Bool = true,
    replay: UInt32 = AnyoneNoReplay.rawValue, adopted: Bool = false,
    git: WorkspaceGitSummary = .init(
      state: AnyoneGitReady.rawValue, branch: "main", changedFiles: 12, added: 1887, removed: 909)
  ) -> WorkspaceSnapshot {
    var projects: [WorkspaceSnapshot.Project] =
      if cards {
        [
          .init(
            id: 1, name: "anyOne", root: "/projects/anyOne",
            git: .init(
              state: AnyoneGitReady.rawValue, branch: "feat/sidebar", changedFiles: 6, added: 148,
              removed: 36, cwd: "/projects/anyOne", worktree: "/projects/anyOne")),
          .init(
            id: 2, name: "Atlas", root: "/projects/Atlas",
            git: .init(
              state: AnyoneGitReady.rawValue, branch: "main", changedFiles: 2, added: 23, removed: 8
            )),
          .init(
            id: 3, name: "Notes", root: "/projects/Notes",
            git: .init(
              state: AnyoneGitReady.rawValue, branch: "docs/update", changedFiles: 3, added: 52,
              removed: 13)),
        ]
      } else {
        [
          .init(
            id: 1, name: longNames ? "workspace-session-recovery-and-presentation" : "one-rust",
            root: "/projects/one-rust", git: git),
          .init(
            id: 2, name: "js-motion", root: "/projects/js-motion",
            git: .init(
              state: AnyoneGitReady.rawValue, branch: "feature/sidebar-keyboard-navigation")),
          .init(id: 3, name: "rust-tui", root: "/projects/rust-tui"),
        ]
      }
    var nextID: UInt64 = 0
    func session(
      _ project: Int, _ agent: String, _ title: String?, _ lifecycle: UInt32,
      age: TimeInterval, model: String? = nil, effort: String? = nil, exitCode: Int32? = nil,
      unread: Bool = false, recoveryConfirmation: Bool = false, cwd: String? = nil
    ) -> WorkspaceSnapshot.Session {
      nextID += 1
      return WorkspaceSnapshot.Session(
        id: UUID(), projectID: projects[project].id, cwd: cwd ?? projects[project].root,
        agentKind: agent, profileID: agent == "claude" ? 1 : nil, model: model, effort: effort,
        optionAsAlt: AnyoneAltBoth.rawValue, title: title, lifecycle: lifecycle, unread: unread,
        coreID: lifecycle == AnyoneDormant.rawValue || lifecycle == AnyoneStarting.rawValue
          || exitCode != nil ? nil : nextID,
        replay: replay, exitCode: exitCode, exitSignal: nil,
        lastError: recoveryConfirmation && !adopted ? "无法确认上次启动的进程已经退出" : nil,
        recoveryConfirmation: recoveryConfirmation && !adopted,
        adopted: recoveryConfirmation && adopted, visible: false, displaced: false,
        createdAt: now.addingTimeInterval(-3 * 86_400), lastActiveAt: now.addingTimeInterval(-age),
        finishedRunUS: exitCode == nil
          ? 0 : Int64((now.timeIntervalSince1970 - age - 180) * 1_000_000))
    }
    var sessions =
      if cards {
        [
          session(
            0, "claude", "优化会话切换体验", AnyoneRunning.rawValue, age: 240, model: "Opus", effort: "high"
          ),
          session(
            0, "shell", "开发终端", AnyoneReady.rawValue, age: 720, cwd: "/projects/anyOne-wt/preview"),
          session(1, "codex", "验证迁移脚本", AnyoneWaitingPermission.rawValue, age: 120, model: "GPT"),
          session(1, "pi", "分析启动耗时", AnyoneRunning.rawValue, age: 480, model: "gpt-6.2-sol"),
          session(2, "agy", "整理本周更新", AnyoneReady.rawValue, age: 12, model: "Gemini", unread: true),
        ]
      } else {
        [
          session(0, "claude", nil, AnyoneStarting.rawValue, age: 4),
          session(
            0, "agy",
            longNames ? "检查多个工作目录之间切换后的中文输入焦点和历史记录" : "检查会话切换后的输入焦点",
            AnyoneRunning.rawValue, age: 185,
            model: "gemini-4-neon-xhigh", effort: "xhigh", cwd: git.cwd),
          session(
            0, "codex",
            "Review workspace startup behavior and session identity after a daemon restart",
            AnyoneReady.rawValue, age: 55_000, model: "gpt-6.2-sol", effort: "high", unread: true),
          session(0, "claude", "检查测试权限", AnyoneWaitingPermission.rawValue, age: 120, unread: true),
          session(0, "shell", nil, AnyoneExited.rawValue, age: 178_000, exitCode: 0),
          session(
            1, "pi", "回看动画帧率", AnyoneDormant.rawValue, age: 63,
            model: adopted ? nil : "openai-codex/gpt-6.2-sol",
            recoveryConfirmation: true),
          session(1, "pi", "选择输入方式", AnyoneWaitingQuestion.rawValue, age: 20),
          session(1, "agy", "检查账户", AnyoneWaitingAuth.rawValue, age: 22, unread: true),
          session(1, "shell", "构建", AnyoneError.rawValue, age: 5, exitCode: 1, unread: true),
          session(1, "codex", "检查渲染夹具", AnyoneClosing.rawValue, age: 25, model: "gpt-6.2-sol"),
          session(2, "shell", "终端", AnyoneReady.rawValue, age: 600),
        ]
      }
    for index in 0..<extraProjects {
      let id = projects.count + 1
      projects.append(.init(id: Int64(id), name: "Project \(id)", root: "/projects/\(id)"))
      let status = [AnyoneRunning, AnyoneReady, AnyoneWaitingQuestion][index % 3]
      sessions.append(
        session(projects.count - 1, "codex", "Review \(index+1)", status.rawValue, age: 20))
    }
    if repeatedTitles {
      // Exercise a duplicate with a low balance in the narrow window.
      let repeated = telemetry ? sessions[2].title : "检查工作区会话切换"
      for _ in 0..<2 {
        sessions.append(session(0, "shell", "dev@workstation", AnyoneReady.rawValue, age: 120))
        sessions.append(
          session(
            0, "pi", repeated, AnyoneReady.rawValue, age: 20,
            model: "openai-codex/gpt-6.2-sol"))
      }
      sessions.append(session(0, "shell", nil, AnyoneReady.rawValue, age: 3))
    }
    if telemetry {
      sessions[0].usage = .init(
        observedModel: longNames
          ? "provider/claude-opus-research-extended-context-and-thinking" : "claude-opus-4-8",
        observedEffort: "xhigh",
        tokens: .init(
          input: 123_000, cacheRead: 612_000, cacheWrite: 57_000, output: 37_000,
          reasoning: 14_000, context: 123_000),
        outputTokensPerSecond: 94.4, quotaAccountID: 1, quotaPartner: false, costUSD: 0.53)
      sessions[1].usage = .init(
        observedModel: "Gemini 4 Neon (High)", observedEffort: "high", quotaAccountID: 3,
        quotaPartner: false)
      sessions[2].usage = .init(
        observedModel: "gpt-6.2-sol",
        tokens: .init(input: 821, cacheRead: 6480, output: 899, reasoning: 200, context: 7301),
        outputTokensPerSecond: 76.2, quotaAccountID: 2, quotaPartner: false)
    }
    if shellAgent {
      sessions[1] = session(0, "shell", nil, AnyoneReady.rawValue, age: 180)
      sessions[1].shellAgent = .init(kind: "codex", status: AnyoneRunning.rawValue)
      sessions[1].usage = .init(observedModel: "gpt-6.2-sol", observedEffort: "high")
    }
    if !pending { sessions.removeAll { WorkspaceSessionStatus($0.displayedStatus).needsInput } }
    let parentIndex = cards ? 0 : 1
    sessions[parentIndex].extraRunningSubcalls = extraRunning
    let parent = sessions[parentIndex].id
    var subcalls: [WorkspaceSnapshot.Subcall] = [
      .init(
        id: 1, session: parent, pid: 3911, agentKind: "codex", model: "sol", effort: "high",
        cwd: "/projects/one-rust/worktrees/focus", startedAt: now.addingTimeInterval(-240),
        endedAt: nil, cpuNS: 1_220_000_000, stdinKind: AnyoneSubcallStdinPipeClosed.rawValue,
        stdoutPath: "/tmp/focus.stdout", stderrPath: "/tmp/focus.stderr",
        resultPath: "/tmp/focus.md",
        warning: mixed || cards
          ? AnyoneSubcallNoWarning.rawValue : AnyoneSubcallWarningLog.rawValue,
        warningLine: mixed || cards ? nil : logWarning,
        warningKeyword: mixed || cards ? nil : "usage limit", pendingWarning: mixed || cards ? 0 : 1
      ),
      .init(
        id: 2, session: parent, pid: 4023, agentKind: "pi", model: "sol", effort: "low",
        cwd: "/projects/one-rust/worktrees/sidebar", startedAt: now.addingTimeInterval(-70),
        endedAt: mixed || cards ? now.addingTimeInterval(-20) : nil,
        cpuNS: 130_000_000, stdinKind: AnyoneSubcallStdinPipeOpen.rawValue,
        stdoutPath: "/tmp/sidebar.stdout", stderrPath: nil, resultPath: nil,
        warning: cards
          ? AnyoneSubcallNoWarning.rawValue
          : mixed
            ? AnyoneSubcallWarningLog.rawValue : AnyoneSubcallWarningWaitingStdin.rawValue,
        warningLine: mixed ? logWarning : nil, warningKeyword: mixed ? "usage limit" : nil,
        pendingWarning: cards ? 0 : 2),
    ]
    if mixed {
      subcalls.insert(
        .init(
          id: 3, session: parent, pid: 4021, agentKind: "claude", model: "opus", effort: "high",
          cwd: "/projects/one-rust/worktrees/输入法与焦点回归验证", startedAt: now.addingTimeInterval(-76),
          endedAt: nil, cpuNS: 690_000_000, stdinKind: AnyoneSubcallStdinPipeClosed.rawValue,
          stdoutPath: nil, stderrPath: nil, resultPath: nil,
          warning: AnyoneSubcallNoWarning.rawValue, warningLine: nil), at: 1)
    }
    return WorkspaceSnapshot(
      projects: projects,
      profiles: [
        .init(
          id: 1, agentKind: "claude", name: "claude", model: nil, effort: nil,
          optionAsAlt: AnyoneAltBoth.rawValue, isDefault: true)
      ],
      sessions: sessions,
      runningCount: sessions.filter { $0.lifecycle == AnyoneRunning.rawValue }.count,
      preventSleep: !shellAgent,
      focused: parent, appActive: false, environmentRefresh: nil,
      subcallsBySession: [parent: subcalls],
      quotas: telemetry ? Self.exampleQuotas(at: now, expired: expired) : [],
      system: telemetry ? Self.exampleSystem : .init())
  }
  private static func exampleQuotas(at now: Date, expired: Bool) -> [WorkspaceSnapshot.Quota] {
    var limits: [WorkspaceSnapshot.Quota] = [
      .init(
        agentKind: "claude", accountID: 1, window: "5h", usedPercent: 0,
        resetsAt: now.addingTimeInterval(expired ? -1 : 4 * 3600 + 53 * 60), observedAt: now,
        validUntil: now.addingTimeInterval(expired ? -1 : 4 * 3600 + 53 * 60)),
      .init(
        agentKind: "claude", accountID: 1, window: "7d", usedPercent: 21,
        resetsAt: now.addingTimeInterval(4 * 86_400 + 17 * 3600), observedAt: now,
        validUntil: now.addingTimeInterval(4 * 86_400 + 17 * 3600)),
      .init(
        agentKind: "codex", accountID: 2, window: "5h", usedPercent: 75,
        resetsAt: now.addingTimeInterval(53 * 60), observedAt: now,
        validUntil: now.addingTimeInterval(53 * 60)),
      .init(
        agentKind: "codex", accountID: 2, window: "7d", usedPercent: 93,
        resetsAt: nil, observedAt: now, validUntil: now.addingTimeInterval(604800)),
    ]
    for (key, percent, seconds): (String, Double, TimeInterval?) in [
      ("5h", 43, 9000), ("7d", 18, 289_800), ("3p-5h", 0, nil), ("3p-7d", 12, nil),
    ] {
      limits.append(
        .init(
          agentKind: "agy", accountID: 3, window: key, usedPercent: percent,
          resetsAt: seconds.map(now.addingTimeInterval), observedAt: now.addingTimeInterval(-180),
          validUntil: seconds.map(now.addingTimeInterval)
            ?? now.addingTimeInterval(-180 + (key == "3p-5h" ? 5 * 3600 : 7 * 86400))))
    }
    return limits
  }

  private static let exampleSystem = WorkspaceSnapshot.SystemMetrics(
    cpuPercent: 19,
    cpuHistory: [
      17, 16, 19, 36, 38, 33, 42, 37, 30, 25, 28, 23, 18, 19, 27,
      23, 21, 17, 32, 54, 43, 28, 23, 29, 24, 21, 16, 19, 24, 19,
    ],
    memUsedBytes: 54_653_458_842, memTotalBytes: 64 << 30,
    network: .init(down: 1_205_003, up: 318_202))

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
    layer?.backgroundColor = Theme.surface.native.cgColor
  }

  override var intrinsicContentSize: NSSize {
    NSSize(width: NSView.noIntrinsicMetric, height: NSView.noIntrinsicMetric)
  }

  required init?(coder: NSCoder) { nil }
}
