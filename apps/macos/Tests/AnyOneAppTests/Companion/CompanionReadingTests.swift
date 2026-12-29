import AppKit
import CAnyoneCore
import Testing

@testable import AnyOneApp

extension WorkspaceIntegrationTests {
  @Test @MainActor func companionStaysStillOnHistoryAndSelectionAfterTheInputPause() async throws {
    _ = NSApplication.shared
    let native = VisibleWorkspaceWindow(
      contentRect: .init(x: 0, y: 0, width: 1024, height: 740), styleMask: .borderless,
      backing: .buffered, defer: false)
    try await withWorkspaceWindow(nativeWindow: native) { main, workspace, project, preset, cwd in
      let (first, second) = try await createPair(
        workspace, project: project.id, preset: preset.id, cwd: cwd)
      _ = try await submit(.setAppActive(true), to: workspace)
      let terminal = try #require(main.terminal)
      main.sidebarState.lowPower = false
      main.selectSession(first)
      native.contentView?.layoutSubtreeIfNeeded()
      terminal.updateSurface(
        TerminalSurfaceSize(width: 780, height: 560, scale: 1), attached: true, showing: true)
      let id = try await waitForBinding(first, view: terminal, workspace: workspace)
      let runtime = try #require(workspace.terminalRuntime)
      try await waitForTerminalModes(runtime, readyText: [(id, project.name)])
      try #require(native.makeFirstResponder(terminal))
      terminal.updateInputFocus()
      let input = try #require(terminal.inputSession)
      let stage = try #require(main.sidebarState.companion)
      let geometry = terminal.frame
      let before = try #require(workspace.snapshot)
      var working = before
      working.subcallsBySession[second] = [.make(id: 7, session: second)]
      guard !MotionTokens.reduceMotion else { return }
      try await poll { terminal.acceptsAutomaticDetails }
      main.updateWorkspace(working)
      try await poll { stage.action == .team }
      main.updateWorkspace(before)
      let fonts = TerminalFonts(scale: 1)
      var frame = AnyoneFrame()
      frame.at_live_edge = false
      input.send(
        .text("\u{1b}[?1003l" + String(repeating: "\r\nhistory", count: 96) + "\r\nnewest-output"))
      try await waitForTerminalModes(runtime, readyText: [(id, "newest-output")])
      input.scroll(.init(lines: 22, x: 0, y: 0, modifiers: 0))
      try await poll { await onUtility { !input.atLiveEdgeWithoutSelection() } }
      // Drive the same focus callback as a committed frame on this offscreen window.
      terminal.updateInputGeometry(
        .init(frame: frame, metrics: fonts.metrics, scale: 1, textFace: fonts.textFace))
      terminal.onReadingFocusChanged?()
      try await Task.sleep(for: .milliseconds(1100))
      main.updateWorkspace(working)
      #expect(!main.sidebarState.allowCompanionTransitions && !main.sidebarState.animateFlow)
      #expect(!stage.isPlaying && main.sidebarState.content.activity.working == [second])
      #expect(await onUtility { !input.atLiveEdgeWithoutSelection() })
      #expect(
        main.selection == first && terminal.inputSession?.id == id && terminal.frame == geometry)
      main.updateWorkspace(before)
      input.scroll(.init(lines: -200, x: 0, y: 0, modifiers: 0))
      try await poll { await onUtility { input.atLiveEdgeWithoutSelection() } }
      frame.at_live_edge = true
      terminal.updateInputGeometry(
        .init(frame: frame, metrics: fonts.metrics, scale: 1, textFace: fonts.textFace))
      terminal.onReadingFocusChanged?()
      terminal.selectAll(nil)
      try await poll { !terminal.hasPendingInput }
      let selected = await onUtility { try? input.selectionSnapshot().get() }
      try #require(selected?.contains("newest-output") == true)
      try await Task.sleep(for: .milliseconds(1100))
      main.updateWorkspace(working)
      terminal.enqueueInput {}
      try await poll { !terminal.hasPendingInput }
      await Task.yield()
      #expect(!stage.isPlaying)
      #expect(await onUtility { (try? input.selectionSnapshot().get()) == selected })
      #expect(
        native.firstResponder === terminal && main.selection == first
          && terminal.inputSession?.id == id)
    }
  }
}
