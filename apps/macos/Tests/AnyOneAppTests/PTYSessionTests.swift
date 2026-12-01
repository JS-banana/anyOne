import AppKit
import CAnyoneCore
import Darwin
import Dispatch
import Foundation
import Testing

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

// Keep tests that touch the process-wide ANYONE_HOME in this suite.
// WelcomeStateTests does not read or change the environment.
@Suite(.serialized)
struct PTYSessionTests {
  @Test func swiftSpawnsPTYAndReadsFinalScreen() async throws {
    try await Task.detached { try Self.roundTrip() }.value
  }

  @Test @MainActor func atlasLimitShowsErrorAndClosesTheLiveProcess() async throws {
    let (home, executable) = try await Task.detached {
      let path = URL(fileURLWithPath: "/tmp").appendingPathComponent("anyone-\(UUID().uuidString)")
      try FileManager.default.createDirectory(at: path, withIntermediateDirectories: false)
      return (path, try Self.recordingExecutable(in: path))
    }.value
    let oldHome = getenv("ANYONE_HOME").map { String(cString: $0) }
    defer {
      if let oldHome { setenv("ANYONE_HOME", oldHome, 1) } else { unsetenv("ANYONE_HOME") }
      Task.detached { Self.removeDaemonHome(home) }
    }
    try #require(setenv("ANYONE_HOME", home.path, 1) == 0)
    let marker = home.appendingPathComponent("pid")
    let script = #"printf 'ABCDEFGHIJKL'; printf '%s\n' "$$" > "$1"; exec /bin/sleep 30"#
    let view = TerminalView(
      argv: ["/bin/sh", "-c", script, "sh", marker.path], daemonURL: executable,
      atlasLimits: .init(initial: 36, maximum: 36))
    // Drive the same view/worker path without a window server refresh or drawable.
    view.updateSurface(
      TerminalSurfaceSize(width: 240, height: 100, scale: 1), attached: true, showing: true)
    let deadline = ContinuousClock.now + .seconds(6)
    var pid: pid_t?
    var reaped = false
    while ContinuousClock.now < deadline {
      if pid == nil {
        pid = await Task.detached {
          guard let text = try? String(contentsOf: marker, encoding: .utf8) else {
            return nil as pid_t?
          }
          return pid_t(text.trimmingCharacters(in: .whitespacesAndNewlines))
        }.value
      }
      if let pid {
        view.requestFrame { nil }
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

  @Test @MainActor func noticesShowTheExpectedLabelWithoutAWindow() async {
    for (kind, exit, message, failed) in [
      (AnyoneDaemonVersionMismatch, AnyoneNoExit, "后台有旧版本的会话在运行，结束它们后才能新建会话", true),
      (AnyoneSummary, AnyoneExitUnknown, "会话已断开", false),
    ] {
      let view = TerminalView(argv: ["/usr/bin/true"])
      await withCheckedContinuation { (done: CheckedContinuation<Void, Never>) in
        let events = TerminalEvents(notice: { notice in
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
      #expect(view.failed == failed)
    }
  }

  private static func roundTrip() throws {
    let fm = FileManager.default
    let home = URL(fileURLWithPath: "/tmp").appendingPathComponent("anyone-\(UUID().uuidString)")
    try fm.createDirectory(at: home, withIntermediateDirectories: false)
    let oldHome = getenv("ANYONE_HOME").map { String(cString: $0) }
    defer {
      if let oldHome {
        setenv("ANYONE_HOME", oldHome, 1)
      } else {
        unsetenv("ANYONE_HOME")
      }
      removeDaemonHome(home)
    }
    try #require(setenv("ANYONE_HOME", home.path, 1) == 0)
    let executable = try recordingExecutable(in: home)

    let state = ExitContext()
    let ctx = Unmanaged.passRetained(state)
    defer { ctx.release() }
    let runtime = try #require(
      withTerminalText(executable.path) { path in
        anyone_runtime_new(onEvent, ctx.toOpaque(), path.ptr, path.len)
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
    #expect(fm.fileExists(atPath: home.appendingPathComponent("daemon.pid").path))
    #expect(anyone_session_close(runtime, result.id) == UInt32(AnyoneOk.rawValue))
  }

  // The wrapper proves the supplied path was used and records the PID for cleanup.
  private static func recordingExecutable(in home: URL) throws -> URL {
    var root = URL(fileURLWithPath: #filePath)
    for _ in 0..<5 { root.deleteLastPathComponent() }
    let candidates = ["debug", "release"].map {
      root.appendingPathComponent("target/\($0)/anyoned")
    }
    let binary = try #require(
      candidates.first { FileManager.default.isExecutableFile(atPath: $0.path) })
    let quoted = binary.path.replacingOccurrences(of: "'", with: "'\\''")
    let script = """
      #!/bin/sh
      printf '%s\\n' "$$" > "$ANYONE_HOME/daemon.pid"
      exec '\(quoted)'
      """
    let wrapper = home.appendingPathComponent("start-daemon")
    try script.write(to: wrapper, atomically: false, encoding: .utf8)
    try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: wrapper.path)
    return wrapper
  }

  private static func removeDaemonHome(_ home: URL) {
    if let text = try? String(
      contentsOf: home.appendingPathComponent("daemon.pid"), encoding: .utf8),
      let pid = pid_t(text.trimmingCharacters(in: .whitespacesAndNewlines)), pid > 1
    {
      _ = kill(pid, SIGTERM)
      let deadline = ContinuousClock.now + .seconds(5)
      let socket = home.appendingPathComponent("run/anyoned.sock")
      while ContinuousClock.now < deadline && FileManager.default.fileExists(atPath: socket.path) {
        Thread.sleep(forTimeInterval: 0.01)
      }
    }
    try? FileManager.default.removeItem(at: home)
  }
}
