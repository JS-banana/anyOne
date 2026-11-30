import CAnyoneCore
import Foundation
import os

// Called on Rust's IO thread. Copy only the exit data, or coalesce a wakeup
// onto the main queue; do not call the renderer or retain a borrowed event.
final class TerminalEvents: Sendable {
  private struct State {
    var wakeScheduled = false
    var exit: (id: UInt64, code: Int32)?
  }
  private let state = OSAllocatedUnfairLock(initialState: State())
  private let exited = DispatchSemaphore(value: 0)
  private let dirty: (@MainActor @Sendable () -> Void)?

  init(dirty: (@MainActor @Sendable () -> Void)? = nil) {
    self.dirty = dirty
  }

  fileprivate func receive(_ event: AnyoneEvent) {
    if event.kind == UInt32(AnyoneDirty.rawValue), let dirty {
      let schedule = state.withLock {
        guard !$0.wakeScheduled else { return false }
        $0.wakeScheduled = true
        return true
      }
      if schedule {
        DispatchQueue.main.async {
          self.state.withLock { $0.wakeScheduled = false }
          dirty()
        }
      }
    } else if event.exit_kind == UInt32(AnyoneExitCode.rawValue) {
      let result = (event.id, event.exit_value)
      state.withLock { $0.exit = result }
      exited.signal()
    }
  }

  func waitForReplay(_ id: UInt64) -> Bool {
    guard exited.wait(timeout: .now() + 10) == .success else { return false }
    return state.withLock { $0.exit?.id == id && $0.exit?.code == 0 }
  }
}

private let onTerminalEvent:
  @convention(c) (UnsafeMutableRawPointer?, UnsafePointer<AnyoneEvent>?) -> Void = { ctx, event in
    guard let ctx, let event else { return }
    Unmanaged<TerminalEvents>.fromOpaque(ctx).takeUnretainedValue().receive(event.pointee)
  }

// The runtime joins before releasing the callback context.
final class TerminalRuntime {
  // Exclusive ownership transferred to the release closure at deinit.
  private struct Release: @unchecked Sendable {
    let raw: OpaquePointer
    let events: TerminalEvents

    func run() {
      _ = anyone_runtime_free(raw)
      withExtendedLifetime(events) {}
    }
  }

  let raw: OpaquePointer
  let events: TerminalEvents

  init(events: TerminalEvents = TerminalEvents()) throws {
    self.events = events
    guard let raw = anyone_runtime_new(onTerminalEvent, Unmanaged.passUnretained(events).toOpaque())
    else { throw TerminalSessionError.runtime }
    self.raw = raw
  }

  deinit {
    let release = Release(raw: raw, events: events)
    if Thread.isMainThread {
      DispatchQueue.global(qos: .utility).async { release.run() }
    } else {
      release.run()
    }
  }

  func replay(_ bytes: Data, grid: TerminalGrid, metrics: CellMetrics) throws -> UInt64 {
    let id = bytes.withUnsafeBytes { bytes in
      anyone_session_replay(
        raw, bytes.bindMemory(to: UInt8.self).baseAddress, bytes.count, grid.cols, grid.rows,
        UInt16(metrics.width), UInt16(metrics.height))
    }
    guard id != 0, events.waitForReplay(id) else { throw TerminalSessionError.replay }
    return id
  }

  func spawn(_ argv: [String], grid: TerminalGrid, metrics: CellMetrics) throws -> UInt64 {
    guard let home = ProcessInfo.processInfo.environment["HOME"], home.hasPrefix("/") else {
      throw TerminalSessionError.spawn
    }
    let args = (argv + [home]).map { Array($0.utf8) }
    let result = args.flatMap { $0 }.withUnsafeBufferPointer { bytes in
      var offset = 0
      let args = args.map { arg in
        defer { offset += arg.count }
        return AnyoneText(ptr: bytes.baseAddress?.advanced(by: offset), len: arg.count)
      }
      return args.withUnsafeBufferPointer { values in
        var spec = AnyoneSpawnSpec(
          argv: values.baseAddress, argc: argv.count, cwd: values[argv.count], cols: grid.cols,
          rows: grid.rows, cell_width_px: UInt16(metrics.width),
          cell_height_px: UInt16(metrics.height))
        return anyone_session_spawn(raw, &spec)
      }
    }
    guard result.id != 0 else { throw TerminalSessionError.spawn }
    return result.id
  }
}

enum TerminalSessionError: Error {
  case runtime, spawn, replay
}
