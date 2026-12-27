import AppKit
import CAnyoneCore
import Foundation
import Testing

@testable import AnyOneApp

extension WorkspaceIntegrationTests {
  @Test @MainActor func aFilePreviewReturnsToItsLineAndNeverReusesChangedText() async throws {
    _ = NSApplication.shared
    let native = VisibleWorkspaceWindow(
      contentRect: NSRect(x: 0, y: 0, width: 1080, height: 700),
      styleMask: .titled, backing: .buffered, defer: false)
    try await withWorkspaceWindow(nativeWindow: native) { main, workspace, other, shell, _ in
      native.instance = .isolated(880)
      let folder = URL(filePath: other.root).deletingLastPathComponent().appending(path: "preview")
      let file = folder.appending(path: "notes.md")
      try await onUtility {
        Result {
          try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: false)
          func git(_ args: [String]) throws {
            let task = Process()
            task.executableURL = URL(filePath: "/usr/bin/git")
            task.currentDirectoryURL = folder
            task.environment = [
              "HOME": folder.path, "PATH": "/usr/bin:/bin", "GIT_CONFIG_GLOBAL": "/dev/null",
              "GIT_CONFIG_NOSYSTEM": "1",
            ]
            task.arguments = ["--no-optional-locks", "-c", "core.hooksPath=/dev/null"] + args
            try task.run()
            task.waitUntilExit()
            guard task.terminationStatus == 0 else { throw WorkspaceTestError.unexpectedOutcome }
          }
          try git(["init", "--template=", "-q", "-b", "sample"])
          try Data("input-log\n".utf8).write(to: folder.appending(path: ".gitignore"))
          try Data("original\n".utf8).write(to: file)
          try git(["add", "."])
          try git([
            "-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid", "commit", "-qm",
            "base",
          ])
          let text = (1...150).map { "原生阅读 \($0)" }.joined(separator: "\n")
          try Data(text.utf8).write(to: file)
        }
      }.get()
      guard case .project(let project) = try await submit(.addProject(folder.path), to: workspace),
        case .session(let first) = try await submit(
          .createSession(projectID: project, profileID: shell.id), to: workspace),
        case .session(let second) = try await submit(
          .createSession(projectID: other.id, profileID: shell.id), to: workspace)
      else { throw WorkspaceTestError.unexpectedOutcome }
      main.selectSession(first)
      let terminal = try #require(main.terminal)
      try await poll {
        main.selectedSession?.coreID != nil && terminal.hasUsableWorkspaceBinding
          && !terminal.hasPendingInput
      }
      main.openChanges(project)
      let list = try #require(main.panels.open[.changes] as? WorkspaceChangesPopover)
      try await poll(
        until: { !list.state.loading && !terminal.hasPendingInput }, timeout: .seconds(12))
      let row = try #require(list.state.list?.files.first)
      #expect(row.displayPath == "notes.md" && list.state.selected == row.id)
      let originalSize = terminal.bounds.size
      let space = try key(49, " ", windowNumber: native.windowNumber)
      #expect(list.state.handle(space))
      let reader = try #require(main.fileReading)
      try await poll { reader.token != 0 }
      let text = try #require(native.firstResponder as? WorkspaceFileTextView)
      #expect(reader.mode == .diff && text.string.contains("original"))
      #expect(native.fileReader === reader.view && !main.canFind)
      reader.view.onMode?(.source)
      try await poll { reader.token != 0 && reader.mode == .source }
      #expect(!text.string.contains("original") && text.string.contains("原生阅读 150"))
      reader.view.onExpand?()
      #expect(terminal.coveredByDetails && terminal.bounds.size == originalSize)
      text.keyDown(with: try key(121, "", windowNumber: native.windowNumber))
      let position = reader.view.position
      #expect(position.line > 0)
      // An unrelated edit changes the list but not this document.
      let priorToken = reader.token
      try await onUtility {
        Result { try Data("sibling".utf8).write(to: folder.appending(path: "other.md")) }
      }.get()
      _ = try await submit(.listChanges(project), to: workspace)
      try await poll { reader.token != 0 && reader.token != priorToken }
      #expect(reader.view.position == position && reader.mode == .source)
      main.selectSession(second, viaActivity: true)
      #expect(main.fileReading == nil && native.fileReader == nil && main.selection == second)
      #expect(reader.view.window == nil && !terminal.coveredByDetails)
      try await poll { main.canReturnFromActivity }
      main.returnFromActivity()
      let loading = try #require(main.fileReading)
      #expect(loading.token == 0 && main.selection == first)
      // A second interruption lands before the first return has any bytes.
      // Its only usable anchor is the last verified document and line.
      #expect(loading.point?.token == reader.token)
      #expect(loading.point?.position == position)
      main.selectSession(second, viaActivity: true)
      try await poll { main.canReturnFromActivity }
      main.returnFromActivity()
      #expect(main.fileReading?.point?.position == position)
      try await poll(until: { (main.fileReading?.token ?? 0) != 0 }, timeout: .seconds(12))
      let restored = try #require(main.fileReading)
      #expect(restored !== reader && restored.mode == .source && restored.expanded)
      #expect(restored.view.position == position)
      #expect(terminal.bounds.size == originalSize)
      main.selectSession(second, viaActivity: true)
      try await onUtility {
        Result { try Data("new version".utf8).write(to: file, options: .atomic) }
      }.get()
      try await poll { main.canReturnFromActivity }
      main.returnFromActivity()
      let pending = try #require(main.fileReading)
      try await poll(until: { main.fileReading !== pending }, timeout: .seconds(12))
      let obsolete = try #require(main.fileReading)
      try await poll { obsolete.revision == 0 }
      #expect(obsolete.token == 0 && obsolete.point == nil)
      #expect((native.firstResponder as? WorkspaceFileTextView)?.string.isEmpty == true)
      obsolete.view.onRefresh?()
      // The user can move on while a refreshed list is still queued.
      main.openHistory()
      let history = try #require(main.panels.open[.history])
      try #require(native.makeFirstResponder(nil))
      try await poll(until: { (main.fileReading?.token ?? 0) != 0 }, timeout: .seconds(12))
      #expect(main.panels.open[.history] === history)
      #expect(native.firstResponder === native)
      main.panels.close(.history)
      try await poll { main.panels.open[.history] == nil }
      let fresh = try #require(native.firstResponder as? WorkspaceFileTextView)
      #expect(main.fileReading?.expanded == true && main.fileReading?.mode == .source)
      #expect(fresh.string.contains("new version") && !fresh.string.contains("原生阅读"))
      native.sendEvent(try key(53, "\u{1b}", windowNumber: native.windowNumber))
      try await poll { main.fileReading == nil && main.panels.open[.changes] != nil }
      let back = try #require(main.panels.open[.changes] as? WorkspaceChangesPopover)
      try await poll { back.state.selected == row.id }
      #expect(main.perform(.close))
      try await poll { main.panels.open[.changes] == nil && native.firstResponder === terminal }
      #expect(main.selection == first && workspace.snapshot?.sessions.count == 2)

      // A normal manual switch has no implicit jump back into the reader.
      main.openChanges(project)
      let panel = try #require(main.panels.open[.changes] as? WorkspaceChangesPopover)
      try await poll(
        until: { !panel.state.loading && !terminal.hasPendingInput }, timeout: .seconds(12))
      let latest = try #require(panel.state.list?.files.first(where: { $0.id == row.id }))
      panel.state.preview(latest)
      let retiring = try #require(main.fileReading)
      main.selectSession(second)
      #expect(main.fileReading == nil && main.returnSession == nil)
      main.selectSession(first)
      #expect(main.fileReading == nil && native.fileReader == nil)
      main.openChanges(project)
      let reopened = try #require(main.panels.open[.changes] as? WorkspaceChangesPopover)
      try await poll { reopened.state.selected == row.id && !terminal.hasPendingInput }
      #expect(retiring.token == 0)
      reopened.state.preview(latest)
      try await poll { (main.fileReading?.token ?? 0) != 0 }
      let last = try #require(main.fileReading)
      try await onUtility {
        Result { try Data("original\n".utf8).write(to: file, options: .atomic) }
      }.get()
      last.view.onRefresh?()
      main.openHistory()
      let newer = try #require(main.panels.open[.history])
      let request = last.attempt
      try await poll(
        until: { main.fileReading !== last || last.attempt != request }, timeout: .seconds(12))
      #expect(main.panels.open[.history] === newer)
      #expect(main.panels.open[.changes] == nil)
      #expect(main.fileReading === last && last.token == 0)
      main.panels.close(.history)
      try await poll { main.panels.open[.history] == nil }
      #expect(main.perform(.close))
      #expect(main.fileReading == nil && main.panels.open[.changes] != nil)
      let remaining = try #require(main.panels.open[.changes] as? WorkspaceChangesPopover)
      try await poll(until: { !remaining.state.loading }, timeout: .seconds(12))
      #expect(remaining.state.selected == nil)
      let sibling = try #require(remaining.state.list?.files.first)
      #expect(sibling.displayPath == "other.md")
      remaining.state.preview(sibling)
      try await poll { (main.fileReading?.token ?? 0) != 0 }
      try await onUtility {
        Result { try FileManager.default.removeItem(at: folder.appending(path: "other.md")) }
      }.get()
      // A request to switch or reopen can be waiting for the core without
      // owning any panel yet. Simulate that exact gap before its completion.
      let deleting = try #require(main.fileReading)
      deleting.view.onRefresh?()
      let pendingRemoval = deleting.attempt
      let newerSelection = main.advanceSelectionRevision()
      try await poll(
        until: { main.fileReading !== deleting || deleting.attempt != pendingRemoval },
        timeout: .seconds(12))
      #expect(main.selectionRevision == newerSelection)
      #expect(main.panels.open[.changes] == nil)
      try #require(main.fileReading === deleting && deleting.point == nil)

      // A new explicit refresh after the intervening action may return to
      // the list, with no accidental retargeting of Return.
      deleting.view.onRefresh?()
      try await poll(
        until: { main.fileReading == nil && main.panels.open[.changes] != nil },
        timeout: .seconds(12))
      #expect(workspace.snapshot?.sessions.count == 2)
    }
  }
}
