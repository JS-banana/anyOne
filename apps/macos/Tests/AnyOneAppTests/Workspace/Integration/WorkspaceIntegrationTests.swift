import AppKit
import CAnyoneCore
import Darwin
import Dispatch
import Foundation
import Testing
import UserNotifications

@testable import AnyOneApp

private final class ExitContext {
  let completed = DispatchSemaphore(value: 0)
  var result: (id: UInt64, code: Int32)?
}

private let onEvent:
  @convention(c) (
    UnsafeMutableRawPointer?, UnsafePointer<AnyoneEvent>?
  ) -> Void = { context, event in
    guard let context, let event,
      event.pointee.exit_kind == UInt32(AnyoneExitCode.rawValue)
    else { return }
    let state = Unmanaged<ExitContext>.fromOpaque(context).takeUnretainedValue()
    state.result = (event.pointee.id, event.pointee.exit_value)
    state.completed.signal()
  }

@Suite(.serialized)
struct WorkspaceIntegrationTests {
  @Test @MainActor func corruptionReportsThePreservedBackupDuringWorkspaceOpen() async throws {
    try await withDaemonHome { home in
      let setup = await onUtility { Result { try workspaceFixtures(in: home) } }
      let (daemon, directory, cwd) = try setup.get()
      let initial = try await WorkspaceRuntime.open(
        home: home, daemonURL: daemon, refreshEnvironment: false)
      let added = try await submit(.addProject(directory.path), to: initial)
      guard case .project(let projectID) = added else { throw WorkspaceTestError.unexpectedOutcome }
      let created = try await submit(
        .createTerminal(projectID: projectID, cwd: cwd.path), to: initial)
      guard case .session(let id) = created else { throw WorkspaceTestError.unexpectedOutcome }
      await initial.shutdown()
      let bytes = Data("invalid SQLite database".utf8)
      let url = home.appendingPathComponent("anyone.db")
      try bytes.write(to: url)
      var rebuilt = 0
      let workspace = try await WorkspaceRuntime.open(
        home: home, daemonURL: daemon, refreshEnvironment: false,
        onDiagnostic: { if case .storeRebuilt = $0 { rebuilt += 1 } })
      try await poll {
        rebuilt == 1
          && workspace.snapshot?.sessions.contains {
            $0.id == id && $0.adopted && $0.profileID == nil && $0.coreID != nil
          } == true
      }
      #expect(rebuilt == 1)
      let files = try FileManager.default.contentsOfDirectory(
        at: home, includingPropertiesForKeys: nil)
      let prefix = "anyone.db.corrupt."
      let backup = try #require(
        files.first {
          $0.lastPathComponent.hasPrefix(prefix)
            && UInt64($0.lastPathComponent.dropFirst(prefix.count)) != nil
        })
      #expect(try Data(contentsOf: backup) == bytes)
      let alert = MainWindow.storeRebuiltAlert(instance: .isolated(61))
      #expect(
        alert.messageText.contains("测试实例 61")
          && alert.informativeText.contains("anyone.db.corrupt."))
      #expect(alert.informativeText.contains("选择预设"))

