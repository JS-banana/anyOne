import AppKit
import CAnyoneCore
import Foundation
import SwiftUI
import Testing

@testable import AnyOneApp

extension WorkspaceIntegrationTests {
  /// Compares the core's fallback, read from real workspace callbacks, with the
  /// rule the Swift picker used before the core reported it.
  @Test @MainActor func coreFallbackMatchesThePreviousSwiftRuleOnRealSnapshots() async throws {
    @MainActor func previous(_ profiles: [WorkspaceSnapshot.Profile]) -> Int64? {
      let defaults = profiles.filter(\.isDefault)
      return
        (defaults.first { $0.agentKind == "claude" }
        ?? defaults.min { ($0.sortOrder, $0.id) < ($1.sortOrder, $1.id) })?.id
    }
    try await withWorkspaceWindow(connectWindow: false) { _, workspace, _, _, _ in
      @MainActor func current() throws -> WorkspaceSnapshot { try #require(workspace.snapshot) }
      @MainActor func check(_ expected: Int64?) throws {
        let snapshot = try current()
        #expect(snapshot.fallbackProfileID == expected)
        #expect(snapshot.fallbackProfileID == previous(snapshot.profiles))
        let chosen = WorkspacePresentation.defaultProfile(
          for: nil, profiles: snapshot.profiles, fallback: snapshot.fallbackProfileID)
        #expect(chosen?.id == expected)
        let picker = LaunchPickerState(
          profiles: snapshot.profiles, preferred: nil, fallback: snapshot.fallbackProfileID,
          directory: "/", fromSubcall: false)
        #expect(picker.selected?.id == expected)
      }
      let builtin = try #require(try current().profiles.first { $0.agentKind == "claude" })
      try check(builtin.id)
      // A newer Claude default sorts after the Codex default; Claude still wins.
      guard case .profile(let added) = try await submit(.addProfile("claude"), to: workspace)
      else { throw WorkspaceTestError.unexpectedOutcome }
      _ = try await submit(.setDefaultProfile(added), to: workspace)
      _ = try await submit(.removeProfile(builtin.id), to: workspace)
      try await poll(until: { (try? current().profiles.contains { $0.id == builtin.id }) == false })
      let codex = try #require(try current().profiles.first { $0.agentKind == "codex" })
      let claude = try #require(try current().profiles.first { $0.id == added })
      try #require((codex.sortOrder, codex.id) < (claude.sortOrder, claude.id))
      try check(added)
      // Without Claude, the first default by order takes over.
      _ = try await submit(.removeProfile(added), to: workspace)
      try await poll(until: { (try? current().profiles.contains { $0.id == added }) == false })
      try check(codex.id)
    }
  }

  @Test @MainActor func escapeAndNumberedShortcutsFollowTheFocusedView() async throws {
    _ = NSApplication.shared
    let nativeWindow = VisibleWorkspaceWindow(
      contentRect: NSRect(x: 0, y: 0, width: 900, height: 600),
      styleMask: [.titled], backing: .buffered, defer: false)
    try await withWorkspaceWindow(nativeWindow: nativeWindow) {
      controller, workspace, project, preset, cwd in
      let (first, second) = try await createPair(
        workspace, project: project.id, preset: preset.id, cwd: cwd)
      let terminal = try #require(controller.terminal)
      let window = controller.window
      controller.selectSession(first)
      terminal.updateSurface(
        TerminalSurfaceSize(width: 900, height: 525, scale: 1), attached: true, showing: true)
      _ = try await waitForBinding(first, view: terminal, workspace: workspace)

      var snapshot = try #require(workspace.snapshot)
      let call = WorkspaceSnapshot.Subcall.make(
        session: first, agentKind: "codex", model: "sol", cwd: cwd.path, startedAt: Date(),
        stderrPath: "/tmp/sample")
      snapshot.subcallsBySession[first] = [call]
      controller.updateWorkspace(snapshot)
      // The synthetic subcall only populates the UI. Keep the key sequence synchronous.
      @MainActor func openDrawer() throws -> WorkspaceSubcallDrawer {
        controller.openSubcall(call)
        let responder = try #require(window.firstResponder as? NSView)
        return try #require(
          sequence(first: responder as NSView, next: { $0.superview })
            .compactMap { $0 as? WorkspaceSubcallDrawer }.first)
      }
      @MainActor func pressNumber(for session: UUID) throws {
        let index = try #require(controller.visibleSessionIDs.firstIndex(of: session))
        let number = String(index + 1)
        let keyCode: UInt16 = index == 0 ? 18 : 19
        let event = try key(
          keyCode, number, modifiers: .command, timestamp: 0, windowNumber: window.windowNumber)
        try #require(window.performKeyEquivalent(with: event))
      }
      let escape = try key(53, "\u{1b}", timestamp: 0, windowNumber: window.windowNumber)
      let terminalEscape = TerminalInputEvent.key(.init(escape, action: UInt32(ANYONE_KEY_PRESS)))
      var input: [TerminalInputEvent] = []
      terminal.sendInput = { input.append($0) }

      let clicked = try openDrawer()
      let reader = try #require(window.firstResponder)
      controller.restoreTerminalFocusIfNeeded()
      #expect(window.firstResponder === reader)
      try #require(window.makeFirstResponder(terminal))
      window.sendEvent(escape)
      #expect(input.last == terminalEscape)
      #expect(clicked.window === window && window.firstResponder === terminal)
      clicked.focus()
      input.removeAll()
      // While the picker owns the gesture the drawer must not handle a fallback Esc.
      let picker = LaunchPickerState(
        profiles: [preset], preferred: preset.agentKind, fallback: nil, directory: cwd.path,
        fromSubcall: true)
      controller.showPicker(picker, at: clicked.bounds, in: clicked, edge: .minY)
      let current = try #require(panel(LaunchPopover.self, in: controller))
      let pickerPanel = try #require(panel(NSPopover.self, in: current))
      pickerPanel.animates = false
      clicked.focus()
      try #require(window.firstResponder === reader)
      #expect(window.handleLogEscape?() == false)
      let host = try #require(pickerPanel.contentViewController?.view)
      let field = NSTextView(frame: NSRect(x: 0, y: 0, width: 100, height: 24))
      host.addSubview(field)
      try #require(host.window?.makeFirstResponder(field) == true)
      field.setMarkedText(
        "ni", selectedRange: NSRange(location: 2, length: 0),
        replacementRange: NSRange(location: NSNotFound, length: 0))
      try #require(field.hasMarkedText())
      // Stop at the handoff to AppKit. A synthetic key with no input method
      // would go to the transient popover itself, not to an IME candidate list.
      #expect(window.handlePopoverKey?(escape) == false)
      #expect(controller.pickingProfile && clicked.window === window)
      field.unmarkText()
      clicked.focus()
      window.sendEvent(escape)
      #expect(!controller.pickingProfile && clicked.window === window)
      clicked.focus()
      window.sendEvent(escape)
      #expect(!input.contains(terminalEscape))
      #expect(clicked.superview == nil && window.firstResponder === terminal)

      let replaced = try openDrawer()
      controller.openFind()
      #expect(replaced.superview == nil)
      try #require(!controller.findBar.isHidden)
      let editor = try #require(controller.findBar.field.currentEditor())
      controller.restoreTerminalFocusIfNeeded()
      #expect(window.firstResponder === editor)
      window.sendEvent(escape)
      #expect(controller.findBar.isHidden && window.firstResponder === terminal)
      #expect(!input.contains(terminalEscape))

      let closedByCommand = try openDrawer()
      let close = try key(13, "w", modifiers: .command, windowNumber: window.windowNumber)
      try #require(window.performKeyEquivalent(with: close))
      #expect(closedByCommand.superview == nil && window.firstResponder === terminal)
      let held = try key(
        13, "w", modifiers: .command, repeatKey: true, windowNumber: window.windowNumber)
      #expect(window.performKeyEquivalent(with: held))
      window.sendEvent(
        try key(13, "w", modifiers: .command, type: .keyUp, windowNumber: window.windowNumber))
      #expect(window.attachedSheet == nil && controller.selection == first)

      let shortcut = try openDrawer()
      try pressNumber(for: first)
      #expect(controller.selection == first && window.firstResponder === terminal)
      #expect(shortcut.window === window)
      window.sendEvent(escape)
      #expect(input.last == terminalEscape && shortcut.window === window)
      try pressNumber(for: second)
      #expect(controller.selection == second && window.firstResponder === terminal)
      #expect(shortcut.superview == nil)
    }
  }

