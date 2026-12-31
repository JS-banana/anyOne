import AppKit
import CAnyoneCore
import Foundation
import SwiftUI
import Testing

@testable import AnyOneApp

struct WorkspaceSetupTests {
  @Test func reportsDaemonStartupDetailInWorkspaceAlerts() {
    let detail =
      "anyoned startup failed while waiting for the daemon socket: timed out. See /tmp/test/run/anyoned.start.log"
    let error = WorkspaceError(status: AnyoneLaunchError.rawValue, detail: detail)
    #expect(error.message == detail)
  }

  @Test func resolvesDaemonFromNestedHelperBundle() throws {
    let temp = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
    let app = temp.appending(path: "Host.app")
    let helper = app.appending(path: "Contents/Helpers/anyoned.app")
    defer { try? FileManager.default.removeItem(at: temp) }
    for (bundle, executable) in [(app, "Host"), (helper, "anyoned")] {
      let bin = bundle.appending(path: "Contents/MacOS")
      try FileManager.default.createDirectory(at: bin, withIntermediateDirectories: true)
      let plist = try PropertyListSerialization.data(
        fromPropertyList: [
          "CFBundleExecutable": executable,
          "CFBundleIdentifier": "dev.anyone.test.\(executable).\(UUID().uuidString)",
          "CFBundlePackageType": "APPL",
        ], format: .binary, options: 0)
      try plist.write(to: bundle.appending(path: "Contents/Info.plist"))
      try FileManager.default.copyItem(
        at: URL(filePath: "/usr/bin/true"), to: bin.appending(path: executable))
    }
    let bundle = try #require(Bundle(url: app))
    let daemon = try #require(bundledDaemonURL(in: bundle))
    #expect(
      daemon.resolvingSymlinksInPath()
        == helper.appending(path: "Contents/MacOS/anyoned").resolvingSymlinksInPath())
  }

  @Test(arguments: [
    (AnyoneDaemonVersionMismatch.rawValue, AnyoneNoExit.rawValue, "后台有旧版本的会话在运行，结束它们后才能新建会话", true),
    (AnyoneSummary.rawValue, AnyoneExitUnknown.rawValue, "会话已断开", false),
    (AnyoneDetached.rawValue, AnyoneNoExit.rawValue, "此会话已在其他窗口打开", false),
  ])
  @MainActor func noticesShowTheExpectedLabelWithoutAWindow(
    kind: UInt32, exit: UInt32, message: String, failed: Bool
  ) async {
    let view = TerminalView(argv: ["/usr/bin/true"])
    await withCheckedContinuation { (done: CheckedContinuation<Void, Never>) in
      let events = TerminalEvents(notice: { _, notice in
        view.showNotice(notice)
        done.resume()
      })
      var event = AnyoneEvent()
      event.kind = kind
      event.exit_kind = exit
      events.receive(event)
    }
    #expect(view.window == nil)
    let labels = view.subviews.compactMap { ($0 as? NSTextField)?.stringValue }
    #expect(labels.contains(message))
    #expect(view.failed == failed && !view.acceptsWrites)
  }

  @Test @MainActor func aFolderDroppedFromFinderAddsAProjectWithoutStartingASession() async throws {
    _ = NSApplication.shared
    let native = VisibleWorkspaceWindow(
      contentRect: NSRect(x: 0, y: 0, width: 920, height: 610), styleMask: [.titled],
      backing: .buffered, defer: false)
    try await withWorkspaceWindow(withDaemon: false, nativeWindow: native) {
      window, workspace, parent, _, cwd in
      // Build from the core's canonical parent. Foundation can spell /private/tmp as /tmp.
      let expected = URL(filePath: parent.root, directoryHint: .isDirectory)
        .appending(path: cwd.lastPathComponent, directoryHint: .isDirectory).path
      window.addDroppedProject(cwd)
      try await poll { window.currentProject?.root == expected }
      #expect(workspace.snapshot?.projects.count == 2)
      #expect(workspace.snapshot?.sessions.isEmpty == true)
    }
  }

  @Test @MainActor func activityTargetSurvivesIdleAndBusyTransitions() throws {
    _ = NSApplication.shared
    let native = VisibleWorkspaceWindow(
      contentRect: NSRect(x: 0, y: 0, width: 1080, height: 720),
      styleMask: .titled, backing: .buffered, defer: false)
    let main = MainWindow(size: native.frame.size, nativeWindow: native)
    defer { main.window.close() }
    let projects = (1...3).map {
      WorkspaceSnapshot.Project(id: Int64($0), name: "Lab", root: "/tmp")
    }
    let ready = WorkspaceSnapshot.Session.make(projectID: 1, lifecycle: AnyoneReady.rawValue)
    let pending = WorkspaceSnapshot.Session.make(
      projectID: 2, lifecycle: AnyoneWaitingPermission.rawValue)
    weak var current: NSView?
    let register = main.sidebarHost.rootView.registerActivity
    main.sidebarHost.rootView.registerActivity = {
      current = $0
      register($0)
    }
    main.updateWorkspace(.make(projects: projects, sessions: [ready]))
    native.contentView?.layoutSubtreeIfNeeded()
    let anchor = try #require(current)
    for sessions in [[ready, pending], [ready], [ready, pending]] {
      main.updateWorkspace(.make(projects: projects, sessions: sessions))
      native.contentView?.layoutSubtreeIfNeeded()
      #expect(current === anchor && anchor.window === native && !anchor.bounds.isEmpty)
    }
    main.sidebarHost.rootView.openActivity(.waiting)
    let panel = try #require(main.panels.open[.activity] as? WorkspaceActivityPopover)
    #expect(panel.item(pending.id) != nil && main.selection == nil)
    panel.close()
  }

  @Test @MainActor func panelReentryDismissalAndFocus() async throws {
    _ = NSApplication.shared
    let native = VisibleWorkspaceWindow(
      contentRect: NSRect(x: 0, y: 0, width: 900, height: 600),
      styleMask: .titled, backing: .buffered, defer: false)
    try await withWorkspaceWindow(withDaemon: false, nativeWindow: native) {
      main, workspace, project, _, _ in
      let terminal = try #require(main.terminal)
      let view = try #require(native.contentView)
      var git = project
      git.git = .init(state: AnyoneGitReady.rawValue, branch: "main", changedFiles: 1)
      let session = WorkspaceSnapshot.Session.make(
        projectID: git.id, cwd: git.root, lifecycle: AnyoneRunning.rawValue, visible: true)
      let snapshot = WorkspaceSnapshot.make(
        projects: [git], sessions: [session], runningCount: 1, focused: session.id, appActive: true)
      main.showSnapshot(snapshot, selected: session.id, collapsed: [], now: Date(), preview: nil)
      view.layoutSubtreeIfNeeded()
      try #require(native.makeFirstResponder(terminal))
      let escape = try key(53, "\u{1b}", timestamp: 0, windowNumber: native.windowNumber)

      let sidebar = try #require(panel(NSHostingController<WorkspaceSidebar>.self, in: main))
      sidebar.rootView.openActivity(nil)
      try #require(panel(WorkspaceActivityPopover.self, in: main) != nil)
      sidebar.rootView.openActivity(nil)
      #expect(panel(WorkspaceActivityPopover.self, in: main) == nil)
      sidebar.rootView.openActivity(.waiting)
      #expect(panel(WorkspaceActivityPopover.self, in: main) == nil)
      sidebar.rootView.openActivity(.working)
      let working = try #require(panel(WorkspaceActivityPopover.self, in: main))
      sidebar.rootView.openActivity(nil)
      let combined = try #require(panel(WorkspaceActivityPopover.self, in: main))
      #expect(working !== combined)
      working.onDismiss()
      #expect(panel(WorkspaceActivityPopover.self, in: main) === combined)
      sidebar.rootView.openActivity(.working)
      let filtered = try #require(panel(WorkspaceActivityPopover.self, in: main))
      #expect(filtered.filter == .working)
      let revision = main.selectionRevision
      let left = try key(123, "\u{f702}", windowNumber: native.windowNumber)
      let right = try key(124, "\u{f703}", windowNumber: native.windowNumber)
      let enter = try key(36, "\r", windowNumber: native.windowNumber)
      #expect(filtered.handle(left))
      #expect(filtered.filter == .waiting && filtered.item(session.id) == nil)
      #expect(filtered.handle(enter) && main.selectionRevision == revision)
      main.updateWorkspace(
        .make(
          projects: [git],
          sessions: [
            .make(
              id: session.id, projectID: git.id, cwd: git.root,
              lifecycle: AnyoneWaitingPermission.rawValue)
          ], focused: session.id, appActive: true))
      #expect(filtered.handle(right))
      #expect(filtered.filter == .working && filtered.item(session.id) == nil)
      filtered.onVisit(session.id)
      #expect(main.selectionRevision == revision)
      #expect(panel(WorkspaceActivityPopover.self, in: main) === filtered)
      main.updateWorkspace(snapshot)
      #expect(filtered.handle(left) && filtered.handle(right))
      #expect(filtered.item(session.id) == nil && filtered.handle(enter))
      #expect(main.selectionRevision == revision)
      sidebar.rootView.openActivity(.working)
      #expect(panel(WorkspaceActivityPopover.self, in: main) == nil)
      #expect(main.selection == session.id)
      main.showCompanion()
      try #require(panel(CompanionPopover.self, in: main) != nil)
      main.showCompanion()
      #expect(panel(CompanionPopover.self, in: main) == nil)
      main.showCompanion()
      #expect(native.handlePopoverKey?(escape) == true)
      #expect(panel(CompanionPopover.self, in: main) == nil)

      sidebar.rootView.openHistory()
      let history = try #require(panel(WorkspaceHistoryPopover.self, in: main))
      let content = try #require(panel(WorkspaceHistoryContent.self, in: history))
      let searchWindow = try #require(content.window)
      try #require(searchWindow.makeFirstResponder(nil))
      main.openHistory()
      #expect(panel(WorkspaceHistoryPopover.self, in: main) === history)
      let editor = try #require(content.searchField.currentEditor())
      #expect(searchWindow.firstResponder === editor)

      main.openChanges(git.id)
      let changes = try #require(panel(WorkspaceChangesPopover.self, in: main))
      #expect(panel(WorkspaceHistoryPopover.self, in: main) == nil)
      main.openChanges(git.id)
      #expect(panel(WorkspaceChangesPopover.self, in: main) === changes)
      main.openHistory()
      let replacement = try #require(panel(WorkspaceHistoryPopover.self, in: main))
      #expect(replacement !== history)
      #expect(panel(WorkspaceChangesPopover.self, in: main) == nil)
      try #require(native.makeFirstResponder(native))
      history.onDismiss()
      changes.onDismiss()
      #expect(panel(WorkspaceHistoryPopover.self, in: main) === replacement)
      #expect(native.firstResponder === native)
      #expect(native.handlePopoverKey?(escape) == true)
      #expect(panel(WorkspaceHistoryPopover.self, in: main) == nil)
      #expect(native.firstResponder === terminal)

      try #require(!terminal.isHidden && !terminal.failed)
      main.toggleQuotas()
      try #require(panel(WorkspaceQuotaPopover.self, in: main) != nil)
      try #require(native.makeFirstResponder(native))
      main.toggleQuotas()
      #expect(panel(WorkspaceQuotaPopover.self, in: main) == nil)
      #expect(native.firstResponder === native)

      main.openChanges(git.id)
      try #require(panel(WorkspaceChangesPopover.self, in: main) != nil)
      try #require(native.makeFirstResponder(native))
      #expect(native.handlePopoverKey?(escape) == true)
      #expect(panel(WorkspaceChangesPopover.self, in: main) == nil)
      #expect(native.firstResponder === terminal)
      main.openChanges(git.id)
      main.updateWorkspace(.make(projects: [project], sessions: [session], focused: session.id))
      // A Git refresh is allowed, but losing the opening run closes its list.
      #expect(panel(WorkspaceChangesPopover.self, in: main) != nil)
      main.updateWorkspace(try #require(workspace.snapshot))
      #expect(panel(WorkspaceChangesPopover.self, in: main) == nil)
      main.showSnapshot(snapshot, selected: session.id, collapsed: [], now: Date(), preview: nil)
      main.openChanges(git.id)
      #expect(main.perform(.close))
      #expect(panel(WorkspaceChangesPopover.self, in: main) == nil)
      #expect(main.selection == session.id)
      main.openChanges(git.id)
      main.updateWorkspace(
        .make(appActive: true))
      #expect(panel(WorkspaceChangesPopover.self, in: main) == nil)

      main.toggleShortcutGuide()
      let guide = try #require(panel(WorkspaceShortcutPopover.self, in: main))
      let popover = try #require(panel(NSPopover.self, in: guide))
      popover.animates = false
      main.toggleShortcutGuide()
      #expect(panel(WorkspaceShortcutPopover.self, in: main) == nil)

      let anchor = NSRect(x: 25, y: 25, width: 12, height: 12)
      @MainActor func picker() -> LaunchPickerState {
        LaunchPickerState(
          profiles: [], preferred: nil, fallback: nil, directory: git.root, fromSubcall: false)
      }
      main.showPicker(picker(), at: anchor, in: view, edge: .maxX)
      let original = try #require(panel(LaunchPopover.self, in: main))
      let next = picker()
      main.showPicker(next, at: anchor, in: view, edge: .maxX)
      original.onDismiss()
      let current = try #require(panel(LaunchPopover.self, in: main))
      #expect(current.state === next)
      main.closePicker()
      #expect(!main.pickingProfile)
    }
  }
}
