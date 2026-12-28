import AppKit
import CAnyoneCore
import Dispatch
import Foundation
import Metal
import Testing
import os

@testable import AnyOneApp

extension WorkspaceIntegrationTests {
  @Test @MainActor func shellExitWithoutScreenRequiresAVisibleReason() {
    _ = NSApplication.shared
    let pane = WorkspaceTerminalPane()
    let window = VisibleWorkspaceWindow(
      contentRect: NSRect(x: 0, y: 0, width: 720, height: 440),
      styleMask: [.titled], backing: .buffered, defer: false)
    window.contentView = pane
    pane.layoutSubtreeIfNeeded()
    #expect(!pane.exitMessageVisible)
    pane.show(.init(text: "已退出 · 退出码 7"))
    pane.layoutSubtreeIfNeeded()
    #expect(pane.exitMessageVisible)
    pane.isHidden = true
    #expect(!pane.exitMessageVisible)
    pane.isHidden = false
    pane.show(nil)
    #expect(!pane.exitMessageVisible)
    window.contentView = nil
  }

  @Test @MainActor func synchronizedOutputCannotConfirmARepaintOfCachedCells() async throws {
    try await withWorkspaceWindow(connectWindow: false) { _, workspace, project, preset, _ in
      let created = try await submit(
        .createSession(projectID: project.id, profileID: preset.id), to: workspace)
      guard case .session(let uuid) = created else { throw WorkspaceTestError.unexpectedOutcome }
      _ = try await submit(.setVisible(uuid, true), to: workspace)
      let id = try #require(workspace.snapshot?.sessions.first { $0.id == uuid }?.coreID)
      let runtime = try #require(workspace.terminalRuntime)
      try await waitForTerminalModes(runtime, readyText: [(id, project.name)])
      try await Task.detached {
        let input = TerminalInputSession(runtime: runtime, id: id)
        let renderer = try TerminalRenderer()
        let fonts = TerminalFonts(scale: 1)
        let grid = TerminalGrid(cols: 100, rows: 30)
        let size = fonts.metrics.surfaceSize(grid)
        let descriptor = MTLTextureDescriptor.texture2DDescriptor(
          pixelFormat: TerminalRenderer.pixelFormat, width: size.x, height: size.y, mipmapped: false
        )
        descriptor.usage = .renderTarget
        let texture = try #require(renderer.device.makeTexture(descriptor: descriptor))
        try renderer.configure(runtime: runtime.raw, fonts: fonts)
        var observed = 0
        func paint(_ receipt: TerminalRenderer.Presentation? = nil) throws
          -> TerminalRenderer.Outcome
        {
          try renderer.draw(
            runtime: runtime.raw, id: id, grid: grid, fonts: fonts,
            focused: false, blinkPhase: true, force: true,
            takePresentation: receipt.map { callback in { callback } }
          ) {
            TerminalRenderer.Surface(texture: texture) { _, handler in
              if handler != nil { observed += 1 }
            }
          }
        }
        guard case .submitted = try paint() else { throw WorkspaceTestError.unexpectedOutcome }
        input.send(.text("\u{1b}[?2026hheld-output"))
        try #require(pollOnWorker { screenText(runtime.raw, id)?.contains("held-output") == true })
        // A normal forced repaint may use the old surface during a VT hold.
        guard case .submitted = try paint(), case .submitted = try paint({ _ in }) else {
          throw WorkspaceTestError.unexpectedOutcome
        }
        #expect(observed == 0)
        input.send(.text("\u{1b}[?2026lready-output"))
        try #require(pollOnWorker { screenText(runtime.raw, id)?.contains("ready-output") == true })
        guard case .submitted = try paint({ _ in }) else {
          throw WorkspaceTestError.unexpectedOutcome
        }
        #expect(observed == 1)
        // The fixture normally reports wheel events to the child.
        input.send(
          .text("\u{1b}[?1003l" + String(repeating: "\r\nhistory", count: 90) + "\r\nnewest-output")
        )
        try #require(
          pollOnWorker { screenText(runtime.raw, id)?.contains("newest-output") == true })
        input.scroll(.init(lines: 22, x: 0, y: 0, modifiers: 0))
        try #require(
          pollOnWorker { screenText(runtime.raw, id)?.contains("newest-output") == false })
        guard case .submitted = try paint({ _ in }) else {
          throw WorkspaceTestError.unexpectedOutcome
        }
        #expect(observed == 1, "a frame showing scrollback cannot acknowledge newer output")
        input.scroll(.init(lines: -100, x: 0, y: 0, modifiers: 0))
        try #require(
          pollOnWorker { screenText(runtime.raw, id)?.contains("newest-output") == true })
        guard case .submitted = try paint({ _ in }) else {
          throw WorkspaceTestError.unexpectedOutcome
        }
        #expect(observed == 2)
      }.value
    }
  }

  @Test @MainActor func readingReceiptsBelongToTheRequestedVisibleFrame() async throws {
    try await withWorkspaceWindow(connectWindow: false) { _, workspace, project, preset, cwd in
      let (a, b) = try await createPair(
        workspace, project: project.id, preset: preset.id, cwd: cwd)
      // There is no display link on this detached view. Drive real Metal
      // encoding, then deliver synthetic scanout results in a controlled order.
      let view = TerminalView(workspace: workspace)
      let result: Result<Void, any Error>
      do {
        let size = TerminalSurfaceSize(width: 900, height: 525, scale: 1)
        view.updateSurface(size, attached: true, showing: true)
        view.bind(to: a)
        view.setInputFocused(true)
        let core = try await waitForBinding(a, view: view, workspace: workspace)
        try await waitForTerminalModes(
          try #require(workspace.terminalRuntime), readyText: [(core, project.name)])
        let device = try #require(MTLCreateSystemDefaultDevice())
        let descriptor = MTLTextureDescriptor.texture2DDescriptor(
          pixelFormat: TerminalRenderer.pixelFormat, width: size.width, height: size.height,
          mipmapped: false)
        descriptor.usage = .renderTarget
        let target = OffscreenTexture(
          value: try #require(device.makeTexture(descriptor: descriptor)))
        let receipts = OSAllocatedUnfairLock(initialState: [TerminalRenderer.Presentation]())
        let surface: @Sendable () -> TerminalRenderer.Surface? = {
          TerminalRenderer.Surface(texture: target.value) { _, presented in
            if let presented { receipts.withLock { $0.append(presented) } }
          }
        }
        var confirmed: [UInt64] = []
        @MainActor func request(_ version: UInt64) {
          view.requestReadingFrame(coreID: core, version: version) {
            #expect(Thread.isMainThread)
            confirmed.append(version)
          }
        }
        @MainActor func submitFrame() async throws -> TerminalRenderer.Presentation {
          guard case .submitted = await draw(view, surface: surface) else {
            throw WorkspaceTestError.unexpectedOutcome
          }
          return try #require(receipts.withLock { $0.popLast() })
        }
        @MainActor func deliver(_ receipt: TerminalRenderer.Presentation, time: CFTimeInterval = 1)
          async
        {
          receipt(time)
          await withCheckedContinuation { next in DispatchQueue.main.async { next.resume() } }
        }

        request(1)
        try #require(view.isWorkspaceFrameCovered)
        let firstPaint = try await submitFrame()
        await deliver(firstPaint)
        #expect(!view.isWorkspaceFrameCovered && confirmed.isEmpty)
        guard case .noSurface = await draw(view, surface: { nil }) else {
          throw WorkspaceTestError.unexpectedOutcome
        }
        let dropped = try await submitFrame()
        #expect(confirmed.isEmpty)
        await deliver(dropped, time: 0)
        #expect(confirmed.isEmpty)

        // One dropped drawable must not lose the request while output is idle.
        let current = try await submitFrame()
        request(1)
        view.wake(force: true)
        _ = await draw(view, surface: surface)
        #expect(receipts.withLock { $0.isEmpty } && confirmed.isEmpty)
        await deliver(dropped)
        #expect(confirmed.isEmpty)
        await deliver(current)
        await deliver(current)
        request(1)
        _ = await draw(view, surface: surface)
        #expect(confirmed == [1] && receipts.withLock { $0.isEmpty })

        // A draw already on the render queue cannot satisfy a later request.
        view.wake(force: true)
        await withCheckedContinuation { done in
          view.requestFrame(completed: { _ in done.resume() }, surface: surface)
          request(2)
        }
        #expect(receipts.withLock { $0.isEmpty })
        let old = try await submitFrame()
        request(3)
        let next = try await submitFrame()
        await deliver(old)
        #expect(confirmed == [1])
        await deliver(next)
        #expect(confirmed == [1, 3])

        request(4)
        let cancelled = try await submitFrame()
        cancelled(1)  // Already reported by Metal, still queued for the main actor.
        view.cancelReadingFrame()
        request(4)
        let replacement = try await submitFrame()
        await deliver(cancelled)
        #expect(confirmed == [1, 3])
        await deliver(replacement)
        #expect(confirmed == [1, 3, 4])

        request(5)
        let blurred = try await submitFrame()
        view.setInputFocused(false)
        view.setInputFocused(true)
        await deliver(blurred)
        request(6)
        let hidden = try await submitFrame()
        view.updateSurface(size, attached: true, showing: false)
        view.updateSurface(size, attached: true, showing: true)
        await deliver(hidden)
        request(7)
        let resized = try await submitFrame()
        view.updateSurface(.init(width: 850, height: 525, scale: 1), attached: true, showing: true)
        view.updateSurface(size, attached: true, showing: true)
        let correctSize = try await submitFrame()
        await deliver(resized)
        #expect(confirmed == [1, 3, 4])
        await deliver(correctSize)
        #expect(confirmed == [1, 3, 4, 7])

        request(8)
        let priorBinding = try await submitFrame()
        view.bind(to: b)
        _ = try await waitForBinding(b, view: view, workspace: workspace)
        request(8)
        let otherFirstPaint = try await submitFrame()
        _ = await draw(view, surface: surface)
        #expect(receipts.withLock { $0.isEmpty })
        view.bind(to: a)
        _ = try await waitForBinding(a, view: view, workspace: workspace)
        let returnPaint = try await submitFrame()
        await deliver(returnPaint)
        _ = await draw(view, surface: surface)
        await deliver(otherFirstPaint, time: 0)
        try await Task.sleep(for: .milliseconds(160))
        #expect(!view.wantsFrame && confirmed == [1, 3, 4, 7])
        request(8)
        let failed = try await submitFrame()
        await deliver(priorBinding)
        workspace.terminalEvent?(.notice(0, .runtimeFailed))
        await deliver(failed)
        #expect(view.failed && confirmed == [1, 3, 4, 7])
        result = .success(())
      } catch {
        result = .failure(error)
      }
      await withCheckedContinuation { done in view.stop { done.resume() } }
      try result.get()
    }
  }

  @Test @MainActor func workspaceOpensAndSwitchesResidentTerminalFrames() async throws {
    try await withDaemonHome { home in
      let fixtures = await onUtility { Result { try workspaceFixtures(in: home) } }
      let (daemon, project, secondCWD) = try fixtures.get()
      let initial = try await WorkspaceRuntime.open(
        home: home, daemonURL: daemon, refreshEnvironment: false)
      let endpoints: (UUID, UUID)
      do {
        do {
          let duplicate = try await WorkspaceRuntime.open(
            home: home, daemonURL: daemon, refreshEnvironment: false)
          await duplicate.shutdown()
          Issue.record("duplicate workspace must not open")
        } catch {
          #expect(error as? WorkspaceError == .alreadyRunning)
        }
        try await poll { initial.snapshot != nil }
        #expect(initial.snapshot?.environmentRefresh == nil)
        let profile = try #require(initial.snapshot?.profiles.first { $0.agentKind == "shell" })
        #expect(profile.isDefault && profile.optionAsAlt == UInt32(AnyoneAltBoth.rawValue))
        let added = try await submit(.addProject(project.path), to: initial)
        guard case .project(let pid) = added else { throw WorkspaceTestError.unexpectedOutcome }
        let first = try await submit(
          .createSession(projectID: pid, profileID: profile.id), to: initial)
        let second = try await submit(
          .createSession(projectID: pid, cwd: secondCWD.path, profileID: profile.id), to: initial)
        guard case .session(let a) = first, case .session(let b) = second else {
          throw WorkspaceTestError.unexpectedOutcome
        }
        #expect(initial.snapshot?.sessions.filter { $0.coreID != nil }.count == 2)
        endpoints = (a, b)
      } catch {
        await initial.shutdown()
        throw error
      }
      await initial.shutdown()

      let workspace = try await WorkspaceRuntime.open(
        home: home, daemonURL: daemon, refreshEnvironment: false)
      let view = TerminalView(workspace: workspace)
      let (first, second) = endpoints
      let test: Result<Void, any Error>
      do {
        try await poll { workspace.snapshot?.sessions.filter { $0.coreID != nil }.count == 2 }
        #expect(workspace.snapshot?.sessions.allSatisfy { !$0.visible } == true)
        #expect(workspace.snapshot?.projects.first?.name == "项目")
        #expect(try await submit(.setAppActive(true), to: workspace) == .done)
        #expect(workspace.snapshot?.appActive == true)

        let device = try #require(MTLCreateSystemDefaultDevice())
        let descriptor = MTLTextureDescriptor.texture2DDescriptor(
          pixelFormat: TerminalRenderer.pixelFormat, width: 900, height: 525, mipmapped: false)
        descriptor.usage = .renderTarget
        let texture = try #require(device.makeTexture(descriptor: descriptor))
        view.updateSurface(.init(width: 900, height: 525, scale: 1), attached: true, showing: true)
        view.bind(to: first)
        let a = try await waitForBinding(first, view: view, workspace: workspace)
        let firstCursor = try await firstPaint(view, texture: texture, requireText: true)
        let identity = try #require(await view.renderIdentity())
        #expect(identity.1 != 0)
        view.bind(to: second)
        let b = try await waitForBinding(second, view: view, workspace: workspace)
        #expect(a != b)
        let secondCursor = try await firstPaint(view, texture: texture, requireText: true)
        #expect(secondCursor.cellFromTop.minX > firstCursor.cellFromTop.minX)
        let rebound = try #require(await view.renderIdentity())
        #expect(identity == rebound)
        try await poll {
          workspace.snapshot?.sessions.first { $0.id == first }?.visible == false
            && workspace.snapshot?.sessions.first { $0.id == second }?.visible == true
        }

        // Run the warmed switch benchmark on demand to avoid a timing assertion
        // in normal test runs on busy machines. Includes Main↔render queue hops,
        // the cached frame copy and Metal submission, not display scanout.
        if ProcessInfo.processInfo.environment["ANYONE_BENCH_SWITCH"] == "1" {
          @MainActor func measure(_ uuid: UUID, _ id: UInt64) async throws -> Double {
            let start = DispatchTime.now().uptimeNanoseconds
            view.bind(to: uuid)
            _ = await view.renderIdentity()
            let deadline = ContinuousClock.now + .seconds(1)
            while view.inputSession?.id != id {
              guard ContinuousClock.now < deadline else { throw WorkspaceTestError.timeout }
              await Task.yield()
            }
            _ = try await firstPaint(view, texture: texture, requireText: false)
            return Double(DispatchTime.now().uptimeNanoseconds - start) / 1e6
          }
          @MainActor func warmed(_ label: String) async throws {
            let atlas = try #require(await view.renderIdentity())
            var samples: [Double] = []
            for _ in 0..<50 {
              samples.append(try await measure(first, a))
              samples.append(try await measure(second, b))
            }
            samples.sort()
            let end = try #require(await view.renderIdentity())
            print(
              "workspace resident switch \(label): P95 \(samples[94]) ms, P99 \(samples[98]) ms, "
                + "atlas \(atlas.1) to \(end.1) (n=\(samples.count))")
            #expect(atlas == end)
            #expect(samples[94] < 4)
          }
          try await warmed("prompt")

          // Distinct glyph sets make repopulating the atlas on each switch
          // observable. Keep one-time rasterization outside the warm samples.
          let runtime = try #require(workspace.terminalRuntime)
          await Task.detached {
            for (id, base, emoji, marker) in [(a, 0x4E00, "🧭", "west"), (b, 0x6000, "🪴", "east")] {
              let glyphs = String(
                (base..<(base + 512)).compactMap { UnicodeScalar($0).map(Character.init) })
              TerminalInputSession(runtime: runtime, id: id).send(
                .text("\r\n" + glyphs + emoji + "\r\n" + marker))
            }
          }.value
          try await waitForTerminalModes(runtime, readyText: [(a, "west"), (b, "east")])
          let coldA = try await measure(first, a)
          let coldB = try await measure(second, b)
          print("first switch to disjoint CJK and emoji: \(coldA) ms, \(coldB) ms")
          try await warmed("CJK and emoji")
        }
        try await verifyDrawableFailuresAfterRebinding(
          first: first, second: second, view: view, workspace: workspace, texture: texture)
        #expect(try await submit(.closeSession(second), to: workspace) == .done)
        try await poll {
          workspace.snapshot?.sessions.contains { $0.id == second } == false
            && view.inputSession == nil
        }
        #expect(view.isWorkspaceFrameCovered)
        try await verifyFailedFocusClearsFrameAndInput(
          closed: second, live: first, view: view, workspace: workspace, texture: texture)
        #expect(try await submit(.closeSession(first), to: workspace) == .done)
        try await poll { workspace.snapshot?.sessions.isEmpty == true }
        test = .success(())
      } catch {
        test = .failure(error)
      }
      await withCheckedContinuation { done in view.stop { done.resume() } }
      await workspace.shutdown()
      try test.get()
    }
  }

  @Test @MainActor func fatalTerminalErrorCoversItsFrameAndKeepsTheWindowBanner() async throws {
    try await withWorkspaceWindow { window, workspace, project, preset, cwd in
      let (first, second) = try await createPair(
        workspace, project: project.id, preset: preset.id, cwd: cwd)
      let view = try #require(window.terminal)
      // The test owns frame submission, with no display link or automatic first draw.
      view.removeFromSuperview()
      let size = TerminalSurfaceSize(width: 900, height: 525, scale: 1)
      window.selectSession(first)
      view.updateSurface(size, attached: true, showing: true)
      _ = try await waitForBinding(first, view: view, workspace: workspace)

      let device = try #require(MTLCreateSystemDefaultDevice())
      let descriptor = MTLTextureDescriptor.texture2DDescriptor(
        pixelFormat: TerminalRenderer.pixelFormat, width: size.width, height: size.height,
        mipmapped: false)
      descriptor.usage = .renderTarget
      let texture = try #require(device.makeTexture(descriptor: descriptor))
      _ = try await firstPaint(view, texture: texture, requireText: true)
      #expect(!view.isWorkspaceFrameCovered)

      workspace.terminalEvent?(.notice(0, .runtimeFailed))
      let error = try #require(view.workspaceFailure)
      #expect(view.isWorkspaceFrameCovered)
      #expect(!view.hasUsableWorkspaceBinding)
      let content = try #require(window.window.contentView)
      #expect(visibleLabels(in: content).contains(error))
      #expect(!visibleLabels(in: view).contains(error))

      window.selectSession(second)
      _ = try await submit(.setAppActive(true), to: workspace)
      #expect(window.selection == second)
      #expect(workspace.snapshot?.focused == first)
      #expect(view.isWorkspaceFrameCovered && !view.hasUsableWorkspaceBinding)
      #expect(visibleLabels(in: content).contains(error))
    }
  }

  @Test @MainActor func firstDirtyAfterIdleStartsDrawingButABurstWaitsForTheNextTick() async throws
  {
    _ = NSApplication.shared
    let window = VisibleWorkspaceWindow(
      contentRect: NSRect(x: 0, y: 0, width: 900, height: 600),
      styleMask: .titled, backing: .buffered, defer: false)
    try await withWorkspaceWindow(nativeWindow: window) { main, workspace, project, preset, _ in
      window.instance = .isolated(781)
      let outcome = try await submit(
        .createSession(projectID: project.id, profileID: preset.id), to: workspace)
      guard case .session(let id) = outcome else { throw WorkspaceTestError.unexpectedOutcome }
      let view = try #require(main.terminal)
      main.selectSession(id)
      window.contentView?.layoutSubtreeIfNeeded()
      let core = try await waitForBinding(id, view: view, workspace: workspace)
      try await waitForTerminalModes(
        try #require(workspace.terminalRuntime), readyText: [(core, project.name)])

      try await onIdleDraw(view) {
        workspace.terminalEvent?(.dirty)
        #expect(!view.wantsFrame)
        workspace.terminalEvent?(.dirty)
        #expect(view.wantsFrame)
      }
      #expect(view.inputSession?.id == core)
    }
  }

  @Test @MainActor func visibleResidentSwitchQueuesTheFrameBeforeTheNextUIUpdate() async throws {
    _ = NSApplication.shared
    let window = VisibleWorkspaceWindow(
      contentRect: NSRect(x: 0, y: 0, width: 900, height: 600),
      styleMask: .titled, backing: .buffered, defer: false)
    try await withWorkspaceWindow(nativeWindow: window) { main, workspace, project, preset, cwd in
      window.instance = .isolated(782)
      let (a, b) = try await createPair(workspace, project: project.id, preset: preset.id, cwd: cwd)
      let view = try #require(main.terminal)
      let second = try #require(workspace.snapshot?.sessions.first { $0.id == b }?.coreID)
      main.selectSession(a)
      window.contentView?.layoutSubtreeIfNeeded()
      let first = try await waitForBinding(a, view: view, workspace: workspace)
      try await waitForTerminalModes(
        try #require(workspace.terminalRuntime), readyText: [(first, project.name)])
      try await onIdleDraw(view) {
        main.selectSession(b)
        #expect(view.hasUsableWorkspaceBinding)
        #expect(view.inputSession?.id == second && view.isWorkspaceFrameCovered)
        // Switch again before B's draw callback. It must not uncover B.
        main.selectSession(a)
        #expect(view.inputSession?.id == first && view.isWorkspaceFrameCovered)
      }
      try await onIdleDraw(view) {
        #expect(view.inputSession?.id == first && view.hasUsableWorkspaceBinding)
      }
      #expect(main.selection == a)
    }
  }

  @MainActor private func onIdleDraw(
    _ view: TerminalView, _ action: @escaping @MainActor () -> Void
  ) async throws {
    let window = try #require(view.window)
    // Drain any initial draw without depending on when the test host's
    // display link runs. A submitted frame schedules one final idle probe.
    let device = try #require(MTLCreateSystemDefaultDevice())
    let scale = window.backingScaleFactor
    let descriptor = MTLTextureDescriptor.texture2DDescriptor(
      pixelFormat: TerminalRenderer.pixelFormat, width: Int(view.bounds.width * scale),
      height: Int(view.bounds.height * scale), mipmapped: false)
    descriptor.usage = .renderTarget
    let target = OffscreenTexture(value: try #require(device.makeTexture(descriptor: descriptor)))
    try await poll(
      until: {
        await withCheckedContinuation { done in
          view.requestFrame(
            completed: { result in
              // Act inside completion. Yielding after observing idle would
              // let a display tick or the real PTY start another draw.
              guard case .idle = result, !view.isWorkspaceFrameCovered, !view.wantsFrame else {
                done.resume(returning: false)
                return
              }
              action()
              done.resume(returning: true)
            },
            surface: { TerminalRenderer.Surface(texture: target.value) })
        }
      }, interval: .milliseconds(1))
  }

  @Test @MainActor func fullWidthDetailsPauseFramesWithoutDetachingTheLivePTY() async throws {
    _ = NSApplication.shared
    let native = VisibleWorkspaceWindow(
      contentRect: NSRect(x: 0, y: 0, width: 720, height: 440),
      styleMask: [.titled], backing: .buffered, defer: false)
    try await withWorkspaceWindow(nativeWindow: native) {
      controller, workspace, project, preset, cwd in
      let outcome = try await submit(
        .createSession(projectID: project.id, cwd: cwd.path, profileID: preset.id), to: workspace)
      guard case .session(let id) = outcome else { throw WorkspaceTestError.unexpectedOutcome }
      let terminal = try #require(controller.terminal)
      let pane = try #require(
        sequence(first: terminal as NSView, next: { $0.superview })
          .compactMap { $0 as? WorkspaceTerminalPane }.first)
      native.setContentSize(NSSize(width: 720, height: 440))
      controller.selectSession(id)
      native.contentView?.layoutSubtreeIfNeeded()
      let core = try await waitForBinding(id, view: terminal, workspace: workspace)
      try await poll { workspace.snapshot?.sessions.first?.visible == true }
      let original = terminal.frame
      let call = WorkspaceSnapshot.Subcall.make(
        session: id, agentKind: "pi", cwd: cwd.path, startedAt: Date(), stderrPath: "/tmp/output")
      let drawer = WorkspaceSubcallDrawer(call: call, now: Date())
      pane.showDrawer(drawer)
      drawer.focus()
      try #require(drawer.frame == original)
      try await poll { workspace.snapshot?.sessions.first?.visible == false }
      #expect(terminal.inputSession?.id == core && terminal.frame == original)
      terminal.wake(force: true)
      let hidden = await draw(terminal) { nil }
      #expect(hidden == nil)

      native.setContentSize(NSSize(width: 1100, height: 600))
      native.contentView?.layoutSubtreeIfNeeded()
      try await poll { workspace.snapshot?.sessions.first?.visible == true }
      #expect(drawer.frame.width < terminal.frame.width && terminal.inputSession?.id == core)
      native.setContentSize(NSSize(width: 720, height: 440))
      native.contentView?.layoutSubtreeIfNeeded()
      try await poll { workspace.snapshot?.sessions.first?.visible == false }
      // Wrap a line in the echo fixture to check the restored grid as well as
      // distinguishing the revealed cursor from a previously painted frame.
      let input = try #require(terminal.inputSession)
      let line = String(repeating: "x", count: 240)
      await onUtility { input.send(.text("\r\n" + line + "\r\nrevealed")) }
      let content = try #require(drawer.superview)
      pane.showDrawer(nil, animated: true)
      #expect(drawer.superview == nil && !terminal.coveredByDetails)
      #expect(
        content.layer?.sublayers?.contains { $0.animation(forKey: "subcall.exit") != nil } != true)
      try await poll { workspace.snapshot?.sessions.first?.visible == true }
      #expect(terminal.inputSession?.id == core && terminal.frame == original)
      let scale = native.backingScaleFactor
      let device = try #require(MTLCreateSystemDefaultDevice())
      let descriptor = MTLTextureDescriptor.texture2DDescriptor(
        pixelFormat: TerminalRenderer.pixelFormat, width: Int(original.width * scale),
        height: Int(original.height * scale), mipmapped: false)
      descriptor.usage = .renderTarget
      let texture = try #require(device.makeTexture(descriptor: descriptor))
      // This window has a display link. Either it or the offscreen draw can
      // submit the frame, after which an unchanged terminal goes idle.
      let target = OffscreenTexture(value: texture)
      do {
        try await poll(
          until: {
            if let cell = terminal.cursor?.cellFromTop, cell.minY >= 2 * cell.height, cell.minX > 8
            {
              return true
            }
            _ = await draw(terminal) { TerminalRenderer.Surface(texture: target.value) }
            return false
          }, interval: .milliseconds(1))
      } catch WorkspaceTestError.timeout {
        Issue.record("The revealed PTY did not paint its new cursor position")
      }
      let metrics = try #require(terminal.cursor?.metrics)
      let grid = metrics.grid(pixelWidth: descriptor.width, pixelHeight: descriptor.height)
      let runtime = try #require(workspace.terminalRuntime)
      let text = await onUtility { screenText(runtime.raw, core) }
      let rows = try #require(text).split(separator: "\n", omittingEmptySubsequences: false)
      #expect(rows.count == Int(grid.rows))
      #expect(rows.contains(line.prefix(Int(grid.cols))))
    }
  }

  @MainActor private func verifyDrawableFailuresAfterRebinding(
    first: UUID, second: UUID, view: TerminalView, workspace: WorkspaceRuntime,
    texture: any MTLTexture
  ) async throws {
    view.bind(to: first)
    #expect(view.isWorkspaceFrameCovered)
    _ = try await waitForBinding(first, view: view, workspace: workspace)
    try await poll {
      workspace.snapshot?.sessions.first { $0.id == first }?.visible == true
    }
    let firstAttempt = await draw(view, surface: { nil })
    guard case .noSurface = firstAttempt else { throw WorkspaceTestError.unexpectedOutcome }
    // Drive the display tick only after the retry timer asks for one.
    try await poll { view.wantsFrame }
    let retry = await draw(view, surface: { nil })
    guard case .noSurface = retry else { throw WorkspaceTestError.unexpectedOutcome }
    try await Task.sleep(for: .milliseconds(150))
    #expect(!view.wantsFrame && view.isWorkspaceFrameCovered)

    view.bind(to: second)
    #expect(view.isWorkspaceFrameCovered)
    _ = try await waitForBinding(second, view: view, workspace: workspace)
    let offscreen = OffscreenTexture(value: texture)
    let presented = OSAllocatedUnfairLock(initialState: Optional<Bool>.none)
    let scanout = OSAllocatedUnfairLock(initialState: TerminalRenderer.Presentation?.none)
    let submission = await draw(view) {
      TerminalRenderer.Surface(texture: offscreen.value) { command, report in
        scanout.withLock { $0 = report }
        // Simulate WindowServer skipping scanout after a Metal submission.
        command.addCompletedHandler { _ in presented.withLock { $0 = false } }
      }
    }
    guard case .submitted = submission else { throw WorkspaceTestError.unexpectedOutcome }
    #expect(!view.isWorkspaceFrameCovered)
    let probe = await draw(view, surface: { nil })
    guard case .idle(blinking: false) = probe else { throw WorkspaceTestError.unexpectedOutcome }
    try await poll { presented.withLock { $0 } == false }
    try await Task.sleep(for: .milliseconds(150))
    #expect(!view.wantsFrame && !view.isWorkspaceFrameCovered)
    // A missing callback alone must not spin. A confirmed skipped first
    // drawable gets a single repaint even if the PTY is now silent.
    let skipped = try #require(scanout.withLock { $0 })
    skipped(0)
    await withCheckedContinuation { next in DispatchQueue.main.async { next.resume() } }
    #expect(!view.wantsFrame, "do not retry inside the same activation")
    try await poll { view.wantsFrame }
    let repainted = await draw(view) {
      TerminalRenderer.Surface(texture: offscreen.value) { _, report in
        scanout.withLock { $0 = report }
      }
    }
    guard case .submitted = repainted else { throw WorkspaceTestError.unexpectedOutcome }
    #expect(scanout.withLock { $0 == nil })
    let idle = await draw(view, surface: { nil })
    guard case .idle = idle else { throw WorkspaceTestError.unexpectedOutcome }
    #expect(!view.wantsFrame)
  }

  @MainActor private func verifyFailedFocusClearsFrameAndInput(
    closed: UUID, live: UUID, view: TerminalView, workspace: WorkspaceRuntime,
    texture: any MTLTexture
  ) async throws {
    view.bind(to: live)
    let id = try await waitForBinding(live, view: view, workspace: workspace)
    _ = try await firstPaint(view, texture: texture, requireText: true)
    #expect(!view.isWorkspaceFrameCovered && view.acceptsWrites)
    view.bind(to: nil)
    #expect(view.isWorkspaceFrameCovered && view.inputSession == nil && !view.acceptsWrites)

    var failures: [(UUID, WorkspaceError)] = []
    view.onFocusFailure = { failures.append(($0, $1)) }
    defer { view.onFocusFailure = nil }
    view.bind(to: closed)
    view.bind(to: live)
    // The state thread handles this after the pending focus attempts. The
    // failed result for the old selection must not clear the new binding.
    _ = try await submit(.setAppActive(true), to: workspace)
    #expect(failures.isEmpty)
    _ = try await waitForBinding(live, view: view, workspace: workspace)
    _ = try await firstPaint(view, texture: texture, requireText: true)
    #expect(!view.isWorkspaceFrameCovered)

    view.bind(to: closed)
    #expect(view.isWorkspaceFrameCovered && view.inputSession == nil && !view.acceptsWrites)
    view.insertText(
      "must-not-reach-old-pty", replacementRange: NSRange(location: NSNotFound, length: 0))
    try await poll { !failures.isEmpty }
    #expect(failures.count == 1 && failures.first?.0 == closed)
    #expect(failures.first?.1.status == UInt32(AnyoneWorkspaceNotFound.rawValue))
    let labels = view.subviews.compactMap { ($0 as? NSTextField)?.stringValue }
    #expect(labels.contains("会话不存在或已关闭"))
    #expect(view.isWorkspaceFrameCovered && view.inputSession == nil && !view.acceptsWrites)

    let runtime = try #require(workspace.terminalRuntime)
    let screen = await onUtility {
      let marker = "after-failed-focus"
      TerminalInputSession(runtime: runtime, id: id).send(.text(marker))
      var text = ""
      _ = pollOnWorker(
        until: {
          text = screenText(runtime.raw, id) ?? ""
          return text.contains(marker)
        }, interval: 0.01)
      return text
    }
    #expect(screen.contains("after-failed-focus") && !screen.contains("must-not-reach-old-pty"))
  }

  @MainActor func firstPaint(
    _ view: TerminalView, texture: any MTLTexture, requireText: Bool
  )
    async throws -> TerminalCursorGeometry
  {
    let offscreen = OffscreenTexture(value: texture)
    var painted: TerminalCursorGeometry?
    try await poll(
      until: {
        let result = await draw(view) {
          TerminalRenderer.Surface(texture: offscreen.value)
        }
        guard case .submitted(let cursor) = result, !requireText || cursor.cellFromTop.minX > 8
        else {
          return false
        }
        painted = cursor
        return true
      }, interval: .milliseconds(1))
    return try #require(painted)
  }

  @MainActor func draw(
    _ view: TerminalView, surface: @escaping @Sendable () -> TerminalRenderer.Surface?
  ) async -> TerminalRenderer.Outcome? {
    await withCheckedContinuation { done in
      view.requestFrame(completed: { done.resume(returning: $0) }, surface: surface)
    }
  }
}

// Only the serial render queue uses the texture as a render target.
private struct OffscreenTexture: @unchecked Sendable { let value: any MTLTexture }
