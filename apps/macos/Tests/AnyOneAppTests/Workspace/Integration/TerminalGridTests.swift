import AppKit
import CAnyoneCore
import Foundation
import Testing

@testable import AnyOneApp

extension WorkspaceIntegrationTests {
  @Test @MainActor func reopeningAtDefaultSizeResizesEvenUnselectedBackgroundPTYs() async throws {
    try await withDaemonHome { home in
      let fixtures = try await Task.detached {
        let fixture = try workspaceFixtures(in: home)
        _ = try makeExecutable(
          #"""
          #!/bin/sh
          report() { /bin/stty size > grid; }
          trap report WINCH
          report
          while :; do /bin/sleep .1; done
          """#, in: home, name: "fake-shell")
        return fixture
      }.value
      let (daemon, project, second) = fixtures
      let surface = TerminalSurfaceSize(width: 882, height: 512, scale: 1)
      for points in [22, 14] {
        let workspace = try await WorkspaceRuntime.open(
          home: home, daemonURL: daemon, refreshEnvironment: false)
        let view = TerminalView(workspace: workspace)
        let outcome: Result<Void, any Error>
        do {
          try await poll { workspace.snapshot != nil }
          if points == 22 {
            let profile = try #require(
              workspace.snapshot?.profiles.first { $0.agentKind == "shell" })
            guard case .project(let id) = try await submit(.addProject(project.path), to: workspace)
            else { throw WorkspaceTestError.unexpectedOutcome }
            _ = try await createPair(workspace, project: id, preset: profile.id, cwd: second)
          }
          try await poll { workspace.snapshot?.sessions.filter { $0.coreID != nil }.count == 2 }
          view.setFontSize(TerminalFont(points))
          view.updateSurface(surface, attached: true, showing: false)
          let match = await onUtility {
            let grid = surface.grid(TerminalFonts(scale: 1, size: .init(points)).metrics)
            return pollOnWorker(
              until: {
                [project, second].allSatisfy { dir in
                  let line = try? String(contentsOf: dir.appending(path: "grid"), encoding: .utf8)
                  return line?.split(whereSeparator: \.isWhitespace).compactMap { UInt16($0) }
                    == [grid.rows, grid.cols]
                }
              }, timeout: .seconds(4), interval: 0.02)
          }
          try #require(match, "PTY size on reattach at \(points) pt")
          #expect(view.inputSession == nil && workspace.snapshot?.focused == nil)
          #expect(workspace.snapshot?.sessions.allSatisfy { !$0.visible } == true)
          outcome = .success(())
        } catch { outcome = .failure(error) }
        await withCheckedContinuation { done in view.stop { done.resume() } }
        await workspace.shutdown()
        try outcome.get()
      }
    }
  }

  @Test @MainActor func terminalZoomUpdatesAllLiveGridsAndKeepsTheSameSessions() async throws {
    _ = NSApplication.shared
    let native = VisibleWorkspaceWindow(
      contentRect: NSRect(x: 0, y: 0, width: 1080, height: 660),
      styleMask: [.titled], backing: .buffered, defer: false)
    try await withWorkspaceWindow(nativeWindow: native) { main, workspace, project, profile, cwd in
      let (one, two) = try await createPair(
        workspace, project: project.id, preset: profile.id, cwd: cwd)
      let runtime = try #require(workspace.terminalRuntime)
      let view = try #require(main.terminal)
      main.selectSession(one)
      native.contentView?.layoutSubtreeIfNeeded()
      let surface = TerminalSurfaceSize(width: 780, height: 600, scale: 1)
      view.updateSurface(surface, attached: true, showing: true)
      let a = try await waitForBinding(one, view: view, workspace: workspace)
      let b = try #require(workspace.snapshot?.sessions.first { $0.id == two }?.coreID)
      try await waitForTerminalModes(
        runtime, readyText: [(a, project.name), (b, cwd.lastPathComponent)])
      for id in [a, b] {
        TerminalInputSession(runtime: runtime, id: id).send(
          .text("\r\n" + String(repeating: "x", count: 240) + "\r\n"))
      }
      let initialRenderer = try #require(await view.renderIdentity())
      let menu = try #require(
        main.workspaceMenus().compactMap(\.submenu).first { $0.title == "显示" })
      let reset = try #require(menu.items.first { $0.keyEquivalent == "0" })
      #expect(!main.validateMenuItem(reset))
      @MainActor func zoom(_ code: UInt16, _ text: String, shift: Bool = false) throws {
        let event = try key(
          code, text, modifiers: shift ? [.command, .shift] : .command,
          windowNumber: native.windowNumber)
        try #require(native.performKeyEquivalent(with: event))
      }
      @MainActor func waitForGrids(_ points: Int, surface: TerminalSurfaceSize) async throws {
        try await poll { view.fontSize.points == points }
        let measured = await onUtility {
          let metrics = TerminalFonts(scale: surface.scale, size: TerminalFont(points)).metrics
          let grid = surface.grid(metrics)
          return pollOnWorker(
            until: {
              [a, b].allSatisfy { id in
                // Observe VT geometry without requesting a background render frame.
                guard let text = screenText(runtime.raw, id) else { return false }
                let rows = text.split(separator: "\n", omittingEmptySubsequences: false)
                return rows.count == Int(grid.rows)
                  && rows.contains {
                    $0.utf8.count == Int(grid.cols) && $0.allSatisfy { $0 == "x" }
                  }
              }
            }, timeout: .seconds(4), interval: 0.02)
        }
        try #require(
          measured, "Both terminal grids should reflect \(points) pt at \(surface.scale)×")
      }
      try zoom(24, "=")
      try zoom(24, "+", shift: true)
      try zoom(24, "+")
      #expect(main.terminalFont.points == 17)
      #expect(main.validateMenuItem(reset))
      try await waitForGrids(17, surface: surface)
      main.selectSession(two)
      _ = try await waitForBinding(two, view: view, workspace: workspace)
      try zoom(27, "-")
      let retina = TerminalSurfaceSize(width: 1560, height: 1200, scale: 2)
      view.updateSurface(retina, attached: true, showing: true)
      try await waitForGrids(16, surface: retina)
      view.updateSurface(retina, attached: false, showing: false)
      try zoom(29, "0")
      try await poll { view.fontSize == .standard }
      view.updateSurface(retina, attached: true, showing: true)
      _ = try await waitForBinding(two, view: view, workspace: workspace)
      try await waitForGrids(14, surface: retina)
      #expect(!main.validateMenuItem(reset))
      #expect(main.selection == two && view.inputSession?.id == b)
      #expect(workspace.snapshot?.sessions.first(where: { $0.id == one })?.coreID == a)
      #expect(await view.renderIdentity()?.0 == initialRenderer.0)
    }
  }
}
