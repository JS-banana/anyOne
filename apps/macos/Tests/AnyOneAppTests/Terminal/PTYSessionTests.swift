import AppKit
import CAnyoneCore
import Darwin
import Dispatch
import Foundation
import Metal
import SwiftUI
import Testing
import os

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
struct PTYSessionTests {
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

  @Test func swiftSpawnsPTYAndReadsFinalScreen() async throws {
    try await Task.detached { try Self.roundTrip() }.value
  }

  @Test @MainActor func reopenedWorkspaceReceivesFirstNotificationWhilePreferencesLoad()
    async throws
  {
    try await withDaemonHome { home in
      let setup = await onUtility {
        Result {
          let (daemon, project, _) = try Self.workspaceFixtures(in: home)
          _ = try Self.makeExecutable(
            #"""
            #!/bin/sh
            IFS= read -r input
            printf '\033]777;notify;Fixture;First live message\007'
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
        try await until { reopened.snapshot?.sessions.first { $0.id == id }?.coreID != nil }
        let coreID = try #require(reopened.snapshot?.sessions.first { $0.id == id }?.coreID)
        let runtime = try #require(reopened.terminalRuntime)
        let status = Array("prompt\n".utf8).withUnsafeBufferPointer {
          anyone_session_write(runtime.raw, coreID, $0.baseAddress, $0.count)
        }
        #expect(status == AnyoneOk.rawValue)
        try await until { !received.isEmpty }
        #expect(!loaded)
        #expect(received.count == 1 && received.first?.session == id)
        #expect(received.first?.title == "会话提醒")
        #expect(received.first?.body == "终端 · 有新通知")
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

  @Test @MainActor func atlasLimitShowsErrorAndClosesTheLiveProcess() async throws {
    try await withDaemonHome { home in
      let executable = try await Task.detached { try Self.copyDaemonExecutable(into: home) }.value
      let marker = home.appendingPathComponent("pid")
      let script = #"printf 'ABCDEFGHIJKL'; printf '%s\n' "$$" > "$1"; exec /bin/sleep 30"#
      let view = TerminalView(
        argv: ["/bin/sh", "-c", script, "sh", marker.path], daemonURL: executable, home: home,
        atlasLimits: .init(initial: 36, maximum: 36))
      // Drive the same view/worker path without a window server refresh or drawable.
      view.updateSurface(
        TerminalSurfaceSize(width: 240, height: 100, scale: 1), attached: true, showing: true)
      let deadline = ContinuousClock.now + .seconds(6)
      var pid: pid_t?
      var reaped = false
      while ContinuousClock.now < deadline {
        if pid == nil {
          pid = await Task.detached { Self.readPID(marker) }.value
        }
        if let pid {
          view.requestFrame(surface: { nil })
          if view.failed && kill(pid, 0) == -1 && errno == ESRCH {
            reaped = true
            break
          }
        }
        try? await Task.sleep(for: .milliseconds(20))
      }
      // Capture the outcome before the test's cleanup calls stop itself.
      let failed = view.failed
      await withCheckedContinuation { continuation in view.stop { continuation.resume() } }
      #expect(pid != nil)
      #expect(failed && reaped)
    }
  }

  @Test @MainActor func stopCancelsStartupAndReleasesRuntimeBeforeCompletion() async throws {
    try await withDaemonHome { home in
      let executable = try await Task.detached {
        try Self.makeExecutable(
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
      let deadline = ContinuousClock.now + .seconds(4)
      var launched = false
      while ContinuousClock.now < deadline {
        if await Task.detached(operation: { Self.readPID(marker) != nil }).value {
          launched = true
          break
        }
        try? await Task.sleep(for: .milliseconds(10))
      }
      let start = ContinuousClock.now
      await withCheckedContinuation { done in
        terminal.stop {
          checkReleased()
          done.resume()
        }
      }
      #expect(launched)
      #expect(start.duration(to: .now) < .seconds(1))
    }
  }

  @MainActor private func withDaemonHome(_ run: (URL) async throws -> Void) async throws {
    let home = URL(fileURLWithPath: "/tmp").appendingPathComponent("anyone-\(UUID().uuidString)")
    let result: Result<Void, any Error>
    do {
      try await Task.detached {
        try FileManager.default.createDirectory(
          at: home, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
      }.value
      try await run(home)
      result = .success(())
    } catch {
      result = .failure(error)
    }
    await Task.detached { Self.removeDaemonHome(home) }.value
    try result.get()
  }

  @Test @MainActor func noticesShowTheExpectedLabelWithoutAWindow() async {
    for (kind, exit, message, failed) in [
      (AnyoneDaemonVersionMismatch, AnyoneNoExit, "后台有旧版本的会话在运行，结束它们后才能新建会话", true),
      (AnyoneSummary, AnyoneExitUnknown, "会话已断开", false),
      (AnyoneDetached, AnyoneNoExit, "此会话已在其他窗口打开", false),
    ] {
      let view = TerminalView(argv: ["/usr/bin/true"])
      await withCheckedContinuation { (done: CheckedContinuation<Void, Never>) in
        let events = TerminalEvents(notice: { _, notice in
          view.showNotice(notice)
          done.resume()
        })
        var event = AnyoneEvent()
        event.kind = UInt32(kind.rawValue)
        event.exit_kind = UInt32(exit.rawValue)
        events.receive(event)
      }
      #expect(view.window == nil)
      let labels = view.subviews.compactMap { ($0 as? NSTextField)?.stringValue }
      #expect(labels.contains(message))
      #expect(view.failed == failed && !view.acceptsWrites)
    }
  }

  @Test @MainActor func detachedViewDoesNotCloseTheNewOwnersSession() async throws {
    try await withDaemonHome { home in
      let executable = try await Task.detached { try Self.copyDaemonExecutable(into: home) }.value
      let marker = home.appendingPathComponent("uuid")
      let script =
        #"/bin/stty raw -echo; printf 'ready'; printf '%s' "$ANYONE_SESSION_ID" > "$1"; exec /bin/cat"#
      let view = TerminalView(
        argv: ["/bin/sh", "-c", script, "sh", marker.path], daemonURL: executable, home: home)
      view.updateSurface(
        TerminalSurfaceSize(width: 240, height: 100, scale: 1), attached: true, showing: false)
      let deadline = ContinuousClock.now + .seconds(5)
      var uuid: String?
      while ContinuousClock.now < deadline {
        if view.inputSession != nil {
          uuid = await Task.detached { try? String(contentsOf: marker, encoding: .utf8) }.value
          if uuid?.utf8.count == 36 { break }
        }
        try await Task.sleep(for: .milliseconds(10))
      }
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
      let noticeDeadline = ContinuousClock.now + .seconds(5)
      while view.acceptsWrites && ContinuousClock.now < noticeDeadline {
        try await Task.sleep(for: .milliseconds(10))
      }
      #expect(!view.acceptsWrites && !view.failed && view.inputSession != nil)
      #expect(view.window == nil)
      let labels = view.subviews.compactMap { ($0 as? NSTextField)?.stringValue }
      #expect(labels.contains("此会话已在其他窗口打开"))
      await withCheckedContinuation { continuation in view.stop { continuation.resume() } }
      let text = await Task.detached {
        TerminalInputSession(runtime: runtime, id: id).send(.text("new owner"))
        let deadline = ContinuousClock.now + .seconds(3)
        var text = ""
        while ContinuousClock.now < deadline {
          let screen = anyone_session_screen_text(runtime.raw, id)
          text = String(
            decoding: UnsafeBufferPointer(start: screen.text.ptr, count: screen.text.len),
            as: UTF8.self)
          anyone_screen_text_free(screen)
          if text.contains("readynew owner") { break }
          try? await Task.sleep(for: .milliseconds(10))
        }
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
    let screen = anyone_session_screen_text(runtime, result.id)
    defer { anyone_screen_text_free(screen) }
    try #require(screen.status == UInt32(AnyoneOk.rawValue))
    let text = String(
      decoding: UnsafeBufferPointer(start: screen.text.ptr, count: screen.text.len), as: UTF8.self
    )
    #expect(text.contains("anyOne-ok"))
    #expect(fixtureDaemonToken(in: home) != nil)
    #expect(anyone_session_close(runtime, result.id) == UInt32(AnyoneOk.rawValue))
  }

  // The expected identity and hello must describe the same executable file.
  private static func copyDaemonExecutable(into home: URL) throws -> URL {
    // Same target directory and configuration the package manifest links against.
    var package = URL(fileURLWithPath: #filePath)
    let manifest = { package.appendingPathComponent("Package.swift").path }
    while !FileManager.default.fileExists(atPath: manifest()) {
      try #require(package.path != "/")
      package.deleteLastPathComponent()
    }
    let target =
      ProcessInfo.processInfo.environment["ANYONE_RUST_TARGET"]
      .map { URL(fileURLWithPath: $0) }
      ?? package.appendingPathComponent("../../target")
    let binary = target.appendingPathComponent("release/anyoned")
    try #require(FileManager.default.isExecutableFile(atPath: binary.path))
    let executable = home.appendingPathComponent("anyoned-test")
    try FileManager.default.copyItem(at: binary, to: executable)
    return executable
  }

  // Check that the socket peer really runs this test's copy before signaling it.
  private static func fixtureDaemonToken(in home: URL) -> audit_token_t? {
    let path = home.appendingPathComponent("run/anyoned.sock").path
    let bytes = Array(path.utf8CString)
    var address = sockaddr_un()
    guard bytes.count <= MemoryLayout.size(ofValue: address.sun_path) else { return nil }
    address.sun_family = sa_family_t(AF_UNIX)
    address.sun_len = UInt8(MemoryLayout<sockaddr_un>.size)
    withUnsafeMutableBytes(of: &address.sun_path) { destination in
      bytes.withUnsafeBytes { destination.copyMemory(from: $0) }
    }
    let fd = socket(AF_UNIX, SOCK_STREAM, 0)
    guard fd >= 0 else { return nil }
    defer { close(fd) }
    let connected = withUnsafePointer(to: &address) {
      $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
        connect(fd, $0, socklen_t(MemoryLayout<sockaddr_un>.size))
      }
    }
    guard connected == 0 else { return nil }
    var pid: pid_t = 0
    var size = socklen_t(MemoryLayout<pid_t>.size)
    guard getsockopt(fd, SOL_LOCAL, LOCAL_PEERPID, &pid, &size) == 0, pid > 1 else { return nil }
    var token = audit_token_t()
    size = socklen_t(MemoryLayout<audit_token_t>.size)
    guard getsockopt(fd, SOL_LOCAL, LOCAL_PEERTOKEN, &token, &size) == 0,
      size == MemoryLayout<audit_token_t>.size, token.val.5 == UInt32(pid)
    else { return nil }
    // Darwin sys/proc_info.h defines PROC_PIDPATHINFO_MAXSIZE as 4 * MAXPATHLEN.
    let capacity = 4 * Int(MAXPATHLEN)
    var executable = [UInt8](repeating: 0, count: capacity)
    guard proc_pidpath(pid, &executable, UInt32(capacity)) > 0 else { return nil }
    let actual = String(decoding: executable.prefix { $0 != 0 }, as: UTF8.self)
    let expected = home.appendingPathComponent("anyoned-test").path
    guard let resolved = realpath(expected, nil) else { return nil }
    defer { free(resolved) }
    return actual == String(cString: resolved) ? token : nil
  }

  private static func makeExecutable(
    _ script: String, in home: URL, name: String = "start-daemon"
  ) throws -> URL {
    let wrapper = home.appendingPathComponent(name)
    try script.write(to: wrapper, atomically: false, encoding: .utf8)
    try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: wrapper.path)
    return wrapper
  }

  private static func readPID(_ path: URL) -> pid_t? {
    guard let text = try? String(contentsOf: path, encoding: .utf8),
      let pid = pid_t(text.trimmingCharacters(in: .whitespacesAndNewlines)), pid > 1
    else { return nil }
    return pid
  }

  private static func removeDaemonHome(_ home: URL) {
    if var token = fixtureDaemonToken(in: home) {
      #expect(proc_signal_with_audittoken(&token, SIGTERM) == 0)
      let pid = pid_t(token.val.5)
      let deadline = ContinuousClock.now + .seconds(5)
      while ContinuousClock.now < deadline && (kill(pid, 0) == 0 || errno != ESRCH) {
        Thread.sleep(forTimeInterval: 0.01)
      }
    }
    try? FileManager.default.removeItem(at: home)
  }
}

extension PTYSessionTests {
  @Test @MainActor func workspaceOpensAndSwitchesResidentTerminalFrames() async throws {
    try await withDaemonHome { home in
      let fixtures = await onUtility { Result { try Self.workspaceFixtures(in: home) } }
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
        try await until { initial.snapshot != nil }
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
        try await until { workspace.snapshot?.sessions.filter { $0.coreID != nil }.count == 2 }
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
        try await until {
          workspace.snapshot?.sessions.first { $0.id == first }?.visible == false
            && workspace.snapshot?.sessions.first { $0.id == second }?.visible == true
        }

        // Run the warmed switch benchmark on demand to avoid a timing assertion
        // in normal test runs on busy machines. Includes Main↔render queue hops,
        // the cached frame copy and Metal submission, not display scanout.
        if ProcessInfo.processInfo.environment["ANYONE_BENCH_SWITCH"] == "1" {
          var samples: [Double] = []
          for i in 0..<100 {
            let start = DispatchTime.now().uptimeNanoseconds
            let (uuid, id) = i.isMultiple(of: 2) ? (first, a) : (second, b)
            view.bind(to: uuid)
            _ = await view.renderIdentity()
            let deadline = ContinuousClock.now + .seconds(1)
            while view.inputSession?.id != id {
              guard ContinuousClock.now < deadline else { throw WorkspaceTestError.timeout }
              await Task.yield()
            }
            _ = try await firstPaint(view, texture: texture, requireText: false)
            samples.append(Double(DispatchTime.now().uptimeNanoseconds - start) / 1e6)
          }
          samples.sort()
          let p95 = samples[94]
          print("workspace resident switch: P95 \(p95) ms (n=\(samples.count))")
          #expect(p95 < 4)
        }
        try await verifyDrawableFailuresAfterRebinding(
          first: first, second: second, view: view, workspace: workspace, texture: texture)
        #expect(try await submit(.closeSession(second), to: workspace) == .done)
        try await until {
          workspace.snapshot?.sessions.contains { $0.id == second } == false
            && view.inputSession == nil
        }
        #expect(view.isWorkspaceFrameCovered)
        try await verifyFailedFocusClearsFrameAndInput(
          closed: second, live: first, view: view, workspace: workspace, texture: texture)
        #expect(try await submit(.closeSession(first), to: workspace) == .done)
        try await until { workspace.snapshot?.sessions.isEmpty == true }
        test = .success(())
      } catch {
        test = .failure(error)
      }
      await withCheckedContinuation { done in view.stop { done.resume() } }
      await workspace.shutdown()
      try test.get()
    }
  }

  @Test @MainActor func subcallPresetOpensFreshSessionInItsDirectoryOnlyAfterChoice() async throws {
    try await withWorkspaceWindow { window, workspace, project, preset, cwd in
      let outcome = try await submit(
        .createSession(projectID: project.id, profileID: preset.id), to: workspace)
      guard case .session(let parent) = outcome else { throw WorkspaceTestError.unexpectedOutcome }
      var snapshot = try #require(workspace.snapshot)
      let call = WorkspaceSnapshot.Subcall(
        id: 9, session: parent, pid: 42, agentKind: "claude", model: nil, effort: nil,
        cwd: cwd.path, startedAt: Date(), endedAt: nil, cpuNS: 0, stdinKind: 0,
        stdoutPath: nil, stderrPath: nil, resultPath: nil, warning: 0, warningLine: nil)
      snapshot.subcallsBySession[parent] = [call]
      window.updateWorkspace(snapshot)
      window.openSubcall(call)
      let picker = try #require(window.profilePicker(for: call))
      picker.select(preset.id)
      #expect(picker.fromSubcall)
      #expect(picker.directory == cwd.path)
      #expect(picker.canUse(preset))
      #expect(workspace.snapshot?.sessions.count == 1 && workspace.snapshot?.projects.count == 1)
      window.updateWorkspace(try #require(workspace.snapshot))
      #expect(!picker.canUse(preset))
      picker.start()
      #expect(!picker.isCurrent)
      #expect(workspace.snapshot?.sessions.count == 1)
      window.updateWorkspace(snapshot)
      window.openSubcall(call)
      let current = try #require(window.profilePicker(for: call))
      current.select(preset.id)
      try #require(current.canUse(preset))
      current.start()
      try await until { window.selectedSession?.cwd == cwd.path }
      let session = try #require(window.selectedSession)
      #expect(session.id != parent && session.profileID == preset.id)
      #expect(session.agentKind == "shell" && session.title == nil)
      #expect(workspace.snapshot?.sessions.count == 2)
      #expect(window.subcallDrawer == nil)
    }
  }

  @Test @MainActor func presetPickerValidatesAndLaunchesItsChoice() async throws {
    try await withWorkspaceWindow { window, workspace, project, preset, cwd in
      let snapshot = try #require(workspace.snapshot)
      let picker = try #require(window.profilePicker(for: project.id, cwd: cwd.path))
      picker.select(preset.id)
      #expect(!picker.fromSubcall && picker.canUse(preset))
      var destination: SettingsDestination?
      window.onOpenSettings = { destination = $0 }
      picker.onEdit()
      #expect(destination == .profiles(preset.id))
      #expect(picker.directory == cwd.path)
      #expect(workspace.snapshot?.sessions.isEmpty == true)

      window.updateWorkspace(
        WorkspaceSnapshot(
          projects: snapshot.projects, profiles: [], sessions: [], runningCount: 0,
          preventSleep: false, focused: nil, appActive: false, environmentRefresh: nil))
      let empty = try #require(window.profilePicker(for: project.id, cwd: nil))
      empty.onEdit()
      #expect(destination == .profiles(nil))

      for (projects, profiles) in [
        (snapshot.projects, snapshot.profiles.filter { $0.id != preset.id }),
        (snapshot.projects.filter { $0.id != project.id }, snapshot.profiles),
      ] {
        window.updateWorkspace(
          WorkspaceSnapshot(
            projects: projects, profiles: profiles, sessions: [], runningCount: 0,
            preventSleep: false,
            focused: nil, appActive: false, environmentRefresh: nil))
        #expect(!picker.canUse(preset))
      }

      window.updateWorkspace(snapshot)
      let shortcuts = try #require(window.workspaceMenus().first?.submenu)
      let newItem = try #require(shortcuts.item(withTitle: "新建会话"))
      shortcuts.update()
      #expect(newItem.title == "在「\(project.name)」新建会话")

      try #require(picker.canUse(preset))
      picker.start()
      picker.start()
      try await until { window.selection != nil }
      #expect(workspace.snapshot?.sessions.count == 1)
      let session = try #require(window.selectedSession)
      #expect(session.projectID == project.id)
      #expect(session.profileID == preset.id)
      #expect(session.cwd == cwd.path)
    }
  }

  @Test @MainActor func aFolderDroppedFromFinderAddsAProjectWithoutStartingASession() async throws {
    _ = NSApplication.shared
    let native = VisibleKeyWorkspaceWindow(
      contentRect: NSRect(x: 0, y: 0, width: 920, height: 610), styleMask: [.titled],
      backing: .buffered, defer: false)
    try await withWorkspaceWindow(nativeWindow: native) { window, workspace, parent, _, cwd in
      // Build from the core's canonical parent. Foundation can spell /private/tmp as /tmp.
      let expected = URL(filePath: parent.root, directoryHint: .isDirectory)
        .appending(path: cwd.lastPathComponent, directoryHint: .isDirectory).path
      window.addDroppedProject(cwd)
      try await until { window.currentProject?.root == expected }
      #expect(workspace.snapshot?.projects.count == 2)
      #expect(workspace.snapshot?.sessions.isEmpty == true)
    }
  }

  @Test @MainActor func aProjectRootAliasKeepsItsLaunchPathAndShowsProjectContext() async throws {
    try await withWorkspaceWindow { window, workspace, project, preset, cwd in
      let root = URL(filePath: project.root, directoryHint: .isDirectory)
      let alias = root.deletingLastPathComponent().appendingPathComponent("alias")
      try FileManager.default.createSymbolicLink(at: alias, withDestinationURL: root)
      window.createSession(project: project.id, cwd: alias.path, profile: preset.id)
      try await until {
        window.titleContent.directory?.path == alias.path
          && window.titleContent.directory?.isRoot == true
      }
      let source = try #require(window.selection)
      #expect(window.selectedSession?.cwd == alias.path)
      #expect(window.titleContent.directory?.label == nil)
      #expect(window.pathMenu()?.item(withTitle: "在此目录新建会话…")?.toolTip == alias.path)
      window.createSession(project: project.id, cwd: cwd.path, profile: preset.id)
      try await until { window.selectedSession?.cwd == cwd.path }
      #expect(window.titleContent.directory?.isRoot == false)
      window.selectSession(source)
      #expect(window.titleContent.directory?.isRoot == true)
      #expect(workspace.snapshot?.sessions.count == 2)
    }
  }

  @Test @MainActor func terminalButtonAndShortcutUseTheProjectOrSelectedWorkingDirectory()
    async throws
  {
    _ = NSApplication.shared
    let native = VisibleKeyWorkspaceWindow(
      contentRect: NSRect(x: 0, y: 0, width: 900, height: 600),
      styleMask: [.titled], backing: .buffered, defer: false)
    try await withWorkspaceWindow(nativeWindow: native) { window, workspace, project, preset, cwd in
      window.newTerminal(in: project.id)
      try await until { window.selection != nil }
      let atRoot = try #require(window.selectedSession)
      #expect(atRoot.cwd == project.root)
      #expect(atRoot.agentKind == "shell" && atRoot.profileID == preset.id)

      let result = try await submit(
        .createSession(projectID: project.id, cwd: cwd.path, profileID: preset.id), to: workspace)
      guard case .session(let id) = result else { throw WorkspaceTestError.unexpectedOutcome }
      window.selectSession(id)
      let shortcut = try #require(
        NSEvent.keyEvent(
          with: .keyDown, location: .zero, modifierFlags: .command, timestamp: 0,
          windowNumber: native.windowNumber, context: nil, characters: "t",
          charactersIgnoringModifiers: "t", isARepeat: false, keyCode: 17))
      #expect(native.performKeyEquivalent(with: shortcut))
      try await until { window.selection != id }
      let next = try #require(window.selectedSession)
      #expect(next.agentKind == "shell" && next.profileID == preset.id)
      #expect(next.cwd == cwd.path && next.projectID == project.id)
      #expect(workspace.snapshot?.sessions.count == 3)
    }
  }

  @Test @MainActor func terminalCreationReportsMissingPresetAndOnlyRebuildsOnConfirmation()
    async throws
  {
    try await withWorkspaceWindow { _, workspace, project, preset, cwd in
      _ = try await submit(.removeProfile(preset.id), to: workspace)
      do {
        _ = try await submit(.createTerminal(projectID: project.id, cwd: nil), to: workspace)
        Issue.record("A missing shell must not fall back to an agent")
      } catch let error as WorkspaceError {
        #expect(error == .missingTerminal)
      }
      #expect(workspace.snapshot?.sessions.isEmpty == true)
      #expect(workspace.snapshot?.profiles.contains { $0.agentKind == "shell" } == false)
      let result = try await submit(
        .createTerminal(projectID: project.id, cwd: cwd.path, rebuildIfMissing: true), to: workspace
      )
      guard case .session(let id) = result else { throw WorkspaceTestError.unexpectedOutcome }
      let session = try #require(workspace.snapshot?.sessions.first { $0.id == id })
      #expect(session.cwd == cwd.path && session.agentKind == "shell")
      let shells = try #require(workspace.snapshot?.profiles.filter { $0.agentKind == "shell" })
      #expect(shells.count == 1 && shells[0].isDefault && shells[0].id == session.profileID)
    }
  }

  @Test @MainActor func finishingCreationPreservesALaterSessionSelection() async throws {
    try await withWorkspaceWindow { window, workspace, project, preset, cwd in
      let first = try await submit(
        .createSession(projectID: project.id, profileID: preset.id), to: workspace)
      guard case .session(let selected) = first else { throw WorkspaceTestError.unexpectedOutcome }

      window.createSession(project: project.id, cwd: cwd.path, profile: preset.id)
      window.selectSession(selected)
      try await until { workspace.snapshot?.sessions.filter { $0.coreID != nil }.count == 2 }
      // The state thread sends create's completion before handling this command.
      _ = try await submit(.setAppActive(true), to: workspace)
      #expect(window.selection == selected)
      #expect(workspace.snapshot?.focused == selected)
    }
  }

  @Test(arguments: [true, false], [true, false])
  @MainActor func consecutiveCreationsRespectTheLatestSelectionIntent(
    olderCompletesFirst: Bool, userSelectsExisting: Bool
  ) async throws {
    try await withWorkspaceWindow { window, workspace, project, preset, cwd in
      let added = try await submit(.addProject(cwd.path), to: workspace)
      guard case .project(let otherProject) = added, otherProject != project.id
      else { throw WorkspaceTestError.unexpectedOutcome }

      let existing = try await submit(
        .createSession(projectID: project.id, profileID: preset.id), to: workspace)
      guard case .session(let existingID) = existing else {
        throw WorkspaceTestError.unexpectedOutcome
      }

      let finishOlder = window.trackSessionCreation(in: project.id)
      let finishNewer = window.trackSessionCreation(in: otherProject)
      if userSelectsExisting { window.selectSession(existingID) }
      let older = try await submit(
        .createSession(projectID: project.id, profileID: preset.id), to: workspace)
      let newer = try await submit(
        .createSession(projectID: otherProject, profileID: preset.id), to: workspace)
      guard case .session(let newerID) = newer else { throw WorkspaceTestError.unexpectedOutcome }

      if olderCompletesFirst {
        finishOlder(.success(older))
        #expect(window.selection == (userSelectsExisting ? existingID : nil))
        finishNewer(.success(newer))
      } else {
        finishNewer(.success(newer))
        #expect(window.selection == (userSelectsExisting ? existingID : newerID))
        finishOlder(.success(older))
      }
      #expect(window.selection == (userSelectsExisting ? existingID : newerID))
      #expect(
        window.selectedSession?.projectID == (userSelectsExisting ? project.id : otherProject))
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
      try await until { delayedNotice != nil }
      try await until {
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
      try await until { workspace.daemonIncompatible }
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

  @Test @MainActor func subcallOfferRespectsMarkedTextSelectionAndInterveningInput() async throws {
    _ = NSApplication.shared
    let nativeWindow = VisibleKeyWorkspaceWindow(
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
      try await until { !view.hasPendingInput && view.inputFocused }
      let send = view.sendInput
      view.sendInput = { _ in }
      @MainActor func enter(_ flags: NSEvent.ModifierFlags, code: UInt16 = 36) throws {
        for type in [NSEvent.EventType.keyDown, .keyUp] {
          let key = try #require(
            NSEvent.keyEvent(
              with: type, location: .zero, modifierFlags: flags, timestamp: 1,
              windowNumber: 0, context: nil, characters: "\r", charactersIgnoringModifiers: "\r",
              isARepeat: false, keyCode: code))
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
      try await until { offers.contains("idle") }
      #expect(offers == ["idle"])
      view.selectAll(nil)
      try await until { !view.hasPendingInput }
      let input = try #require(view.inputSession)
      let (ready, text) = await onUtility {
        (input.atLiveEdgeWithoutSelection(), try? input.selectionSnapshot().get())
      }
      #expect(text?.contains(project.name) == true)
      #expect(!ready)
      view.noteInteraction(submitted: true)
      view.whenSafeToPresent { offers.append("selected") }
      view.enqueueInput {}
      try await until { !view.hasPendingInput }
      #expect(offers == ["idle"])
      #expect(nativeWindow.firstResponder === view)
    }
  }

  @Test @MainActor func reopeningAtDefaultSizeResizesEvenUnselectedBackgroundPTYs() async throws {
    try await withDaemonHome { home in
      let fixtures = try await Task.detached {
        let fixture = try Self.workspaceFixtures(in: home)
        _ = try Self.makeExecutable(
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
          try await until { workspace.snapshot != nil }
          if points == 22 {
            let profile = try #require(
              workspace.snapshot?.profiles.first { $0.agentKind == "shell" })
            guard case .project(let id) = try await submit(.addProject(project.path), to: workspace)
            else { throw WorkspaceTestError.unexpectedOutcome }
            _ = try await createPair(workspace, project: id, preset: profile.id, cwd: second)
          }
          try await until { workspace.snapshot?.sessions.filter { $0.coreID != nil }.count == 2 }
          view.setFontSize(TerminalFont(points))
          view.updateSurface(surface, attached: true, showing: false)
          let match = await onUtility {
            let grid = surface.grid(TerminalFonts(scale: 1, size: .init(points)).metrics)
            let limit = ContinuousClock.now + .seconds(4)
            repeat {
              if [project, second].allSatisfy({ dir in
                let line = try? String(contentsOf: dir.appending(path: "grid"), encoding: .utf8)
                return line?.split(whereSeparator: \.isWhitespace).compactMap { UInt16($0) }
                  == [grid.rows, grid.cols]
              }) {
                return true
              }
              Thread.sleep(forTimeInterval: 0.02)
            } while ContinuousClock.now < limit
            return false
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
    let native = VisibleKeyWorkspaceWindow(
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
        let event = try #require(
          NSEvent.keyEvent(
            with: .keyDown, location: .zero, modifierFlags: shift ? [.command, .shift] : .command,
            timestamp: 1, windowNumber: native.windowNumber, context: nil, characters: text,
            charactersIgnoringModifiers: text, isARepeat: false, keyCode: code))
        try #require(native.performKeyEquivalent(with: event))
      }
      @MainActor func waitForGrids(_ points: Int, surface: TerminalSurfaceSize) async throws {
        try await until { view.fontSize.points == points }
        let measured = await onUtility {
          let metrics = TerminalFonts(scale: surface.scale, size: TerminalFont(points)).metrics
          let grid = surface.grid(metrics)
          let limit = ContinuousClock.now + .seconds(4)
          repeat {
            if [a, b].allSatisfy({ id in
              // Observe VT geometry without requesting a background render frame.
              let text = anyone_session_screen_text(runtime.raw, id)
              defer { anyone_screen_text_free(text) }
              let rows = String(
                decoding: UnsafeBufferPointer(
                  start: text.text.ptr, count: text.text.len), as: UTF8.self
              )
              .split(separator: "\n", omittingEmptySubsequences: false)
              return rows.count == Int(grid.rows)
                && rows.contains {
                  $0.utf8.count == Int(grid.cols) && $0.allSatisfy { $0 == "x" }
                }
            }) {
              return true
            }
            Thread.sleep(forTimeInterval: 0.02)
          } while ContinuousClock.now < limit
          return false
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
      try await until { view.fontSize == .standard }
      view.updateSurface(retina, attached: true, showing: true)
      _ = try await waitForBinding(two, view: view, workspace: workspace)
      try await waitForGrids(14, surface: retina)
      #expect(!main.validateMenuItem(reset))
      #expect(main.selection == two && view.inputSession?.id == b)
      #expect(workspace.snapshot?.sessions.first(where: { $0.id == one })?.coreID == a)
      #expect(await view.renderIdentity()?.0 == initialRenderer.0)
    }
  }

  @Test @MainActor func fullWidthDetailsPauseFramesWithoutDetachingTheLivePTY() async throws {
    _ = NSApplication.shared
    let native = VisibleKeyWorkspaceWindow(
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
      try await until { workspace.snapshot?.sessions.first?.visible == true }
      let original = terminal.frame
      let call = WorkspaceSnapshot.Subcall(
        id: 1, session: id, pid: 42, agentKind: "pi", model: nil, effort: nil,
        cwd: cwd.path, startedAt: Date(), endedAt: nil, cpuNS: 0, stdinKind: 0,
        stdoutPath: nil, stderrPath: "/tmp/output", resultPath: nil, warning: 0, warningLine: nil)
      let drawer = WorkspaceSubcallDrawer(call: call, now: Date())
      pane.showDrawer(drawer)
      drawer.focus()
      try #require(drawer.frame == original)
      try await until { workspace.snapshot?.sessions.first?.visible == false }
      #expect(terminal.inputSession?.id == core && terminal.frame == original)
      terminal.wake(force: true)
      let hidden = await draw(terminal) { nil }
      #expect(hidden == nil)

      native.setContentSize(NSSize(width: 1100, height: 600))
      native.contentView?.layoutSubtreeIfNeeded()
      try await until { workspace.snapshot?.sessions.first?.visible == true }
      #expect(drawer.frame.width < terminal.frame.width && terminal.inputSession?.id == core)
      native.setContentSize(NSSize(width: 720, height: 440))
      native.contentView?.layoutSubtreeIfNeeded()
      try await until { workspace.snapshot?.sessions.first?.visible == false }
      // The fixture echoes bytes with tee. Move the cursor off the first line
      // so a previously painted frame cannot satisfy the check after reveal.
      let input = try #require(terminal.inputSession)
      await onUtility { input.send(.text("\r\n\r\nrevealed")) }
      pane.showDrawer(nil)
      try await until { workspace.snapshot?.sessions.first?.visible == true }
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
      let deadline = ContinuousClock.now + .seconds(5)
      repeat {
        if let cell = terminal.cursor?.cellFromTop, cell.minY >= 2 * cell.height, cell.minX > 8 {
          return
        }
        _ = await draw(terminal) { TerminalRenderer.Surface(texture: target.value) }
        try await Task.sleep(for: .milliseconds(1))
      } while ContinuousClock.now < deadline
      Issue.record("The revealed PTY did not paint its new cursor position")
    }
  }

  @Test @MainActor func terminalFindKeepsTheViewportAndConsumesItsOwnKeys() async throws {
    _ = NSApplication.shared
    let window = VisibleKeyWorkspaceWindow(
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
      #expect(terminal.frame == original && bar.bounds.width == WorkspaceToolbarLayout.quotaWidth)
      @MainActor func key(_ code: UInt16, shift: Bool = false, repeated: Bool = false) throws
        -> NSEvent
      {
        try #require(
          NSEvent.keyEvent(
            with: .keyDown, location: .zero, modifierFlags: shift ? .shift : [], timestamp: 0,
            windowNumber: window.windowNumber, context: nil,
            characters: code == 53 ? "\u{1b}" : "\r",
            charactersIgnoringModifiers: "", isARepeat: repeated, keyCode: code))
      }
      bar.field.stringValue = "error"
      bar.controlTextDidChange(Notification(name: NSControl.textDidChangeNotification))
      window.sendEvent(try key(36))
      try await until { bar.count.stringValue == "1/2" }
      window.sendEvent(try key(36))
      window.sendEvent(try key(36, repeated: true))
      try await until { !terminal.hasPendingInput }
      #expect(bar.count.stringValue == "2/2")
      window.sendEvent(try key(76, shift: true))
      try await until { bar.count.stringValue == "1/2" }
      window.sendEvent(try key(53))
      window.sendEvent(try key(53, repeated: true))
      try await until { !terminal.hasPendingInput }
      #expect(bar.isHidden && window.firstResponder === terminal)
      try await waitForTerminalModes(runtime, readyText: [(core, "Error 二")])
      main.revealNotification(.init(session: second, subcall: nil))
      _ = try await waitForBinding(second, view: terminal, workspace: workspace)
      try await until { !terminal.hasPendingInput }
      #expect(main.perform(.returnFromActivity))
      _ = try await waitForBinding(first, view: terminal, workspace: workspace)
      try await waitForTerminalModes(runtime, readyText: [(core, "Error 二")])
      let selection = try await Task.detached { try input.selectionSnapshot().get() }.value
      #expect(selection == "Error")
      #expect(main.perform(.bottom))
      try await until { !terminal.hasPendingInput }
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
      try await until { bar.count.stringValue == "0/0" }
      await onUtility { input.send(.text("中文")) }
      try await until { bar.count.stringValue == "0/1" }
      #expect(await onUtility { input.atLiveEdgeWithoutSelection() })
      window.sendEvent(try key(36))
      try await until { bar.count.stringValue == "1/1" }
      main.selectSession(second)
      #expect(bar.isHidden && window.firstResponder === terminal)
    }
  }

  @Test @MainActor func leavingFindCancelsQueuedNavigationAndKeepsEditorRepeatsOutOfPTY()
    async throws
  {
    _ = NSApplication.shared
    let window = VisibleKeyWorkspaceWindow(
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

      @MainActor func key(
        _ code: UInt16, _ text: String, _ type: NSEvent.EventType = .keyDown,
        repeatKey: Bool = false
      ) throws -> NSEvent {
        try #require(
          NSEvent.keyEvent(
            with: type, location: .zero, modifierFlags: [], timestamp: 1,
            windowNumber: window.windowNumber, context: nil, characters: text,
            charactersIgnoringModifiers: text, isARepeat: repeatKey, keyCode: code))
      }
      let bar = main.findBar
      main.openFind()
      bar.field.stringValue = "needle"
      let gate = DispatchSemaphore(value: 0)
      terminal.enqueueInput { _ = gate.wait(timeout: .now() + 3) }
      window.sendEvent(try key(36, "\r"))
      window.sendEvent(try key(36, "\r", .keyUp))
      window.sendEvent(try key(53, "\u{1b}"))
      gate.signal()
      try await until { !terminal.hasPendingInput }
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
      window.sendEvent(try key(36, "\r"))
      if editor.hasMarkedText() { editor.unmarkText() }
      main.selectSession(second)
      _ = try await waitForBinding(second, view: terminal, workspace: workspace)
      try #require(window.firstResponder === terminal)
      var received: [TerminalInputEvent] = []
      terminal.sendInput = { received.append($0) }
      window.sendEvent(try key(36, "\r", repeatKey: true))
      window.sendEvent(try key(36, "\r", .keyUp))
      #expect(received.isEmpty)
      window.sendEvent(try key(36, "\r"))
      window.sendEvent(try key(36, "\r", .keyUp))
      #expect(received.count == 2)
    }
  }

  // Keep the private panel owners private. Only this test needs to retain an old
  // delegate to deliver its dismissal after another panel has taken its place.
  @MainActor private func panel<T: AnyObject>(_ type: T.Type, in owner: AnyObject) -> T? {
    Mirror(reflecting: owner).children.compactMap { $0.value as? T }.first
  }

  @Test @MainActor func panelReentryDismissalAndFocus() async throws {
    _ = NSApplication.shared
    let native = VisibleKeyWorkspaceWindow(
      contentRect: NSRect(x: 0, y: 0, width: 900, height: 600),
      styleMask: .titled, backing: .buffered, defer: false)
    try await withWorkspaceWindow(nativeWindow: native) { main, workspace, project, _, _ in
      let terminal = try #require(main.terminal)
      let view = try #require(native.contentView)
      var git = project
      git.git = .init(state: AnyoneGitReady.rawValue, branch: "main", changedFiles: 1)
      let session = WorkspaceSnapshot.Session(
        id: UUID(), projectID: git.id, cwd: git.root, agentKind: "claude", profileID: nil,
        model: nil, effort: nil, optionAsAlt: 0, title: nil, lifecycle: AnyoneRunning.rawValue,
        unread: false, coreID: nil, exitCode: nil, exitSignal: nil, lastError: nil,
        visible: true, displaced: false, createdAt: .distantPast, lastActiveAt: .distantPast)
      let snapshot = WorkspaceSnapshot(
        projects: [git], profiles: [], sessions: [session], runningCount: 1, preventSleep: false,
        focused: session.id, appActive: true, environmentRefresh: nil)
      main.showSnapshot(snapshot, selected: session.id, collapsed: [], now: Date(), preview: nil)
      view.layoutSubtreeIfNeeded()
      try #require(native.makeFirstResponder(terminal))
      let escape = try #require(
        NSEvent.keyEvent(
          with: .keyDown, location: .zero, modifierFlags: [], timestamp: 0,
          windowNumber: native.windowNumber, context: nil, characters: "\u{1b}",
          charactersIgnoringModifiers: "\u{1b}", isARepeat: false, keyCode: 53))

      let sidebar = try #require(panel(NSHostingController<WorkspaceSidebar>.self, in: main))
      sidebar.rootView.openActivity()
      try #require(panel(WorkspaceActivityPopover.self, in: main) != nil)
      sidebar.rootView.openActivity()
      #expect(panel(WorkspaceActivityPopover.self, in: main) == nil)
      main.showCompanion()
      try #require(panel(CompanionPopover.self, in: main) != nil)
      main.showCompanion()
      #expect(panel(CompanionPopover.self, in: main) == nil)
      main.showCompanion()
      #expect(native.handlePopoverKey?(escape) == true)
      #expect(panel(CompanionPopover.self, in: main) == nil)

      main.openHistory()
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
      main.updateWorkspace(try #require(workspace.snapshot))
      // The project still exists at the same root, even if its Git state changes.
      #expect(panel(WorkspaceChangesPopover.self, in: main) != nil)
      main.updateWorkspace(
        .init(
          projects: [], profiles: [], sessions: [], runningCount: 0,
          preventSleep: false, focused: nil, appActive: true, environmentRefresh: nil))
      #expect(panel(WorkspaceChangesPopover.self, in: main) == nil)

      main.toggleShortcutGuide()
      let guide = try #require(panel(WorkspaceShortcutPopover.self, in: main))
      let popover = try #require(panel(NSPopover.self, in: guide))
      popover.animates = false
      main.toggleShortcutGuide()
      #expect(panel(WorkspaceShortcutPopover.self, in: main) == nil)

      let anchor = NSRect(x: 25, y: 25, width: 12, height: 12)
      @MainActor func picker() -> LaunchPickerState {
        LaunchPickerState(profiles: [], preferred: nil, directory: git.root, fromSubcall: false)
      }
      main.showPicker(picker(), at: anchor, in: view, edge: .maxX)
      let original = try #require(panel(LaunchPopover.self, in: main))
      panel(NSPopover.self, in: original)?.animates = false
      let next = picker()
      main.showPicker(next, at: anchor, in: view, edge: .maxX)
      original.onDismiss()
      let current = try #require(panel(LaunchPopover.self, in: main))
      #expect(current.state === next)
      panel(NSPopover.self, in: current)?.animates = false
      main.closePicker()
      #expect(!main.pickingProfile)
    }
  }

  @Test @MainActor func escapeAndNumberedShortcutsFollowTheFocusedView() async throws {
    _ = NSApplication.shared
    let nativeWindow = VisibleKeyWorkspaceWindow(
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
      let call = WorkspaceSnapshot.Subcall(
        id: 1, session: first, pid: 42, agentKind: "codex", model: "sol", effort: nil,
        cwd: cwd.path, startedAt: Date(), endedAt: nil, cpuNS: 0, stdinKind: 0,
        stdoutPath: nil, stderrPath: "/tmp/sample", resultPath: nil, warning: 0, warningLine: nil)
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
        let event = try #require(
          NSEvent.keyEvent(
            with: .keyDown, location: .zero, modifierFlags: .command, timestamp: 0,
            windowNumber: window.windowNumber, context: nil, characters: number,
            charactersIgnoringModifiers: number, isARepeat: false, keyCode: keyCode))
        try #require(window.performKeyEquivalent(with: event))
      }
      let escape = try #require(
        NSEvent.keyEvent(
          with: .keyDown, location: .zero, modifierFlags: [], timestamp: 0,
          windowNumber: window.windowNumber, context: nil, characters: "\u{1b}",
          charactersIgnoringModifiers: "\u{1b}", isARepeat: false, keyCode: 53))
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
        profiles: [preset], preferred: preset.agentKind, directory: cwd.path, fromSubcall: true)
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

  @Test @MainActor func endedAgentDefaultsToContinuationAndKeepsTheOriginalDirectory() async throws
  {
    let fixture = #"""
      #!/bin/sh
      if [ -f "$HOME/first" ]; then
        printf 'retained main screen\n'
        exit 7
      fi
      : > "$HOME/first"
      printf '\033[?1049hwork\033[?1049l'
      """#
    _ = NSApplication.shared
    let native = VisibleKeyWorkspaceWindow(
      contentRect: NSRect(x: 0, y: 0, width: 900, height: 600),
      styleMask: [.titled], backing: .buffered, defer: false)
    try await withWorkspaceWindow(claude: fixture, nativeWindow: native) {
      main, workspace, project, _, cwd in
      let agent = try #require(workspace.snapshot?.profiles.first { $0.agentKind == "claude" })
      let created = try await submit(
        .createSession(projectID: project.id, cwd: cwd.path, profileID: agent.id), to: workspace)
      guard case .session(let id) = created else { throw WorkspaceTestError.unexpectedOutcome }
      main.selectSession(id)
      try await until { main.agentEnd?.showsPage == true }
      let first = try #require(main.agentEnd)
      let toolbar = try #require(
        native.contentView?.subviews.flatMap(\.subviews)
          .compactMap { $0 as? NSHostingView<WorkspaceTitleBar> }.first)
      #expect(!toolbar.rootView.hasTerminal && !main.canFind)
      #expect(first.reason.contains("退出码 0"))
      #expect(main.terminal?.isHidden == true)
      let enter = try #require(
        NSEvent.keyEvent(
          with: .keyDown, location: .zero, modifierFlags: [],
          timestamp: 0, windowNumber: native.windowNumber, context: nil,
          characters: "\r", charactersIgnoringModifiers: "\r", isARepeat: false, keyCode: 36))
      let escape = try #require(
        NSEvent.keyEvent(
          with: .keyDown, location: .zero, modifierFlags: [], timestamp: 0,
          windowNumber: native.windowNumber, context: nil, characters: "\u{1b}",
          charactersIgnoringModifiers: "\u{1b}", isARepeat: false, keyCode: 53))
      main.toggleQuotas()
      #expect(native.handlePopoverKey?(enter) == false)
      #expect(native.handlePopoverKey?(escape) == true)
      #expect(native.handlePopoverKey?(escape) == false)
      let repeated = try #require(
        NSEvent.keyEvent(
          with: .keyDown, location: .zero, modifierFlags: [], timestamp: 0,
          windowNumber: native.windowNumber, context: nil, characters: "\r",
          charactersIgnoringModifiers: "\r", isARepeat: true, keyCode: 36))
      #expect(native.handlePopoverKey?(repeated) == false)
      #expect(main.pendingContinuations.isEmpty)
      #expect(main.agentEnd?.run == first.run)
      native.sendEvent(enter)
      try await until { main.agentEnd?.reason == "退出码 7" }
      let second = try #require(main.agentEnd)
      #expect(!second.showsPage && second.run != first.run)
      #expect(main.selectedSession?.id == id && main.selectedSession?.cwd == cwd.path)
      #expect(main.terminal?.isHidden == false)
      let terminal = try #require(main.terminal)
      _ = try await waitForBinding(id, view: terminal, workspace: workspace)
      #expect(!terminal.acceptsWrites)
      #expect(toolbar.rootView.hasTerminal && main.canFind)
      let board = NSPasteboard.withUniqueName()
      defer { board.releaseGlobally() }
      let name = board.name.rawValue
      terminal.selectAll(nil)
      terminal.copySelection(to: { NSPasteboard(name: .init(name)) })
      try await until { board.string(forType: .string)?.contains("retained main screen") == true }
      #expect(main.agentEnd == second)
      main.performEndAction(.archive, for: first.run)
      main.performEndAction(.terminal, for: second.run)
      try await until { main.selectedSession?.agentKind == "shell" }
      #expect(main.selectedSession?.cwd == cwd.path && main.agentEnd == nil)
      main.selectSession(id)
      #expect(main.agentEnd == second)
      #expect(main.perform(.close))
      try await until { main.canReopenLatest && main.selection == nil }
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
      try await until { workspace.snapshot?.hasArchivedSessions == true }
      _ = try await submit(.reopenSession(id), to: workspace)
      try await until { main.snapshotValue?.sessions.first?.lifecycle == AnyoneDormant.rawValue }

      // Only the UI has the earlier list. The real state thread sees a dormant row.
      main.updateWorkspace(
        .init(
          projects: [project], profiles: [preset], sessions: [old], runningCount: 0,
          preventSleep: false, focused: nil, appActive: true, environmentRefresh: nil))
      main.jumpToActivity(.working)
      try await until { workspace.snapshot?.focused == id }
      _ = try await submit(.setAppActive(true), to: workspace)
      #expect(main.selection == id && main.selectedSession?.lifecycle == AnyoneDormant.rawValue)
      #expect(main.selectedSession?.coreID == nil)
      main.recoverSelectedSession(nil)
      try await until { main.selectedSession?.coreID != nil }
      #expect(main.selectedSession?.coreID != old.coreID)
    }
  }

  @Test @MainActor func reopenLatestShortcutIsEnabledOnlyWithHistoryAndFocusesTheSession()
    async throws
  {
    _ = NSApplication.shared
    let nativeWindow = VisibleKeyWorkspaceWindow(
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
      try await until { main.validateMenuItem(reopen) }
      let key = try #require(
        NSEvent.keyEvent(
          with: .keyDown, location: .zero, modifierFlags: [.command, .shift], timestamp: 0,
          windowNumber: nativeWindow.windowNumber, context: nil,
          characters: "T", charactersIgnoringModifiers: "T", isARepeat: false, keyCode: 17))
      #expect(nativeWindow.performKeyEquivalent(with: key))
      try await until { main.selection == id && workspace.snapshot?.focused == id }
      try await until {
        workspace.snapshot?.sessions.contains {
          $0.id == id && $0.coreID != nil && $0.coreID != previous
        }
          == true
      }
      #expect(!main.validateMenuItem(reopen))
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
      try await until { !view.hasPendingInput }
      let key = try #require(
        NSEvent.keyEvent(
          with: .keyDown, location: .zero, modifierFlags: [], timestamp: 0,
          windowNumber: 0, context: nil, characters: "a", charactersIgnoringModifiers: "a",
          isARepeat: false, keyCode: 0))
      view.handleKeyDown(key) { _ in }
      #expect(!view.hasPendingInput)

      window.selectSession(second)
      #expect(view.hasPendingInput)
      _ = try await waitForBinding(second, view: view, workspace: workspace)
      try await until { !view.hasPendingInput }

      let outgoing = URL(filePath: project.root).appending(path: "input-log")
      let incoming = cwd.appending(path: "input-log")
      let received = await onUtility {
        let deadline = ContinuousClock.now + .seconds(3)
        var old = ""
        var new = ""
        repeat {
          old = (try? String(contentsOf: outgoing, encoding: .utf8)) ?? ""
          new = (try? String(contentsOf: incoming, encoding: .utf8)) ?? ""
          if old.contains("\u{1b}[O"), new.contains("\u{1b}[I") { break }
          Thread.sleep(forTimeInterval: 0.005)
        } while ContinuousClock.now < deadline
        return (old, new)
      }
      #expect(received.0 == "\u{1b}[I\u{1b}[97u\u{1b}[97;1:3u\u{1b}[O")
      #expect(received.1 == "\u{1b}[I")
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
      try await until { !view.hasPendingInput }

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
      try await until { !view.hasPendingInput }

      let inputLog = cwd.appending(path: "input-log")
      let received = await onUtility {
        let deadline = ContinuousClock.now + .seconds(3)
        var text = ""
        repeat {
          text = (try? String(contentsOf: inputLog, encoding: .utf8)) ?? ""
          if text.contains("\u{1b}[I"), text.contains("\u{1b}[<64;"), text.contains("\u{1b}[<35;") {
            break
          }
          Thread.sleep(forTimeInterval: 0.005)
        } while ContinuousClock.now < deadline
        return text
      }
      #expect(received.hasPrefix("\u{1b}[I\u{1b}[<64;"))
      #expect(received.contains("M\u{1b}[<35;"))
    }
  }

  @MainActor private func waitForTerminalModes(
    _ runtime: TerminalRuntime, readyText: [(UInt64, String)]
  ) async throws {
    let ready = await onUtility {
      let deadline = ContinuousClock.now + .seconds(3)
      repeat {
        let ready = readyText.allSatisfy { id, marker in
          let result = anyone_session_screen_text(runtime.raw, id)
          defer { anyone_screen_text_free(result) }
          let bytes = UnsafeBufferPointer(start: result.text.ptr, count: result.text.len)
          return String(decoding: bytes, as: UTF8.self).contains(marker)
        }
        if ready { return true }
        Thread.sleep(forTimeInterval: 0.005)
      } while ContinuousClock.now < deadline
      return false
    }
    try #require(ready)
  }

  @MainActor private func visibleLabels(in view: NSView) -> [String] {
    guard !view.isHiddenOrHasHiddenAncestor else { return [] }
    if let field = view as? NSTextField { return [field.stringValue] }
    return view.subviews.flatMap { visibleLabels(in: $0) }
  }

  @MainActor private func createPair(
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

  private static func workspaceFixtures(in home: URL, claude: String? = nil) throws -> (
    URL, URL, URL
  ) {
    let daemon = try Self.copyDaemonExecutable(into: home)
    let shell = try Self.makeExecutable(
      #"""
      #!/bin/sh
      /bin/stty raw -echo
      printf '\033[?1004;1003;1006h\033[>10u%s' "${PWD##*/}"
      exec /usr/bin/tee "$PWD/input-log"
      """#, in: home, name: "fake-shell")
    if let claude { _ = try makeExecutable(claude, in: home, name: "claude") }
    let variables = [
      ["PATH", home.path + ":/usr/bin:/bin"], ["HOME", home.path], ["SHELL", shell.path],
      ["GIT_CONFIG_GLOBAL", "/dev/null"], ["GIT_CONFIG_NOSYSTEM", "1"],
    ]
    // Match env.rs's Vec<(OsString, OsString)> cache representation.
    let cache = try JSONSerialization.data(withJSONObject: [
      "mode": "-lc", "variables": variables.map { $0.map { ["Unix": Array($0.utf8)] } },
    ])
    try #require(
      FileManager.default.createFile(
        atPath: home.appendingPathComponent("env-cache.json").path, contents: cache,
        attributes: [.posixPermissions: 0o600]))
    let project = home.appendingPathComponent("项目")
    let secondCWD = project.appendingPathComponent("second-directory")
    try FileManager.default.createDirectory(at: secondCWD, withIntermediateDirectories: true)
    return (daemon, project, secondCWD)
  }

  @MainActor private func withWorkspaceWindow(
    connectWindow: Bool = true,
    claude: String? = nil,
    nativeWindow: WorkspaceWindow? = nil,
    _ run: (
      MainWindow, WorkspaceRuntime, WorkspaceSnapshot.Project, WorkspaceSnapshot.Profile, URL
    ) async throws -> Void
  ) async throws {
    try await withDaemonHome { home in
      let fixtures = await onUtility {
        Result { try Self.workspaceFixtures(in: home, claude: claude) }
      }
      let (daemon, directory, cwd) = try fixtures.get()
      let workspace = try await WorkspaceRuntime.open(
        home: home, daemonURL: daemon, refreshEnvironment: false)
      _ = NSApplication.shared
      let window = MainWindow(size: NSSize(width: 900, height: 600), nativeWindow: nativeWindow)
      if connectWindow { window.connect(workspace) }
      let result: Result<Void, any Error>
      do {
        let added = try await submit(.addProject(directory.path), to: workspace)
        guard case .project(let id) = added else { throw WorkspaceTestError.unexpectedOutcome }
        let project = try #require(workspace.snapshot?.projects.first { $0.id == id })
        let profile = try #require(workspace.snapshot?.profiles.first { $0.agentKind == "shell" })
        try await run(window, workspace, project, profile, cwd)
        result = .success(())
      } catch {
        result = .failure(error)
      }
      await window.stop()
      await workspace.shutdown()
      window.window.close()
      try result.get()
    }
  }

  // SwiftPM runs with activation prohibited. Simulate a visible key window while using
  // the real responder chain and shortcut handlers without ordering it onto the desktop.
  private final class VisibleKeyWorkspaceWindow: WorkspaceWindow {
    override var isKeyWindow: Bool { true }
    override var isVisible: Bool { true }
    override var occlusionState: NSWindow.OcclusionState { .visible }
  }

  @MainActor private func verifyDrawableFailuresAfterRebinding(
    first: UUID, second: UUID, view: TerminalView, workspace: WorkspaceRuntime,
    texture: any MTLTexture
  ) async throws {
    view.bind(to: first)
    #expect(view.isWorkspaceFrameCovered)
    _ = try await waitForBinding(first, view: view, workspace: workspace)
    try await until {
      workspace.snapshot?.sessions.first { $0.id == first }?.visible == true
    }
    let firstAttempt = await draw(view, surface: { nil })
    guard case .noSurface = firstAttempt else { throw WorkspaceTestError.unexpectedOutcome }
    // Drive the display tick only after the retry timer asks for one.
    try await until { view.wantsFrame }
    let retry = await draw(view, surface: { nil })
    guard case .noSurface = retry else { throw WorkspaceTestError.unexpectedOutcome }
    try await Task.sleep(for: .milliseconds(150))
    #expect(!view.wantsFrame && view.isWorkspaceFrameCovered)

    view.bind(to: second)
    #expect(view.isWorkspaceFrameCovered)
    _ = try await waitForBinding(second, view: view, workspace: workspace)
    let offscreen = OffscreenTexture(value: texture)
    let presented = OSAllocatedUnfairLock(initialState: Optional<Bool>.none)
    let submission = await draw(view) {
      TerminalRenderer.Surface(texture: offscreen.value) { command in
        // Simulate WindowServer skipping scanout after a Metal submission.
        command.addCompletedHandler { _ in presented.withLock { $0 = false } }
      }
    }
    guard case .submitted = submission else { throw WorkspaceTestError.unexpectedOutcome }
    #expect(!view.isWorkspaceFrameCovered)
    let probe = await draw(view, surface: { nil })
    guard case .idle(blinking: false) = probe else { throw WorkspaceTestError.unexpectedOutcome }
    try await until { presented.withLock { $0 } == false }
    try await Task.sleep(for: .milliseconds(150))
    #expect(!view.wantsFrame && !view.isWorkspaceFrameCovered)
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
    try await until { !failures.isEmpty }
    #expect(failures.count == 1 && failures.first?.0 == closed)
    #expect(failures.first?.1.status == UInt32(AnyoneWorkspaceNotFound.rawValue))
    let labels = view.subviews.compactMap { ($0 as? NSTextField)?.stringValue }
    #expect(labels.contains("会话不存在或已关闭"))
    #expect(view.isWorkspaceFrameCovered && view.inputSession == nil && !view.acceptsWrites)

    let runtime = try #require(workspace.terminalRuntime)
    let screen = await onUtility {
      let marker = "after-failed-focus"
      TerminalInputSession(runtime: runtime, id: id).send(.text(marker))
      let deadline = ContinuousClock.now + .seconds(3)
      repeat {
        let result = anyone_session_screen_text(runtime.raw, id)
        let text = String(
          decoding: UnsafeBufferPointer(start: result.text.ptr, count: result.text.len),
          as: UTF8.self)
        anyone_screen_text_free(result)
        if text.contains(marker) { return text }
        Thread.sleep(forTimeInterval: 0.01)
      } while ContinuousClock.now < deadline
      return ""
    }
    #expect(screen.contains("after-failed-focus") && !screen.contains("must-not-reach-old-pty"))
  }

  @MainActor private func submit(
    _ command: WorkspaceRuntime.Command, to workspace: WorkspaceRuntime
  )
    async throws -> WorkspaceOutcome
  {
    let result = await withCheckedContinuation { done in
      workspace.submit(command) { done.resume(returning: $0) }
    }
    return try result.get()
  }

  @MainActor private func until(_ check: () -> Bool) async throws {
    let deadline = ContinuousClock.now + .seconds(5)
    while !check() {
      guard ContinuousClock.now < deadline else { throw WorkspaceTestError.timeout }
      try await Task.sleep(for: .milliseconds(5))
    }
  }

  @MainActor private func waitForBinding(
    _ uuid: UUID, view: TerminalView, workspace: WorkspaceRuntime
  )
    async throws -> UInt64
  {
    try await until {
      guard let id = workspace.snapshot?.sessions.first(where: { $0.id == uuid })?.coreID
      else { return false }
      return view.inputSession?.id == id
    }
    return try #require(view.inputSession?.id)
  }

  @MainActor private func firstPaint(
    _ view: TerminalView, texture: any MTLTexture, requireText: Bool
  )
    async throws -> TerminalCursorGeometry
  {
    let deadline = ContinuousClock.now + .seconds(5)
    let offscreen = OffscreenTexture(value: texture)
    repeat {
      let result = await draw(view) {
        TerminalRenderer.Surface(texture: offscreen.value)
      }
      if case .submitted(let cursor) = result, !requireText || cursor.cellFromTop.minX > 8 {
        return cursor
      }
      try await Task.sleep(for: .milliseconds(1))
    } while ContinuousClock.now < deadline
    throw WorkspaceTestError.timeout
  }

  @MainActor private func draw(
    _ view: TerminalView, surface: @escaping @Sendable () -> TerminalRenderer.Surface?
  ) async -> TerminalRenderer.Outcome? {
    await withCheckedContinuation { done in
      view.requestFrame(completed: { done.resume(returning: $0) }, surface: surface)
    }
  }
}

// Only the serial render queue uses the texture as a render target.
private struct OffscreenTexture: @unchecked Sendable { let value: any MTLTexture }

private enum WorkspaceTestError: Error { case timeout, unexpectedOutcome }
