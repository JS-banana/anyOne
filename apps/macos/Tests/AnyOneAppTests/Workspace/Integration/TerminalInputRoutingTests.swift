import AppKit
import CAnyoneCore
import Dispatch
import Foundation
import Testing

@testable import AnyOneApp

extension WorkspaceIntegrationTests {
  @Test @MainActor func heldPanelGesturesDoNotEscapeIntoTheLivePTY() async throws {
    _ = NSApplication.shared
    let window = VisibleWorkspaceWindow(
      contentRect: .init(x: 0, y: 0, width: 900, height: 600),
      styleMask: .titled, backing: .buffered, defer: false)
    try await withWorkspaceWindow(nativeWindow: window) { main, workspace, project, preset, _ in
      let outcome = try await submit(
        .createSession(projectID: project.id, profileID: preset.id), to: workspace)
      guard case .session(let first) = outcome else { throw WorkspaceTestError.unexpectedOutcome }
      let terminal = try #require(main.terminal)
      main.selectSession(first)
      terminal.updateSurface(
        .init(width: 900, height: 525, scale: 1), attached: true, showing: true)
      let core = try await waitForBinding(first, view: terminal, workspace: workspace)
      try await waitForTerminalModes(
        try #require(workspace.terminalRuntime), readyText: [(core, project.name)])
      try #require(window.makeFirstResponder(terminal))
      let snapshot = try #require(workspace.snapshot)
      let content = CompanionOverview(
        activity: main.sidebarState.content.activity, snapshot: snapshot, display: .init(),
        recap: false, now: Date())
      let send = terminal.sendInput
      var keys: [TerminalInputEvent] = []
      terminal.sendInput = { event in
        if case .key = event { keys.append(event) }
        send(event)
      }
      defer { terminal.sendInput = send }
      @MainActor func check(
        _ panel: any WorkspacePanel, _ kind: WorkspacePanels.Kind, _ code: UInt16, _ text: String
      ) throws {
        keys.removeAll()
        main.panels.present(panel, as: kind)
        window.sendEvent(try key(code, text, windowNumber: window.windowNumber))
        // Deliver the native dismissal between key-down and its repeat without
        // ordering a popover onto the desktop.
        panel.onDismiss()
        try #require(main.panels.open[kind] == nil && window.firstResponder === terminal)
        window.sendEvent(try key(code, text, repeatKey: true, windowNumber: window.windowNumber))
        window.sendEvent(try key(code, text, type: .keyUp, windowNumber: window.windowNumber))
        #expect(keys.isEmpty, "Panel \(kind) leaked code \(code)")
      }
      try check(
        WorkspaceQuotaPopover(.init(session: nil, quotas: [], now: Date())), .quota, 53, "\u{1b}")
      try check(CompanionPopover(.init(content: content)), .companion, 53, "\u{1b}")
      try check(WorkspaceShortcutPopover(), .shortcuts, 53, "\u{1b}")
      try check(WorkspaceHistoryPopover(), .history, 53, "\u{1b}")
      try check(WorkspaceHistoryPopover(), .history, 36, "\r")
      try check(WorkspaceHistoryPopover(), .history, 76, "\r")
      for (code, text) in [(UInt16(125), "\u{F701}"), (126, "\u{F700}")] {
        try check(WorkspaceHistoryPopover(), .history, code, text)
        try check(WorkspaceChangesPopover(project: project, owner: window), .changes, code, text)
        try check(
          WorkspaceActivityPopover(content: main.sidebarState.content, owner: window), .activity,
          code, text)
      }
      terminal.insertText("after-panels", replacementRange: .init(location: NSNotFound, length: 0))
      try await poll { !terminal.hasPendingInput }
      let raw = await onUtility {
        let log = URL(filePath: project.root).appending(path: "input-log")
        var bytes = ""
        _ = pollOnWorker {
          bytes = (try? String(contentsOf: log, encoding: .utf8)) ?? ""
          return bytes.contains("after-panels")
        }
        return bytes
      }
      let plain = raw.replacingOccurrences(of: "\u{1b}[I", with: "")
        .replacingOccurrences(of: "\u{1b}[O", with: "")
      #expect(plain == "after-panels")
      keys.removeAll()
      window.sendEvent(try key(53, "\u{1b}", windowNumber: window.windowNumber))
      window.sendEvent(try key(53, "\u{1b}", type: .keyUp, windowNumber: window.windowNumber))
      #expect(keys.count == 2)
    }
  }

  @Test @MainActor func pasteConfirmationCannotCrossBindingsOrRepeatCancelledText() async throws {
    _ = NSApplication.shared
    let native = VisibleWorkspaceWindow(
      contentRect: NSRect(x: 0, y: 0, width: 900, height: 600),
      styleMask: [.titled], backing: .buffered, defer: false)
    try await withWorkspaceWindow(nativeWindow: native) { main, workspace, project, preset, cwd in
      let (a, b) = try await createPair(
        workspace, project: project.id, preset: preset.id, cwd: cwd)
      let view = try #require(main.terminal)
      main.selectSession(a)
      view.updateSurface(.init(width: 900, height: 525, scale: 1), attached: true, showing: true)
      let first = try await waitForBinding(a, view: view, workspace: workspace)
      let second = try #require(workspace.snapshot?.sessions.first { $0.id == b }?.coreID)
      try await waitForTerminalModes(
        try #require(workspace.terminalRuntime),
        readyText: [(first, project.name), (second, cwd.lastPathComponent)])
      @MainActor func confirm(
        _ paste: TerminalPaste, _ response: NSApplication.ModalResponse, switchTo: UUID? = nil
      ) async throws {
        view.submitPaste { paste }
        try await poll { native.attachedSheet != nil && view.confirmingPaste }
        let sheet = try #require(native.attachedSheet)
        if let switchTo { main.selectSession(switchTo) }
        native.endSheet(sheet, returnCode: response)
        try await poll { !view.confirmingPaste && !view.hasPendingInput }
      }
      try await confirm(.text("cancel\nme"), .alertFirstButtonReturn)
      try await confirm(.text("wrong\u{1b}target"), .alertSecondButtonReturn, switchTo: b)
      _ = try await waitForBinding(b, view: view, workspace: workspace)
      try await confirm(.paths(["/tmp/a\nb"]), .alertSecondButtonReturn)
      view.submitPaste { .text("end") }
      try await poll { !view.hasPendingInput }
      let logs = await onUtility {
        let file = cwd.appending(path: "input-log")
        let old = URL(filePath: project.root).appending(path: "input-log")
        var after = ""
        _ = pollOnWorker {
          after = (try? String(contentsOf: file, encoding: .utf8)) ?? ""
          return after.contains("end")
        }
        return ((try? String(contentsOf: old, encoding: .utf8)) ?? "", after)
      }
      func plain(_ text: String) -> String {
        text.replacingOccurrences(of: "\u{1b}[I", with: "").replacingOccurrences(
          of: "\u{1b}[O", with: "")
      }
      #expect(plain(logs.0).isEmpty)
      #expect(plain(logs.1) == "'/tmp/a\rb'end")
    }
  }

  @Test @MainActor func rejectedWritesWarnOnlyTheBoundSessionAndNeverReplay() async throws {
    try await withWorkspaceWindow { window, workspace, project, preset, cwd in
      let (a, b) = try await createPair(
        workspace, project: project.id, preset: preset.id, cwd: cwd)
      let view = try #require(window.terminal)
      window.selectSession(a)
      view.updateSurface(.init(width: 900, height: 525, scale: 1), attached: true, showing: true)
      let first = try await waitForBinding(a, view: view, workspace: workspace)
      let runtime = try #require(workspace.terminalRuntime)
      try await waitForTerminalModes(runtime, readyText: [(first, project.name)])
      let tooMuch = String(repeating: "x", count: 8 * 1024 * 1024 + 1)
      view.insertText(tooMuch, replacementRange: NSRange(location: NSNotFound, length: 0))
      try await poll { view.sessionNotice == .inputFull && !view.hasPendingInput }
      let content = try #require(window.window.contentView)
      #expect(visibleLabels(in: content).contains(TerminalNotice.inputFull.rawValue))
      window.selectSession(b)
      let second = try await waitForBinding(b, view: view, workspace: workspace)
      try await waitForTerminalModes(runtime, readyText: [(second, cwd.lastPathComponent)])
      #expect(view.sessionNotice == nil)
      let events = try #require(workspace.terminalRuntime?.events)
      var failure = AnyoneEvent()
      failure.kind = AnyoneSummary.rawValue
      failure.input_rejected = true
      failure.id = first
      events.receive(failure)
      view.submitPaste { .text(tooMuch) }
      try await poll { view.sessionNotice == .inputFull && !view.hasPendingInput }
      failure.id = second
      events.receive(failure)
      try await poll { view.sessionNotice == .inputRejected }
      #expect(view.acceptsWrites)
      view.submitPaste { .text("delivered") }
      let logs = await onUtility {
        let file = cwd.appending(path: "input-log")
        let old = URL(filePath: project.root).appending(path: "input-log")
        var after = ""
        _ = pollOnWorker {
          after = (try? String(contentsOf: file, encoding: .utf8)) ?? ""
          return after.contains("delivered")
        }
        return ((try? String(contentsOf: old, encoding: .utf8)) ?? "", after)
      }
      #expect(!logs.0.contains("x") && !logs.0.contains("delivered"))
      #expect(logs.1.replacingOccurrences(of: "\u{1b}[I", with: "") == "delivered")
    }
  }

  @Test @MainActor func subcallOfferRespectsMarkedTextSelectionAndInterveningInput() async throws {
    _ = NSApplication.shared
    let nativeWindow = VisibleWorkspaceWindow(
      contentRect: NSRect(x: 0, y: 0, width: 1080, height: 640),
      styleMask: [.titled], backing: .buffered, defer: false)
    try await withWorkspaceWindow(nativeWindow: nativeWindow) {
      controller, workspace, project, preset, cwd in
      let (first, _) = try await createPair(
        workspace, project: project.id, preset: preset.id, cwd: cwd)
      let view = try #require(controller.terminal)
      controller.selectSession(first)
      view.updateSurface(
        TerminalSurfaceSize(width: 780, height: 560, scale: 1), attached: true, showing: true)
      let id = try await waitForBinding(first, view: view, workspace: workspace)
      try await waitForTerminalModes(
        try #require(workspace.terminalRuntime), readyText: [(id, project.name)])
      try #require(nativeWindow.makeFirstResponder(view))
      view.updateInputFocus()
      try await poll { !view.hasPendingInput && view.inputFocused }
      let send = view.sendInput
      view.sendInput = { _ in }
      @MainActor func enter(_ flags: NSEvent.ModifierFlags, code: UInt16 = 36) throws {
        for type in [NSEvent.EventType.keyDown, .keyUp] {
          let key = try key(code, "\r", modifiers: flags, type: type)
          if type == .keyDown { view.handleKeyDown(key) { _ in } } else { view.keyUp(with: key) }
        }
      }
      for flags in [NSEvent.ModifierFlags.option, .control, .shift] {
        try enter(flags)
        #expect(!view.acceptsAutomaticDetails)
      }
      try enter(.numericPad, code: 76)
      #expect(view.acceptsAutomaticDetails)
      try enter([])
      #expect(view.acceptsAutomaticDetails)
      view.sendInput = send
      var offers: [String] = []
      view.whenSafeToPresent { offers.append("interrupted") }
      view.noteInteraction()
      view.whenSafeToPresent { offers.append("typing") }
      view.setMarkedText(
        "zhong", selectedRange: .init(location: 5, length: 0), replacementRange: .init())
      view.noteInteraction(submitted: true)
      view.whenSafeToPresent { offers.append("composing") }
      #expect(view.hasMarkedText())
      #expect(!controller.canOpenDirectoryPanel)
      view.unmarkText()
      #expect(controller.canOpenDirectoryPanel)
      view.whenSafeToPresent { offers.append("idle") }
      try await poll { offers.contains("idle") }
      #expect(offers == ["idle"])
      view.selectAll(nil)
      try await poll { !view.hasPendingInput }
      let input = try #require(view.inputSession)
      let (ready, text) = await onUtility {
        (input.atLiveEdgeWithoutSelection(), try? input.selectionSnapshot().get())
      }
      #expect(text?.contains(project.name) == true)
      #expect(!ready)
      view.noteInteraction(submitted: true)
      view.whenSafeToPresent { offers.append("selected") }
      view.enqueueInput {}
      try await poll { !view.hasPendingInput }
      #expect(offers == ["idle"])
      #expect(nativeWindow.firstResponder === view)
    }
  }

  @Test @MainActor func findMovesOnlyTheBarWhenAVisibleHitIsUnderIt() async throws {
    _ = NSApplication.shared
    let native = VisibleWorkspaceWindow(
      contentRect: .init(x: 0, y: 0, width: 720, height: 440),
      styleMask: [.titled], backing: .buffered, defer: false)
    try await withWorkspaceWindow(nativeWindow: native) { main, workspace, project, preset, cwd in
      let (id, _) = try await createPair(
        workspace, project: project.id, preset: preset.id, cwd: cwd)
      main.selectSession(id)
      let terminal = try #require(main.terminal)
      let root = try #require(native.contentView)
      root.layoutSubtreeIfNeeded()
      let core = try await waitForBinding(id, view: terminal, workspace: workspace)
      let input = try #require(terminal.inputSession)
      let runtime = try #require(workspace.terminalRuntime)
      try await waitForTerminalModes(runtime, readyText: [(core, project.name)])
      let sample = "\u{1b}[2J\u{1b}[1;20H右上目标\u{1b}[10;5H下一个目标"
      await onUtility { input.send(.text(sample)) }
      try await waitForTerminalModes(runtime, readyText: [(core, "下一个目标")])
      let original = terminal.frame
      try #require(main.perform(.find))
      let bar = main.findBar
      root.layoutSubtreeIfNeeded()
      let top = bar.frame
      let editor = try #require(bar.field.currentEditor())
      bar.field.stringValue = "右上目标"
      bar.controlTextDidChange(.init(name: NSControl.textDidChangeNotification))
      try await poll { bar.count.stringValue == "1/1" && bar.atBottom }
      root.layoutSubtreeIfNeeded()
      #expect(bar.frame.maxY < top.minY && terminal.frame == original)
      #expect(native.firstResponder === editor)
      let selected = try await Task.detached { try input.selectionSnapshot().get() }.value
      #expect(selected == "右上目标")
      bar.field.stringValue = "下一个目标"
      bar.controlTextDidChange(.init(name: NSControl.textDidChangeNotification))
      try await poll { bar.count.stringValue == "1/1" && !bar.atBottom }
      root.layoutSubtreeIfNeeded()
      #expect(bar.frame == top && terminal.frame == original && native.firstResponder === editor)
      bar.dismiss(restoreFocus: true)
      #expect(native.firstResponder === terminal && !bar.atBottom)
    }
  }

  @Test @MainActor func switchingPanelsProtectsCompositionAndClosesOnlyTheTopLayer() async throws {
    _ = NSApplication.shared
    let window = VisibleWorkspaceWindow(
      contentRect: NSRect(x: 0, y: 0, width: 720, height: 440), styleMask: .titled,
      backing: .buffered, defer: false)
    try await withWorkspaceWindow(nativeWindow: window) { main, workspace, project, preset, cwd in
      let (first, _) = try await createPair(
        workspace, project: project.id, preset: preset.id, cwd: cwd)
      let terminal = try #require(main.terminal)
      main.selectSession(first)
      window.contentView?.layoutSubtreeIfNeeded()
      _ = try await waitForBinding(first, view: terminal, workspace: workspace)
      var settings: SettingsDestination?
      main.onOpenSettings = { settings = $0 }
      try #require(main.perform(.choosePreset) && main.pickingProfile)
      try #require(main.perform(.history))
      let old = try #require(main.panels.open[.history] as? WorkspaceHistoryPopover)
      let editor = try #require(window.firstResponder as? NSTextView)
      #expect(!main.pickingProfile && window.overlay?.owns(editor) == true)
      editor.setMarkedText(
        "cha", selectedRange: .init(location: 3, length: 0),
        replacementRange: .init(location: NSNotFound, length: 0))
      #expect(main.isComposing && !main.perform(.close) && !main.perform(.find))
      main.openSettings(.lastPage)
      #expect(settings == nil && main.panels.open[.history] === old)
      editor.unmarkText()
      try #require(main.perform(.find))
      #expect(main.panels.open.isEmpty && window.overlay == nil && !main.findBar.isHidden)
      old.onDismiss()
      #expect(window.firstResponder === main.findBar.field.currentEditor())
      try #require(main.perform(.history))
      #expect(main.findBar.isHidden && window.overlay != nil)
      try #require(main.perform(.close))
      #expect(window.firstResponder === terminal && window.overlay == nil)
      try #require(main.perform(.find) && main.perform(.close))
      #expect(main.findBar.isHidden && window.firstResponder === terminal)
      try #require(main.perform(.find))
      main.openSettings(.lastPage)
      #expect(settings == .lastPage && main.findBar.isHidden && window.firstResponder === terminal)
      #expect(main.selection == first && workspace.snapshot?.sessions.count == 2)
      try #require(main.perform(.history) && main.perform(.select(2)))
      #expect(window.overlay == nil && window.firstResponder === terminal)
      #expect(main.selection != first && main.panels.open.isEmpty)
    }
  }

  @Test @MainActor func terminalFindKeepsTheViewportAndConsumesItsOwnKeys() async throws {
    _ = NSApplication.shared
    let window = VisibleWorkspaceWindow(
      contentRect: NSRect(x: 0, y: 0, width: 720, height: 440),
      styleMask: [.titled], backing: .buffered, defer: false)
    try await withWorkspaceWindow(nativeWindow: window) { main, workspace, project, preset, cwd in
      let (first, second) = try await createPair(
        workspace, project: project.id, preset: preset.id, cwd: cwd)
      let terminal = try #require(main.terminal)
      main.selectSession(first)
      window.contentView?.layoutSubtreeIfNeeded()
      let core = try await waitForBinding(first, view: terminal, workspace: workspace)
      let input = try #require(terminal.inputSession)
      let runtime = try #require(workspace.terminalRuntime)
      try await waitForTerminalModes(runtime, readyText: [(core, project.name)])
      let logs = "\r\nERROR one\r\nError 二\r\n" + String(repeating: "line\r\n", count: 120) + "last"
      await onUtility { input.send(.text(logs)) }
      try await waitForTerminalModes(runtime, readyText: [(core, "last")])
      let original = terminal.frame
      let bar = main.findBar
      terminal.marked = NSAttributedString(string: "拼")
      #expect(!main.perform(.find) && bar.isHidden)
      terminal.marked = NSAttributedString()
      try #require(main.perform(.find))
      window.contentView?.layoutSubtreeIfNeeded()
      try #require(!bar.isHidden && window.firstResponder === bar.field.currentEditor())
      #expect(terminal.frame == original && bar.bounds.width == WorkspaceToolbarLayout.findWidth)
      @MainActor func findKey(_ code: UInt16, shift: Bool = false, repeated: Bool = false) throws
        -> NSEvent
      {
        try key(
          code, code == 53 ? "\u{1b}" : "\r", ignoring: "", modifiers: shift ? .shift : [],
          repeatKey: repeated, timestamp: 0, windowNumber: window.windowNumber)
      }
      bar.field.stringValue = "error"
      bar.controlTextDidChange(Notification(name: NSControl.textDidChangeNotification))
      window.sendEvent(try findKey(36))
      try await poll { bar.count.stringValue == "1/2" }
      window.sendEvent(try findKey(36))
      window.sendEvent(try findKey(36, repeated: true))
      try await poll { !terminal.hasPendingInput }
      #expect(bar.count.stringValue == "2/2")
      window.sendEvent(try findKey(76, shift: true))
      try await poll { bar.count.stringValue == "1/2" }
      window.sendEvent(try findKey(53))
      window.sendEvent(try findKey(53, repeated: true))
      try await poll { !terminal.hasPendingInput }
      #expect(bar.isHidden && window.firstResponder === terminal)
      try await waitForTerminalModes(runtime, readyText: [(core, "Error 二")])
      let thirdPath = URL(filePath: project.root).deletingLastPathComponent().appending(
        path: "another")
      try FileManager.default.createDirectory(at: thirdPath, withIntermediateDirectories: true)
      let added = try await submit(.addProject(thirdPath.path), to: workspace)
      guard case .project(let other) = added else { throw WorkspaceTestError.unexpectedOutcome }
      try #require(other != project.id)
      let outcome = try await submit(
        .createTerminal(projectID: other, cwd: thirdPath.path), to: workspace)
      guard case .session(let third) = outcome else { throw WorkspaceTestError.unexpectedOutcome }
      let secondRun = try #require(workspace.snapshot?.sessions.first { $0.id == second }?.runUS)
      let thirdRun = try #require(workspace.snapshot?.sessions.first { $0.id == third }?.runUS)
      try #require(await visit(.init(session: second, runUS: secondRun, subcall: nil), in: main))
      let bound = try await waitForBinding(second, view: terminal, workspace: workspace)
      // Only the call is synthetic. Check the real input binding before another snapshot.
      var snapshot = try #require(workspace.snapshot)
      let call = WorkspaceSnapshot.Subcall.make(session: third)
      snapshot.subcallsBySession[third] = [call]
      main.updateWorkspace(snapshot)
      #expect(main.revealNotification(.init(session: third, runUS: thirdRun, subcall: call.id)))
      #expect(main.subcallDrawer?.call.id == call.id && main.returnSession?.id == first)
      #expect(main.selection == second && terminal.inputSession?.id == bound)
      try #require(await visit(.init(session: third, runUS: thirdRun, subcall: nil), in: main))
      _ = try await waitForBinding(third, view: terminal, workspace: workspace)
      #expect(main.returnSession?.id == first)
      try await poll { !terminal.hasPendingInput }
      #expect(main.perform(.returnFromActivity))
      _ = try await waitForBinding(first, view: terminal, workspace: workspace)
      try await waitForTerminalModes(runtime, readyText: [(core, "Error 二")])
      let selection = try await Task.detached { try input.selectionSnapshot().get() }.value
      #expect(selection == "Error")
      #expect(main.perform(.bottom))
      try await poll { !terminal.hasPendingInput }
      try await waitForTerminalModes(runtime, readyText: [(core, "last")])
      #expect(await onUtility { input.atLiveEdgeWithoutSelection() })
      let received = await onUtility {
        try? String(
          contentsOf: URL(filePath: project.root).appending(path: "input-log"), encoding: .utf8)
      }
      let plain = received?.replacingOccurrences(of: "\u{1b}[I", with: "")
        .replacingOccurrences(of: "\u{1b}[O", with: "")
      #expect(plain == logs)
      main.openFind()
      #expect(bar.field.stringValue.isEmpty && bar.count.stringValue.isEmpty)
      bar.field.stringValue = "中文"
      bar.controlTextDidChange(Notification(name: NSControl.textDidChangeNotification))
      try await poll { bar.count.stringValue == "0/0" }
      await onUtility { input.send(.text("中文")) }
      try await poll { bar.count.stringValue == "0/1" }
      #expect(await onUtility { input.atLiveEdgeWithoutSelection() })
      window.sendEvent(try findKey(36))
      try await poll { bar.count.stringValue == "1/1" }
      main.selectSession(second)
      #expect(bar.isHidden && window.firstResponder === terminal)
    }
  }

  @Test @MainActor func leavingFindCancelsQueuedNavigationAndKeepsEditorRepeatsOutOfPTY()
    async throws
  {
    _ = NSApplication.shared
    let window = VisibleWorkspaceWindow(
      contentRect: NSRect(x: 0, y: 0, width: 900, height: 600),
      styleMask: [.titled], backing: .buffered, defer: false)
    try await withWorkspaceWindow(nativeWindow: window) { main, workspace, project, preset, cwd in
      let (first, second) = try await createPair(
        workspace, project: project.id, preset: preset.id, cwd: cwd)
      let terminal = try #require(main.terminal)
      main.selectSession(first)
      window.contentView?.layoutSubtreeIfNeeded()
      let core = try await waitForBinding(first, view: terminal, workspace: workspace)
      let input = try #require(terminal.inputSession)
      let runtime = try #require(workspace.terminalRuntime)
      try await waitForTerminalModes(runtime, readyText: [(core, project.name)])
      let lines = "\r\nneedle\r\n" + String(repeating: "line\r\n", count: 100) + "bottom"
      await onUtility { input.send(.text(lines)) }
      try await waitForTerminalModes(runtime, readyText: [(core, "bottom")])

      @MainActor func findKey(
        _ code: UInt16, _ text: String, _ type: NSEvent.EventType = .keyDown,
        repeatKey: Bool = false
      ) throws -> NSEvent {
        try key(code, text, type: type, repeatKey: repeatKey, windowNumber: window.windowNumber)
      }
      let bar = main.findBar
      main.openFind()
      bar.field.stringValue = "needle"
      let gate = DispatchSemaphore(value: 0)
      terminal.enqueueInput { _ = gate.wait(timeout: .now() + 3) }
      window.sendEvent(try findKey(36, "\r"))
      window.sendEvent(try findKey(36, "\r", .keyUp))
      window.sendEvent(try findKey(53, "\u{1b}"))
      gate.signal()
      try await poll { !terminal.hasPendingInput }
      #expect(bar.isHidden)
      #expect(await onUtility { input.atLiveEdgeWithoutSelection() })

      main.openFind()
      let editor = try #require(bar.field.currentEditor() as? NSTextView)
      editor.setMarkedText(
        "拼", selectedRange: NSRange(location: 1, length: 0),
        replacementRange: NSRange(location: NSNotFound, length: 0))
      try #require(bar.composing)
      #expect(!main.canOpenDirectoryPanel)
      #expect(main.pathMenu()?.item(withTitle: "在此目录新建会话…")?.isEnabled == false)
      main.openChanges(project.id)
      #expect(bar.composing)
      main.jumpToActivity()
      #expect(main.selection == first)
      window.sendEvent(try findKey(36, "\r"))
      if editor.hasMarkedText() { editor.unmarkText() }
      main.selectSession(second)
      _ = try await waitForBinding(second, view: terminal, workspace: workspace)
      try #require(window.firstResponder === terminal)
      var received: [TerminalInputEvent] = []
      terminal.sendInput = { received.append($0) }
      window.sendEvent(try findKey(36, "\r", repeatKey: true))
      window.sendEvent(try findKey(36, "\r", .keyUp))
      #expect(received.isEmpty)
      window.sendEvent(try findKey(36, "\r"))
      window.sendEvent(try findKey(36, "\r", .keyUp))
      #expect(received.count == 2)
    }
  }

  @Test @MainActor func switchingQueuesKeyReleaseAndFocusForTheCorrectSessions() async throws {
    try await withWorkspaceWindow { window, workspace, project, preset, cwd in
      let (first, second) = try await createPair(
        workspace, project: project.id, preset: preset.id, cwd: cwd)
      let view = try #require(window.terminal)
      let size = TerminalSurfaceSize(width: 900, height: 525, scale: 1)
      window.selectSession(first)
      view.updateSurface(size, attached: true, showing: true)
      let oldID = try await waitForBinding(first, view: view, workspace: workspace)
      let newID = try #require(workspace.snapshot?.sessions.first { $0.id == second }?.coreID)
      let runtime = try #require(workspace.terminalRuntime)
      let readyText = [(oldID, project.name), (newID, cwd.lastPathComponent)]
      try await waitForTerminalModes(runtime, readyText: readyText)
      view.setInputFocused(true)
      try await poll { !view.hasPendingInput }
      view.handleKeyDown(try key(0, "a", timestamp: 0)) { _ in }
      #expect(!view.hasPendingInput)

      window.selectSession(second)
      #expect(view.hasPendingInput)
      // Inject before the render queue can deliver its first callback.
      let missing = NSRange(location: NSNotFound, length: 0)
      view.handleKeyDown(try key(0, "a", repeatKey: true, timestamp: 1)) { _ in }
      view.keyUp(with: try key(0, "a", type: .keyUp))
      view.handleKeyDown(try key(11, "b", timestamp: 2)) { _ in }
      view.insertText("首键", replacementRange: missing)
      _ = try await waitForBinding(second, view: view, workspace: workspace)
      view.handleKeyDown(try key(8, "c", timestamp: 3)) { _ in }
      view.insertText("后验", replacementRange: missing)
      try await poll { !view.hasPendingInput }

      let outgoing = URL(filePath: project.root).appending(path: "input-log")
      let incoming = cwd.appending(path: "input-log")
      let received = await onUtility {
        var old = ""
        var new = ""
        _ = pollOnWorker {
          old = (try? String(contentsOf: outgoing, encoding: .utf8)) ?? ""
          new = (try? String(contentsOf: incoming, encoding: .utf8)) ?? ""
          return old.contains("\u{1b}[O") && new.contains("后验")
        }
        return (old, new)
      }
      #expect(received.0 == "\u{1b}[I\u{1b}[97u\u{1b}[97;1:3u\u{1b}[O")
      #expect(received.1 == "\u{1b}[I\u{1b}[98u首键\u{1b}[99u后验")
    }
  }

  @Test @MainActor func rapidSwitchesKeepEachCommitWithItsOriginalBinding() async throws {
    try await withWorkspaceWindow { window, workspace, project, preset, cwd in
      let (first, second) = try await createPair(
        workspace, project: project.id, preset: preset.id, cwd: cwd)
      let root = URL(filePath: project.root)
      let last = root.appending(path: "third")
      try await onUtility {
        Result {
          try FileManager.default.createDirectory(at: last, withIntermediateDirectories: false)
        }
      }.get()
      guard
        case .session(let third) = try await submit(
          .createSession(projectID: project.id, cwd: last.path, profileID: preset.id), to: workspace
        )
      else { throw WorkspaceTestError.unexpectedOutcome }
      let view = try #require(window.terminal)
      window.selectSession(first)
      view.updateSurface(.init(width: 900, height: 525, scale: 1), attached: true, showing: true)
      _ = try await waitForBinding(first, view: view, workspace: workspace)
      let sessions = try #require(workspace.snapshot?.sessions)
      let endpoints = try [first, second, third].map { uuid in
        try #require(sessions.first { $0.id == uuid }?.coreID)
      }
      let directories = [root, cwd, last]
      try await waitForTerminalModes(
        try #require(workspace.terminalRuntime),
        readyText: Array(zip(endpoints, directories.map(\.lastPathComponent))))
      view.setInputFocused(true)
      try await poll { !view.hasPendingInput }
      let missing = NSRange(location: NSNotFound, length: 0)
      view.setMarkedText(
        "pin", selectedRange: .init(location: 3, length: 0), replacementRange: missing)
      window.selectSession(second)
      #expect(window.selection == first && view.hasMarkedText())
      view.handleKeyDown(try key(36, "\r")) { _ in
        view.insertText("拼", replacementRange: missing)
      }
      var mouse = AnyoneMouseEvent(
        action: UInt32(ANYONE_MOUSE_PRESS), button: UInt32(ANYONE_MOUSE_LEFT),
        x_px: 1, y_px: 1, modifiers: 0, click_count: 1)
      view.sendMouse(mouse)
      window.selectSession(second)
      view.handleKeyDown(try key(36, "\r", repeatKey: true)) { _ in }
      view.keyUp(with: try key(36, "\r", type: .keyUp))
      mouse.action = UInt32(ANYONE_MOUSE_RELEASE)
      view.sendMouse(mouse)
      view.insertText("第二", replacementRange: missing)
      window.selectSession(third)
      view.insertText("第三", replacementRange: missing)
      _ = try await waitForBinding(third, view: view, workspace: workspace)
      try await poll { !view.hasPendingInput }
      let logs = await onUtility {
        var records = [String]()
        _ = pollOnWorker {
          records = directories.map {
            (try? String(contentsOf: $0.appending(path: "input-log"), encoding: .utf8)) ?? ""
          }
          return records[0].hasSuffix("\u{1b}[O") && records[1].hasSuffix("\u{1b}[O")
            && records[2].hasSuffix("第三")
        }
        return records
      }
      #expect(
        logs == [
          "\u{1b}[I拼\u{1b}[<0;1;1M\u{1b}[<0;1;1m\u{1b}[O", "\u{1b}[I第二\u{1b}[O", "\u{1b}[I第三",
        ])
    }
  }

  @Test @MainActor func pointerEventsWaitForTheNewSessionsQueuedFocus() async throws {
    try await withWorkspaceWindow { window, workspace, project, preset, cwd in
      let (first, second) = try await createPair(
        workspace, project: project.id, preset: preset.id, cwd: cwd)
      let view = try #require(window.terminal)
      view.removeFromSuperview()
      let size = TerminalSurfaceSize(width: 900, height: 525, scale: 1)
      window.selectSession(first)
      view.updateSurface(size, attached: true, showing: true)
      let oldID = try await waitForBinding(first, view: view, workspace: workspace)
      let newID = try #require(workspace.snapshot?.sessions.first { $0.id == second }?.coreID)
      try await waitForTerminalModes(
        try #require(workspace.terminalRuntime),
        readyText: [(oldID, project.name), (newID, cwd.lastPathComponent)])
      view.setInputFocused(true)
      try await poll { !view.hasPendingInput }

      let gate = DispatchSemaphore(value: 0)
      view.enqueueInput { _ = gate.wait(timeout: .now() + 10) }
      defer { gate.signal() }
      window.selectSession(second)
      _ = try await waitForBinding(second, view: view, workspace: workspace)
      #expect(view.hasPendingInput)
      view.sendWheel(TerminalWheel(lines: 1, x: 8, y: 16, modifiers: 0))
      view.sendMouse(
        AnyoneMouseEvent(
          action: UInt32(ANYONE_MOUSE_MOTION), button: UInt32(ANYONE_MOUSE_NONE), x_px: 20,
          y_px: 20, modifiers: 0, click_count: 0))
      gate.signal()
      try await poll { !view.hasPendingInput }

      let inputLog = cwd.appending(path: "input-log")
      let received = await onUtility {
        var text = ""
        _ = pollOnWorker {
          text = (try? String(contentsOf: inputLog, encoding: .utf8)) ?? ""
          return text.contains("\u{1b}[I") && text.contains("\u{1b}[<64;")
            && text.contains("\u{1b}[<35;")
        }
        return text
      }
      #expect(received.hasPrefix("\u{1b}[I\u{1b}[<64;"))
      #expect(received.contains("M\u{1b}[<35;"))
    }
  }
}