      _ = try await submit(.closeSession(id), to: workspace)
      try await poll { workspace.snapshot?.hasArchivedSessions == true }
      let native = VisibleWorkspaceWindow(
        contentRect: .init(x: 0, y: 0, width: 900, height: 600),
        styleMask: .borderless, backing: .buffered, defer: false)
      native.instance = .isolated(61)
      let main = MainWindow(size: native.frame.size, nativeWindow: native)
      main.connect(workspace)
      @MainActor func chooseFromHistory() async throws {
        main.openHistory()
        let history = try #require(panel(WorkspaceHistoryPopover.self, in: main))
        try await poll { !history.state.loading }
        let item = try #require(history.state.rows.first)
        #expect(item.id == id && item.recovery == .choosePreset)
        history.state.open(id)
        try await poll { main.pickingProfile }
      }
      let agy = try #require(workspace.snapshot?.profiles.first { $0.agentKind == "agy" })
      #expect(agy.launchRisks == 0 && agy.extraArgs.isEmpty)
      try await chooseFromHistory()
      let picker = try #require(panel(LaunchPopover.self, in: main)?.state)
      let target = try #require(picker.directory)
      var relation = FileManager.URLRelationship.other
      try FileManager.default.getRelationship(
        &relation, ofDirectoryAt: cwd, toItemAt: URL(filePath: target))
      #expect(relation == .same)
      picker.onCancel()
      try await poll { !main.pickingProfile }
      _ = try await submit(
        .updateProfile(agy.id, .extraArgs, "--dangerously-skip-permissions"), to: workspace)
      try await chooseFromHistory()
      let risky = try #require(panel(LaunchPopover.self, in: main)?.state)
      risky.select(agy.id)
      try await poll { !risky.checkingDirectory }
      #expect(risky.selected?.launchRisks == UInt32(ANYONE_LAUNCH_BYPASS))
      risky.start()
      try await poll { native.attachedSheet != nil }
      #expect(workspace.snapshot?.sessions.isEmpty == true)
      native.endSheet(try #require(native.attachedSheet), returnCode: .alertFirstButtonReturn)
      try await poll { native.attachedSheet == nil }
      _ = try await submit(.setAppActive(true), to: workspace)
      #expect(workspace.snapshot?.sessions.isEmpty == true)
      #expect(main.canReopenLatest && main.selection == nil)
      await main.stop()
      await workspace.shutdown()
      native.close()
    }
  }

  @Test func swiftSpawnsPTYAndReadsFinalScreen() async throws {
    try await Task.detached { try Self.roundTrip() }.value
  }

  @Test @MainActor func reopenedWorkspaceReceivesFirstNotificationWhilePreferencesLoad()
    async throws
  {
    try await withDaemonHome { home in
      let setup = await onUtility {
        Result {
          let (daemon, project, _) = try workspaceFixtures(in: home)
          _ = try makeExecutable(
            #"""
            #!/bin/sh
            IFS= read -r input
            printf '\033]2;private title\007\033]777;notify;%s;%s\007' "$PWD" "$input"
            IFS= read -r finish
            """#, in: home, name: "fake-shell")
          return (daemon, project)
        }
      }
      let (daemon, project) = try setup.get()
      let initial = try await WorkspaceRuntime.open(
        home: home, daemonURL: daemon, refreshEnvironment: false)
      let added = try await submit(.addProject(project.path), to: initial)
      guard case .project(let projectID) = added else { throw WorkspaceTestError.unexpectedOutcome }
      let profile = try #require(initial.snapshot?.profiles.first { $0.agentKind == "shell" })
      let launched = try await submit(
        .createSession(projectID: projectID, profileID: profile.id), to: initial)
      guard case .session(let id) = launched else { throw WorkspaceTestError.unexpectedOutcome }
      let runUS = try #require(initial.snapshot?.sessions.first { $0.id == id }?.runUS)
      try #require(runUS > 0)
      await initial.shutdown()

      var received: [WorkspaceNotification] = []
      let reopened = try await WorkspaceRuntime.open(
        home: home, daemonURL: daemon, refreshEnvironment: false,
        onNotification: { received.append($0) })
      let releasePreferences = DispatchSemaphore(value: 0)
      var loaded = false
      let preferences = Task { @MainActor in
        _ = await onUtility {
          _ = releasePreferences.wait(timeout: .now() + 8)
          return SidebarPreferences()
        }
        loaded = true
      }
      do {
        try await poll { reopened.snapshot?.sessions.first { $0.id == id }?.coreID != nil }
        let coreID = try #require(reopened.snapshot?.sessions.first { $0.id == id }?.coreID)
        let runtime = try #require(reopened.terminalRuntime)
        let status = Array("prompt\n".utf8).withUnsafeBufferPointer {
          anyone_session_write(runtime.raw, coreID, $0.baseAddress, $0.count)
        }
        #expect(status == AnyoneOk.rawValue)
        try await poll { !received.isEmpty }
        #expect(!loaded)
        #expect(received.count == 1)
        let note = try #require(received.first)
        #expect(note.target == .init(session: id, runUS: runUS, subcall: nil))
        #expect(note.title == "会话提醒" && note.body == "终端 · 有新通知")
        let content = note.content(launch: UUID())
        #expect(content.title == note.title && content.body == note.body)
        #expect(
          content.userInfo as? [String: String] == [
            "session": id.uuidString, "runUS": String(runUS),
          ])
      } catch {
        releasePreferences.signal()
        await preferences.value
        await reopened.shutdown()
        throw error
      }
      releasePreferences.signal()
      await preferences.value
      await reopened.shutdown()
    }
  }

  @MainActor func visit(_ target: WorkspaceNotificationTarget, in main: MainWindow) async -> Bool {
    await withCheckedContinuation { result in
      main.visitNotification(target) { result.resume(returning: $0) }
    }
  }

  @Test @MainActor func systemNotificationCannotReplaceTheDrawerFromAnObsoleteSubcallSnapshot()
    async throws
  {
    try await withWorkspaceWindow { main, workspace, project, preset, cwd in
      let (input, parent) = try await createPair(
        workspace, project: project.id, preset: preset.id, cwd: cwd)
      let terminal = try #require(main.terminal)
      main.selectSession(input)
      let core = try await waitForBinding(input, view: terminal, workspace: workspace)
      _ = try await submit(.setAppActive(true), to: workspace)
      var older = try #require(workspace.snapshot)
      let run = try #require(older.sessions.first { $0.id == parent }?.runUS)
      let gone = WorkspaceSnapshot.Subcall.make(id: 7, session: parent)
      let reading = WorkspaceSnapshot.Subcall.make(id: 8, session: input)
      // The state thread no longer has 7. Only the window still lists it.
      older.subcallsBySession = [parent: [gone], input: [reading]]
      main.updateWorkspace(older)
      main.openSubcall(reading)
      let drawer = try #require(main.subcallDrawer)
      let responder = main.window.firstResponder
      let target = WorkspaceNotificationTarget(session: parent, runUS: run, subcall: gone.id)
      let accepted = await visit(target, in: main)
      #expect(!accepted)
      #expect(main.subcallDrawer === drawer && main.window.firstResponder === responder)
      #expect(
        main.selection == input && main.returnSession == nil && terminal.inputSession?.id == core)
      #expect(workspace.snapshot?.focused == input)
    }
  }

  @Test @MainActor func notificationCannotRecoverOrRetargetAReopenedConversation() async throws {
    try await withWorkspaceWindow { main, workspace, project, preset, cwd in
      let (input, id) = try await createPair(
        workspace, project: project.id, preset: preset.id, cwd: cwd)
      let terminal = try #require(main.terminal)
      main.selectSession(input)
      let core = try await waitForBinding(input, view: terminal, workspace: workspace)
      let originalSnapshot = try #require(main.snapshotValue)
      let original = try #require(originalSnapshot.sessions.first { $0.id == id })
      let old = WorkspaceNotificationTarget(session: id, runUS: original.runUS, subcall: nil)
      @MainActor func checkIgnored() async {
        let revision = main.selectionRevision
        #expect(await !visit(old, in: main))
        #expect(main.selection == input && main.selectionRevision == revision)
        #expect(terminal.inputSession?.id == core && main.returnSession == nil)
      }
      _ = try await submit(.closeSession(id), to: workspace)
      try await poll { workspace.snapshot?.hasArchivedSessions == true }
      await checkIgnored()
      _ = try await submit(.reopenSession(id), to: workspace)
      try await poll {
        main.snapshotValue?.sessions.first { $0.id == id }?.lifecycle == AnyoneDormant.rawValue
      }
      await checkIgnored()
      _ = try await submit(.setAppActive(true), to: workspace)
      #expect(workspace.snapshot?.sessions.first { $0.id == id }?.coreID == nil)
      main.selectSession(id)
      _ = try await waitForBinding(id, view: terminal, workspace: workspace)
      let replacement = try #require(main.selectedSession)
      try #require(replacement.runUS > 0 && replacement.runUS != old.runUS)
      main.selectSession(input)
      _ = try await waitForBinding(input, view: terminal, workspace: workspace)
      await checkIgnored()
      main.updateWorkspace(originalSnapshot)
      await checkIgnored()
      main.updateWorkspace(try #require(workspace.snapshot))
      #expect(await visit(.init(session: id, runUS: replacement.runUS, subcall: nil), in: main))
      _ = try await waitForBinding(id, view: terminal, workspace: workspace)
      #expect(main.returnSession?.id == input)
    }
  }

  @Test @MainActor func anInterveningGestureWithdrawsOnlyItsNotificationVisit() async throws {
    try await withWorkspaceWindow { main, workspace, project, preset, cwd in
      let (input, other) = try await createPair(
        workspace, project: project.id, preset: preset.id, cwd: cwd)
      let terminal = try #require(main.terminal)
      main.selectSession(input)
      let core = try await waitForBinding(input, view: terminal, workspace: workspace)
      try await poll { !terminal.hasPendingInput && workspace.snapshot?.focused == input }
      let run = try #require(workspace.snapshot?.sessions.first { $0.id == other }?.runUS)
      let target = WorkspaceNotificationTarget(session: other, runUS: run, subcall: nil)
      var first: Bool?
      main.visitNotification(target) { first = $0 }
      main.window.noteWorkspaceInteraction()
      try await poll { first != nil }
      #expect(first == false && main.returnSession == nil)
      #expect(main.selection == input && terminal.inputSession?.id == core)
      try await poll { workspace.snapshot?.focused == input }
      var stale: Bool?
      main.visitNotification(target) { stale = $0 }
      #expect(await visit(target, in: main))
      try await poll { stale != nil && workspace.snapshot?.focused == other }
      #expect(stale == false && main.selection == other && main.returnSession?.id == input)
      _ = try await waitForBinding(other, view: terminal, workspace: workspace)
    }
  }

  @Test @MainActor func atlasLimitShowsErrorAndClosesTheLiveProcess() async throws {
    try await withDaemonHome { home in
      let executable = try await Task.detached { try copyDaemonExecutable(into: home) }.value
      let marker = home.appendingPathComponent("pid")
      let script = #"printf 'ABCDEFGHIJKL'; printf '%s\n' "$$" > "$1"; exec /bin/sleep 30"#
      let view = TerminalView(
        argv: ["/bin/sh", "-c", script, "sh", marker.path], daemonURL: executable, home: home,
        atlasLimits: .init(initial: 36, maximum: 36))
      // Drive the same view/worker path without a window server refresh or drawable.
      view.updateSurface(
        TerminalSurfaceSize(width: 240, height: 100, scale: 1), attached: true, showing: true)
      var pid: pid_t?
      let reaped: Void? = try? await poll(
        until: {
          if pid == nil { pid = await Task.detached { readPID(marker) }.value }
          guard let pid else { return false }
          view.requestFrame(surface: { nil })
          return view.failed && kill(pid, 0) == -1 && errno == ESRCH
        }, timeout: .seconds(6), interval: .milliseconds(20))
      // Capture the outcome before the test's cleanup calls stop itself.
      let failed = view.failed
      await withCheckedContinuation { continuation in view.stop { continuation.resume() } }
      #expect(pid != nil)
      #expect(failed && reaped != nil)
    }
  }

  // This starts a deliberately stalled daemon process. Keep the cancellation
  // deadline in the same serial suite as the other startup and shutdown tests.
  @Test @MainActor func stopCancelsStartupAndReleasesRuntimeBeforeCompletion() async throws {
    try await withDaemonHome { home in
      let executable = try await Task.detached {
        try makeExecutable(
          """
          #!/bin/sh
          printf '%s\\n' "$$" > "$ANYONE_HOME/daemon.pid"
          while [ -d "$ANYONE_HOME" ]; do /bin/sleep .02; done
          """, in: home)
      }.value
      let terminal = LiveTerminal()
      var events: TerminalEvents? = TerminalEvents()
      let checkReleased: @MainActor @Sendable () -> Void = { [weak events] in
        #expect(events == nil)
      }
      terminal.start(
        .spawn(["/usr/bin/true"], cwd: home.path),
        size: TerminalSurfaceSize(width: 240, height: 100, scale: 1), visible: true,
        events: try #require(events), daemonURL: executable, home: home, atlasLimits: .standard
      ) { _ in }
      events = nil
      let marker = home.appendingPathComponent("daemon.pid")
      let launched: Void? = try? await poll(
        until: {
          await Task.detached { readPID(marker) != nil }.value
        }, timeout: .seconds(4), interval: .milliseconds(10))
      let start = ContinuousClock.now
      await withCheckedContinuation { done in
        terminal.stop {
          checkReleased()
          done.resume()
        }
      }
      #expect(launched != nil)
      #expect(start.duration(to: .now) < .seconds(1))
    }
  }

  @Test @MainActor func detachedViewDoesNotCloseTheNewOwnersSession() async throws {
    try await withDaemonHome { home in
      let executable = try await Task.detached { try copyDaemonExecutable(into: home) }.value
      let marker = home.appendingPathComponent("uuid")
      let script =
        #"/bin/stty raw -echo; printf 'ready'; printf '%s' "$ANYONE_SESSION_ID" > "$1"; exec /bin/cat"#
      let view = TerminalView(
        argv: ["/bin/sh", "-c", script, "sh", marker.path], daemonURL: executable, home: home)
      view.updateSurface(
        TerminalSurfaceSize(width: 240, height: 100, scale: 1), attached: true, showing: false)
      var uuid: String?
      try await poll(
        until: {
          guard view.inputSession != nil else { return false }
          uuid = await Task.detached { try? String(contentsOf: marker, encoding: .utf8) }.value
          return uuid?.utf8.count == 36
        }, interval: .milliseconds(10))
      let token = try #require(uuid)
      let grid = TerminalGrid(cols: 40, rows: 6)
      let (runtime, id, metrics) = try await Task.detached {
        let metrics = TerminalFonts(scale: 1).metrics
        let runtime = try TerminalRuntime(home: home)
        return (runtime, try runtime.attach(token, grid: grid, metrics: metrics), metrics)
      }.value
      #expect(throws: TerminalSessionError.self) {
        do {
          _ = try runtime.attach(token, grid: grid, metrics: metrics)
        } catch TerminalSessionError.attach(let status) {
          #expect(status == UInt32(AnyoneWouldBlock.rawValue))
          throw TerminalSessionError.attach(status)
        }
      }
      // Keep the non-fatal checks, stop and new-owner echo even if the notice is late.
      _ = try? await poll(until: { !view.acceptsWrites }, interval: .milliseconds(10))
      #expect(!view.acceptsWrites && !view.failed && view.inputSession != nil)
      #expect(view.window == nil)
      let labels = view.subviews.compactMap { ($0 as? NSTextField)?.stringValue }
      #expect(labels.contains("此会话已在其他窗口打开"))
      await withCheckedContinuation { continuation in view.stop { continuation.resume() } }
      let text = await Task.detached {
        TerminalInputSession(runtime: runtime, id: id).send(.text("new owner"))
        var text = ""
        _ = pollOnWorker(
          until: {
            text = screenText(runtime.raw, id) ?? ""
            return text.contains("readynew owner")
          }, interval: 0.01)
        return text
      }.value
      #expect(text.contains("readynew owner"))
    }
  }

  private static func roundTrip() throws {
    let fm = FileManager.default
    let home = URL(fileURLWithPath: "/tmp").appendingPathComponent("anyone-\(UUID().uuidString)")
    try fm.createDirectory(at: home, withIntermediateDirectories: false)
    defer { removeDaemonHome(home) }
    let executable = try copyDaemonExecutable(into: home)

    let state = ExitContext()
    let ctx = Unmanaged.passRetained(state)
    defer { ctx.release() }
    let runtime = try #require(
      withTerminalText(home.path) { home in
        withTerminalText(executable.path) { daemon in
          anyone_runtime_new_at(home, daemon, onEvent, ctx.toOpaque())
        }
      })
    defer { #expect(anyone_runtime_free(runtime) == UInt32(AnyoneOk.rawValue)) }
    let args = ["/bin/sh", "-c", #"printf "anyOne-%s\n" ok; exit 3"#, "/tmp"].map {
      Array($0.utf8)
    }
    let result = args.flatMap { $0 }.withUnsafeBufferPointer { bytes in
      var offset = 0
      let texts = args.map { arg in
        defer { offset += arg.count }
        return AnyoneText(ptr: bytes.baseAddress?.advanced(by: offset), len: arg.count)
      }
      return texts.withUnsafeBufferPointer { values in
        var spec = AnyoneSpawnSpec(
          argv: values.baseAddress, argc: 3, cwd: values[3], cols: 80, rows: 24,
          cell_width_px: 8, cell_height_px: 16)
        return anyone_session_spawn(runtime, &spec)
      }
    }
    try #require(result.id != 0)
    try #require(state.completed.wait(timeout: .now() + 5) == .success)
    #expect(state.result?.id == result.id)
    #expect(state.result?.code == 3)
    let text = try #require(screenText(runtime, result.id))
    #expect(text.contains("anyOne-ok"))
    #expect(fixtureDaemonToken(in: home) != nil)
    #expect(anyone_session_close(runtime, result.id) == UInt32(AnyoneOk.rawValue))
  }

  @MainActor func waitForTerminalModes(
    _ runtime: TerminalRuntime, readyText: [(UInt64, String)]
  ) async throws {
    let ready = await onUtility {
      pollOnWorker {
        readyText.allSatisfy { id, marker in
          screenText(runtime.raw, id)?.contains(marker) == true
        }
      }
    }
    try #require(ready)
  }

  @MainActor func visibleLabels(in view: NSView) -> [String] {
    guard !view.isHiddenOrHasHiddenAncestor else { return [] }
    if let field = view as? NSTextField { return [field.stringValue] }
    return view.subviews.flatMap { visibleLabels(in: $0) }
  }

  @MainActor func createPair(
    _ workspace: WorkspaceRuntime, project: Int64, preset: Int64, cwd: URL
  ) async throws -> (UUID, UUID) {
    let first = try await submit(
      .createSession(projectID: project, profileID: preset), to: workspace)
    let second = try await submit(
      .createSession(projectID: project, cwd: cwd.path, profileID: preset), to: workspace)
    guard case .session(let a) = first, case .session(let b) = second
    else { throw WorkspaceTestError.unexpectedOutcome }
    return (a, b)
  }

  @MainActor func waitForBinding(
    _ uuid: UUID, view: TerminalView, workspace: WorkspaceRuntime
  )
    async throws -> UInt64
  {
    try await poll {
      guard let id = workspace.snapshot?.sessions.first(where: { $0.id == uuid })?.coreID
      else { return false }
      return view.inputSession?.id == id && view.hasUsableWorkspaceBinding
    }
    return try #require(view.inputSession?.id)
  }
}
