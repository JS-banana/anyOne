import AppKit
import CAnyoneCore
import Darwin
import Foundation
import Testing

@testable import AnyOneApp

extension WorkspaceIntegrationTests {
  @Test(arguments: [true, false])
  @MainActor func reconnectRebindsWithEitherEventOrder(
    noticeFirst: Bool
  ) async throws {
    try await withWorkspaceWindow { window, workspace, project, preset, _ in
      let created = try await submit(
        .createSession(projectID: project.id, profileID: preset.id), to: workspace)
      guard case .session(let id) = created else { throw WorkspaceTestError.unexpectedOutcome }
      let view = try #require(window.terminal)
      view.removeFromSuperview()
      let size = TerminalSurfaceSize(width: 900, height: 525, scale: 1)
      window.selectSession(id)
      view.updateSurface(size, attached: true, showing: true)
      let oldID = try await waitForBinding(id, view: view, workspace: workspace)

      let forward = workspace.terminalEvent
      var delayedNotice: WorkspaceIO.Event?
      workspace.terminalEvent = { event in
        if case .notice(let coreID, .disconnected) = event, coreID == oldID {
          delayedNotice = event
        } else {
          forward?(event)
        }
      }
      if noticeFirst {
        forward?(.notice(oldID, .disconnected))
        #expect(view.sessionNotice == .disconnected && view.inputSession?.id == oldID)
      }

      let socket = URL(filePath: project.root).deletingLastPathComponent()
        .appending(path: "run/anyoned.sock")
      let severed = await onUtility { Self.disconnectFixtureSocket(at: socket) }
      try #require(severed)
      try await poll { delayedNotice != nil }
      try await poll {
        guard let session = window.selectedSession, let coreID = session.coreID else {
          return false
        }
        return session.lifecycle == AnyoneReady.rawValue && coreID != oldID
          && view.inputSession?.id == coreID && view.hasUsableWorkspaceBinding
      }
      let content = try #require(window.window.contentView)
      if !noticeFirst, let delayedNotice {
        forward?(delayedNotice)
      }

      let newID = try await waitForBinding(id, view: view, workspace: workspace)
      #expect(newID != oldID)
      #expect(view.hasUsableWorkspaceBinding && view.sessionNotice == nil)
      #expect(!visibleLabels(in: content).contains(TerminalNotice.disconnected.rawValue))
      try await poll { self.visibleLabels(in: content).contains("已接回原进程") }
      @MainActor func acknowledgement(_ view: NSView) -> NSButton? {
        if let button = view as? NSButton, button.title == "知道了",
          !button.isHiddenOrHasHiddenAncestor
        {
          return button
        }
        for child in view.subviews {
          if let button = acknowledgement(child) { return button }
        }
        return nil
      }
      try #require(acknowledgement(content)).performClick(nil)
      window.updateWorkspace(try #require(workspace.snapshot))
      #expect(!visibleLabels(in: content).contains("已接回原进程"))
      #expect(view.inputSession?.id == newID && view.acceptsWrites)
    }
  }

  @Test(arguments: [true, false])
  @MainActor func daemonProtocolMismatchReachesEarlyAndLateWindows(connectFirst: Bool) async throws
  {
    try await withWorkspaceWindow(connectWindow: connectFirst) {
      window, workspace, project, preset, cwd in
      _ = try await submit(
        .createSession(projectID: project.id, profileID: preset.id), to: workspace)

      let events = try #require(workspace.terminalRuntime?.events)
      var event = AnyoneEvent()
      event.kind = AnyoneDaemonVersionMismatch.rawValue
      event.id = 0
      events.receive(event)
      try await poll { workspace.daemonIncompatible }
      if !connectFirst { window.connect(workspace) }

      let content = try #require(window.window.contentView)
      let message = "守护进程版本不兼容。结束旧会话或重启机器后重试。"
      #expect(visibleLabels(in: content).contains(message))
      #expect(window.terminal?.failed == false)

      _ = try await submit(
        .createSession(projectID: project.id, cwd: cwd.path, profileID: preset.id), to: workspace)
      #expect(!workspace.daemonIncompatible)
      #expect(!visibleLabels(in: content).contains(message))
    }
  }

  // Sever only the client socket for this fixture; the daemon and PTY stay alive.
  private static func disconnectFixtureSocket(at socket: URL) -> Bool {
    let path = socket.resolvingSymlinksInPath().path
    let pid = getpid()
    let bytes = proc_pidinfo(pid, PROC_PIDLISTFDS, 0, nil, 0)
    guard bytes > 0 else { return false }
    var fds = [proc_fdinfo](
      repeating: proc_fdinfo(), count: Int(bytes) / MemoryLayout<proc_fdinfo>.stride + 16)
    let read = fds.withUnsafeMutableBytes {
      proc_pidinfo(pid, PROC_PIDLISTFDS, 0, $0.baseAddress, Int32($0.count))
    }
    guard read > 0 else { return false }
    func isFixturePeer(_ fd: Int32) -> Bool {
      var address = sockaddr_un()
      var size = socklen_t(MemoryLayout<sockaddr_un>.size)
      let result = withUnsafeMutablePointer(to: &address) {
        $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { getpeername(fd, $0, &size) }
      }
      guard result == 0, address.sun_family == sa_family_t(AF_UNIX) else { return false }
      let peer = withUnsafeBytes(of: address.sun_path) {
        String(decoding: $0.prefix { $0 != 0 }, as: UTF8.self)
      }
      return !peer.isEmpty && URL(filePath: peer).resolvingSymlinksInPath().path == path
    }
    for entry in fds.prefix(Int(read) / MemoryLayout<proc_fdinfo>.stride)
    where entry.proc_fdtype == PROX_FDTYPE_SOCKET && isFixturePeer(entry.proc_fd) {
      // Confirm the peer again after retaining the descriptor against fd reuse.
      let fd = dup(entry.proc_fd)
      guard fd >= 0 else { continue }
      defer { close(fd) }
      if isFixturePeer(fd) { return Darwin.shutdown(fd, SHUT_RDWR) == 0 }
    }
    return false
  }
}
