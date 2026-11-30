import CAnyoneCore
import Darwin
import Dispatch
import Foundation
import Testing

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
      try? fm.removeItem(at: home)
    }
    try #require(setenv("ANYONE_HOME", home.path, 1) == 0)

    let state = ExitContext()
    let ctx = Unmanaged.passRetained(state)
    defer { ctx.release() }
    let runtime = try #require(anyone_runtime_new(onEvent, ctx.toOpaque()))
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
    #expect(anyone_session_close(runtime, result.id) == UInt32(AnyoneOk.rawValue))
  }
}