  @Test @MainActor func changedTranscriptPreservesLastScreenAndSeparateLaunchKeepsHistory()
    async throws
  {
    let fixture = #"""
      #!/bin/sh
      dir="$HOME/.claude/projects/demo"
      /bin/mkdir -p "$dir"
      printf '{"type":"user","sessionId":"%s","message":{"content":"original"}}\n' "$ANYONE_SESSION_ID" > "$dir/$ANYONE_SESSION_ID.jsonl"
      printf 'original screen\n'
      """#
    _ = NSApplication.shared
    let native = VisibleWorkspaceWindow(
      contentRect: NSRect(x: 0, y: 0, width: 900, height: 600),
      styleMask: [.titled], backing: .buffered, defer: false)
    try await withWorkspaceWindow(claude: fixture, nativeWindow: native) {
      main, workspace, project, shell, cwd in
      native.instance = .isolated(86)
      let profile = try #require(workspace.snapshot?.profiles.first { $0.agentKind == "claude" })
      let created = try await submit(
        .createSession(projectID: project.id, cwd: cwd.path, profileID: profile.id), to: workspace)
      guard case .session(let id) = created else { throw WorkspaceTestError.unexpectedOutcome }
      main.selectSession(id)
      try await poll { main.agentEnd?.recovery == .resume }
      let original = try #require(main.agentEnd)
      let core = try #require(main.selectedSession?.coreID)
      let file = URL(filePath: project.root).deletingLastPathComponent()
        .appending(path: ".claude/projects/demo/\(id.uuidString.lowercased()).jsonl")
      let moved = file.appendingPathExtension("moved")
      try FileManager.default.moveItem(at: file, to: moved)
      main.performEndAction(.resume, for: original.run)
      try await poll { main.agentEnd?.recovery.needsReview == true }
      #expect(main.selectedSession?.coreID == core && main.agentEnd?.run == original.run)
      #expect(main.terminal?.isHidden == false)
      main.performEndAction(.resume, for: original.run)
      try await poll { native.attachedSheet != nil }
      native.endSheet(try #require(native.attachedSheet), returnCode: .alertFirstButtonReturn)
      try await poll { native.attachedSheet == nil }
      #expect(main.selectedSession?.coreID == core && workspace.snapshot?.sessions.count == 1)
      main.performEndAction(.archive, for: original.run)
      try await poll { main.canReopenLatest && main.selection == nil }
      main.reopenSession(nil)
      main.showProfiles(for: project.id, cwd: cwd.path)
      try await poll { main.canReopenLatest }
      #expect(main.pickingProfile && main.panels.open[.history] == nil)
      main.closePicker()
      try await poll { !main.pickingProfile }
      main.reopenSession(nil)
      try await poll { main.historyHasKeyWindow && main.canReopenLatest }
      let history = try #require(panel(WorkspaceHistoryPopover.self, in: main))
      try await poll { !history.state.loading }
      #expect(workspace.snapshot?.sessions.isEmpty == true && history.state.reopenError != nil)
      let row = try #require(history.state.rows.first)
      #expect(row.id == id && row.cwd == cwd.path && row.recovery.needsReview)
      history.state.open(id)
      try await poll { native.attachedSheet != nil }
      native.endSheet(try #require(native.attachedSheet), returnCode: .alertThirdButtonReturn)
      try await poll { main.pickingProfile }
      let picker = try #require(panel(LaunchPopover.self, in: main)?.state)
      #expect(picker.directory == cwd.path && workspace.snapshot?.sessions.isEmpty == true)
      try await poll { !picker.checkingDirectory }
      try #require(picker.verified != nil)
      picker.select(shell.id)
      picker.start()
      try await poll { main.selectedSession?.coreID != nil }
      #expect(main.selection != id && main.selectedSession?.cwd == cwd.path)
      try FileManager.default.moveItem(at: moved, to: file)
      let refreshed = try await submit(
        .listHistory(preferredProject: project.id, filter: ""), to: workspace)
      guard case .history(let rows) = refreshed else { throw WorkspaceTestError.unexpectedOutcome }
      #expect(rows.count == 1 && rows.first?.id == id && rows.first?.recovery == .resume)
    }
  }

  @Test @MainActor func endedAgentDefaultsToContinuationAndKeepsTheOriginalDirectory() async throws
  {
    let fixture = #"""
      #!/bin/sh
      if [ -f "$HOME/first" ]; then
        printf 'retained main screen\n'
        exit 7
      fi
      if [ -n "$ANYONE_SESSION_ID" ]; then
        /bin/mkdir -p "$HOME/.claude/projects/example"
        printf '{"sessionId":"%s","type":"user"}\n' "$ANYONE_SESSION_ID" > "$HOME/.claude/projects/example/$ANYONE_SESSION_ID.jsonl"
      fi
      : > "$HOME/first"
      printf '\033[?1049hwork\033[?1049l'
      """#
    _ = NSApplication.shared
    let native = VisibleWorkspaceWindow(
      contentRect: NSRect(x: 0, y: 0, width: 900, height: 600),
      styleMask: [.titled], backing: .buffered, defer: false)
    try await withWorkspaceWindow(claude: fixture, nativeWindow: native) {
      main, workspace, project, _, cwd in
      let agent = try #require(workspace.snapshot?.profiles.first { $0.agentKind == "claude" })
      let created = try await submit(
        .createSession(projectID: project.id, cwd: cwd.path, profileID: agent.id), to: workspace)
      guard case .session(let id) = created else { throw WorkspaceTestError.unexpectedOutcome }
      main.selectSession(id)
      try await poll { main.agentEnd?.showsPage == true && main.agentEnd?.recovery == .resume }
      let first = try #require(main.agentEnd)
      let toolbar = try #require(
        native.contentView?.subviews.flatMap(\.subviews)
          .compactMap { $0 as? NSHostingView<WorkspaceTitleBar> }.first)
      #expect(!toolbar.rootView.state.hasTerminal && !main.canFind)
      #expect(first.reason.contains("退出码 0"))
      #expect(main.terminal?.isHidden == true)
      let enter = try key(36, "\r", timestamp: 0, windowNumber: native.windowNumber)
      let escape = try key(53, "\u{1b}", timestamp: 0, windowNumber: native.windowNumber)
      main.toggleQuotas()
      #expect(native.handlePopoverKey?(enter) == false)
      #expect(native.handlePopoverKey?(escape) == true)
      #expect(native.handlePopoverKey?(escape) == false)
      let repeated = try key(
        36, "\r", repeatKey: true, timestamp: 0, windowNumber: native.windowNumber)
      #expect(native.handlePopoverKey?(repeated) == false)
      #expect(main.pendingContinuations.isEmpty)
      #expect(main.agentEnd?.run == first.run)
      native.sendEvent(enter)
      try await poll { main.agentEnd?.reason == "退出码 7" && main.agentEnd?.recovery == .resume }
      let second = try #require(main.agentEnd)
      #expect(!second.showsPage && second.run != first.run)
      #expect(main.selectedSession?.id == id && main.selectedSession?.cwd == cwd.path)
      #expect(main.terminal?.isHidden == false)
      let terminal = try #require(main.terminal)
      _ = try await waitForBinding(id, view: terminal, workspace: workspace)
      #expect(!terminal.acceptsWrites)
      #expect(toolbar.rootView.state.hasTerminal && main.canFind)
      let board = NSPasteboard.withUniqueName()
      defer { board.releaseGlobally() }
      let name = board.name.rawValue
      terminal.selectAll(nil)
      terminal.copySelection(to: { NSPasteboard(name: .init(name)) })
      try await poll { board.string(forType: .string)?.contains("retained main screen") == true }
      #expect(main.agentEnd == second)
      main.performEndAction(.archive, for: first.run)
      main.performEndAction(.terminal, for: second.run)
      try await poll { main.selectedSession?.agentKind == "shell" }
      #expect(main.selectedSession?.cwd == cwd.path && main.agentEnd == nil)
      main.selectSession(id)
      try await poll { main.agentEnd == second }
      #expect(main.perform(.close))
      try await poll { main.canReopenLatest && main.selection == nil }
      #expect(workspace.snapshot?.sessions.count == 1)
    }
  }

  @Test @MainActor func staleActivityOnlyFocusesUntilAnExplicitDormantSelection() async throws {
    try await withWorkspaceWindow { main, workspace, project, preset, _ in
      let created = try await submit(
        .createSession(projectID: project.id, profileID: preset.id), to: workspace)
      guard case .session(let id) = created else { throw WorkspaceTestError.unexpectedOutcome }
      var old = try #require(workspace.snapshot?.sessions.first { $0.id == id })
      old.extraRunningSubcalls = 1
      _ = try await submit(.closeSession(id), to: workspace)
      try await poll { workspace.snapshot?.hasArchivedSessions == true }
      _ = try await submit(.reopenSession(id), to: workspace)
      try await poll { main.snapshotValue?.sessions.first?.lifecycle == AnyoneDormant.rawValue }

      // Only the UI has the earlier list. The real state thread sees a dormant row.
      main.updateWorkspace(
        .make(projects: [project], profiles: [preset], sessions: [old], appActive: true))
      main.jumpToActivity(.working)
      try await poll { workspace.snapshot?.focused == id }
      _ = try await submit(.setAppActive(true), to: workspace)
      #expect(main.selection == id && main.selectedSession?.lifecycle == AnyoneDormant.rawValue)
      #expect(main.selectedSession?.coreID == nil)
      main.recoverSelectedSession(nil)
      try await poll { main.selectedSession?.coreID != nil }
      #expect(main.selectedSession?.coreID != old.coreID)
    }
  }

  enum AfterReopen {
    case shortcut(WorkspaceShortcut.Action)
    case search, clearSearch, compose
  }

  @Test(arguments: [
    AfterReopen.shortcut(.close), .shortcut(.choosePreset), .shortcut(.history),
    .shortcut(.find), .search, .clearSearch, .compose,
  ])
  @MainActor func aLateReopenCannotReplaceANewerDialogOrActivateAnotherShell(
    _ next: AfterReopen
  ) async throws {
    _ = NSApplication.shared
    let native = VisibleWorkspaceWindow(
      contentRect: NSRect(x: 0, y: 0, width: 900, height: 600),
      styleMask: .titled, backing: .buffered, defer: false)
    try await withWorkspaceWindow(nativeWindow: native) { main, workspace, project, preset, cwd in
      native.instance = .isolated(87)
      let (first, second) = try await createPair(
        workspace, project: project.id, preset: preset.id, cwd: cwd)
      // Leave one archive so canReopenLatest becomes true again only when
      // the previous completion has actually run.
      for id in [first, second] {
        _ = try await submit(.closeSession(id), to: workspace)
        try await poll { workspace.snapshot?.sessions.contains { $0.id == id } == false }
      }
      try #require(main.perform(.newTerminal))
      try await poll { main.selectedSession?.coreID != nil && main.canReopenLatest && main.canFind }
      let active = try #require(main.selectedSession)
      if case .shortcut(let action) = next {
        try #require(main.perform(.reopenLatest))
        try #require(main.perform(action))
      } else {
        // An in-place edit of the original popup also owns its focus.
        main.openHistory()
        let history = try #require(panel(WorkspaceHistoryPopover.self, in: main))
        try await poll { !history.state.loading }
        let content = try #require(panel(WorkspaceHistoryContent.self, in: history))
        let field = content.searchField
        field.selectText(nil)
        let editor = try #require(field.currentEditor() as? NSTextView)
        history.state.open(second)
        if case .compose = next {
          editor.setMarkedText(
            "zhongwen", selectedRange: NSRange(location: 8, length: 0),
            replacementRange: editor.selectedRange())
          try #require(editor.hasMarkedText() && history.state.filter.isEmpty)
        } else {
          history.state.search("new search")
          if case .clearSearch = next { history.state.search("") }
        }
      }
      #expect(!main.canReopenLatest)
      defer {
        if let sheet = native.attachedSheet {
          native.endSheet(sheet, returnCode: .alertFirstButtonReturn)
        }
        main.panels.closeAll()
      }
      try await poll { main.canReopenLatest && workspace.snapshot?.sessions.count == 2 }
      #expect(main.selection == active.id && main.selectedSession?.coreID == active.coreID)
      let resumed = try #require(workspace.snapshot?.sessions.first { $0.id != active.id })
      #expect(resumed.lifecycle == AnyoneDormant.rawValue && resumed.coreID == nil)
      switch next {
      case .shortcut(.close): #expect(native.attachedSheet != nil)
      case .shortcut(.choosePreset): #expect(main.pickingProfile)
      case .shortcut(.history): #expect(main.panels.open[.history] != nil)
      case .search, .clearSearch, .compose:
        let history = try #require(panel(WorkspaceHistoryPopover.self, in: main))
        if case .search = next { #expect(history.state.filter == "new search") }
        if case .compose = next {
          let content = try #require(panel(WorkspaceHistoryContent.self, in: history))
          let editor = try #require(content.searchField.currentEditor() as? NSTextView)
          #expect(editor.hasMarkedText() && editor.string == "zhongwen")
        }
      case .shortcut(.find): #expect(!main.findBar.isHidden)
      default: Issue.record("Unexpected shortcut")
      }
    }
  }

  @Test @MainActor func reopenLatestShortcutIsEnabledOnlyWithHistoryAndFocusesTheSession()
    async throws
  {
    _ = NSApplication.shared
    let nativeWindow = VisibleWorkspaceWindow(
      contentRect: NSRect(x: 0, y: 0, width: 900, height: 600),
      styleMask: [.titled], backing: .buffered, defer: false)
    try await withWorkspaceWindow(nativeWindow: nativeWindow) {
      main, workspace, project, preset, cwd in
      let menu = try #require(main.workspaceMenus().first?.submenu)
      let history = try #require(menu.item(withTitle: "历史会话…"))
      let reopen = try #require(menu.item(withTitle: "重新打开最近关闭的会话"))
      #expect(history.keyEquivalent == "y" && history.keyEquivalentModifierMask == .command)
      #expect(main.validateMenuItem(history))
      #expect(!main.validateMenuItem(reopen))
      #expect(
        reopen.keyEquivalent == "t" && reopen.keyEquivalentModifierMask == [.command, .shift])
      let created = try await submit(
        .createSession(projectID: project.id, cwd: cwd.path, profileID: preset.id), to: workspace)
      guard case .session(let id) = created else { throw WorkspaceTestError.unexpectedOutcome }
      let previous = try #require(workspace.snapshot?.sessions.first { $0.id == id }?.coreID)
      _ = try await submit(.closeSession(id), to: workspace)
      try await poll { main.validateMenuItem(reopen) }
      let key = try key(
        17, "T", modifiers: [.command, .shift], timestamp: 0,
        windowNumber: nativeWindow.windowNumber)
      #expect(nativeWindow.performKeyEquivalent(with: key))
      try await poll { main.selection == id && workspace.snapshot?.focused == id }
      try await poll {
        workspace.snapshot?.sessions.contains {
          $0.id == id && $0.coreID != nil && $0.coreID != previous
        }
          == true
      }
      #expect(!main.validateMenuItem(reopen))
    }
  }
}
