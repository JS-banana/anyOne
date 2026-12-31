import CAnyoneCore
import Foundation
import os

enum TerminalNotice: String, Sendable {
  case runtimeFailed = "终端引擎出错，请关闭后重新打开会话"
  case daemonIncompatible = "后台有旧版本的会话在运行，结束它们后才能新建会话"
  case disconnected = "会话已断开"
  case detached = "此会话已在其他窗口打开"
  case inputRejected = "有输入未送达，请核对终端内容"
  case inputFull = "输入未送达，队列已满或内容过长。请稍后重试或分段输入"
  case pasteUnavailable = "未粘贴，剪贴板已变化或无法读取内容"
}

enum TerminalLaunch: Sendable {
  case spawn([String], cwd: String?)
  case attach(String)
  case workspace(TerminalRuntime, UInt64)
}

struct DaemonSessionInfo: Encodable, Sendable {
  let uuid: String
  let pid: Int32
  let cols: UInt16
  let rows: UInt16
  let head: UInt64
  let tail: UInt64
  let exitKind: String
  let exitValue: Int32
  let groupAlive: Bool

  enum CodingKeys: String, CodingKey {
    case uuid, pid, cols, rows, head, tail
    case exitKind = "exit_kind"
    case exitValue = "exit_value"
    case groupAlive = "group_alive"
  }

  init(_ info: AnyoneSessionInfo) {
    uuid = withUnsafeBytes(of: info.uuid) { String(decoding: $0, as: UTF8.self) }
    pid = info.pid
    cols = info.cols
    rows = info.rows
    head = info.head
    tail = info.tail
    switch info.exit_kind {
    case UInt32(AnyoneNoExit.rawValue): exitKind = "none"
    case UInt32(AnyoneExitCode.rawValue): exitKind = "code"
    case UInt32(AnyoneExitSignal.rawValue): exitKind = "signal"
    default: exitKind = "unknown"
    }
    exitValue = info.exit_value
    groupAlive = info.group_alive
  }
}

// Called on Rust's IO thread. Copy any needed data before returning;
// do not call the renderer or retain a borrowed event.
final class TerminalEvents: Sendable {
  private struct State {
    var wakeScheduled = false
    var exit: (id: UInt64, code: Int32)?
  }
  private let state = OSAllocatedUnfairLock(initialState: State())
  private let exited = DispatchSemaphore(value: 0)
  private let dirty: (@MainActor @Sendable () -> Void)?
  private let mouseMode: (@MainActor @Sendable (UInt64, TerminalMouseMode) -> Void)?
  private let notice: (@MainActor @Sendable (UInt64, TerminalNotice) -> Void)?
  private let sessions: (@Sendable (Result<[DaemonSessionInfo], TerminalSessionError>) -> Void)?

  init(
    dirty: (@MainActor @Sendable () -> Void)? = nil,
    mouseMode: (@MainActor @Sendable (UInt64, TerminalMouseMode) -> Void)? = nil,
    notice: (@MainActor @Sendable (UInt64, TerminalNotice) -> Void)? = nil,
    sessions: (@Sendable (Result<[DaemonSessionInfo], TerminalSessionError>) -> Void)? = nil
  ) {
    self.dirty = dirty
    self.mouseMode = mouseMode
    self.notice = notice
    self.sessions = sessions
  }

  func receive(_ event: AnyoneEvent) {
    let id = event.id
    if event.kind == UInt32(AnyoneRuntimeFailed.rawValue) {
      sessions?(.failure(.runtime))
      if let notice { DispatchQueue.main.async { notice(id, .runtimeFailed) } }
    } else if event.kind == UInt32(AnyoneSessions.rawValue), let sessions {
      if event.sessions_status == UInt32(AnyoneOk.rawValue) {
        let copied = UnsafeBufferPointer(start: event.sessions, count: event.sessions_count)
          .map(DaemonSessionInfo.init)
        sessions(.success(copied))
      } else {
        sessions(.failure(.list(event.sessions_status)))
      }
    } else if event.kind == UInt32(AnyoneDetached.rawValue), let notice {
      DispatchQueue.main.async { notice(id, .detached) }
    } else if event.kind == UInt32(AnyoneDaemonVersionMismatch.rawValue), let notice {
      DispatchQueue.main.async { notice(id, .daemonIncompatible) }
    } else if event.kind == UInt32(AnyoneSummary.rawValue),
      event.exit_kind == UInt32(AnyoneExitUnknown.rawValue), let notice
    {
      DispatchQueue.main.async { notice(id, .disconnected) }
    } else if event.kind == AnyoneSummary.rawValue, event.input_rejected, let notice {
      DispatchQueue.main.async { notice(id, .inputRejected) }
    } else if event.kind == UInt32(AnyoneMouseMode.rawValue), let mouseMode {
      let mode = TerminalMouseMode(reporting: event.mouse_reporting, motion: event.mouse_motion)
      DispatchQueue.main.async { mouseMode(id, mode) }
    } else if event.kind == UInt32(AnyoneDirty.rawValue), let dirty {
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

func bundledDaemonURL(in bundle: Bundle = .main) -> URL? {
  let helper = bundle.bundleURL.appending(path: "Contents/Helpers/anyoned.app")
  return Bundle(url: helper)?.executableURL
}

// Rust synchronizes calls on the live handle. ARC keeps it alive through
// concurrent calls, and its final release joins before dropping the callback.
final class TerminalRuntime: @unchecked Sendable {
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
  private let workspaceOwner: WorkspaceHandle?

  init(borrowing raw: OpaquePointer, workspace: WorkspaceHandle) {
    self.raw = raw
    events = workspace.events.io
    workspaceOwner = workspace
  }

  init(events: TerminalEvents = TerminalEvents(), daemonURL: URL? = nil, home: URL? = nil) throws {
    self.events = events
    workspaceOwner = nil
    let executable = daemonURL ?? bundledDaemonURL()
    let handle = withTerminalText(home?.path ?? "") { home in
      withTerminalText(executable?.path ?? "") { daemon in
        anyone_runtime_new_at(
          home, daemon, onTerminalEvent, Unmanaged.passUnretained(events).toOpaque())
      }
    }
    guard let raw = handle else { throw TerminalSessionError.runtime }
    self.raw = raw
  }

  deinit {
    guard workspaceOwner == nil else { return }
    let release = Release(raw: raw, events: events)
    if Thread.isMainThread {
      DispatchQueue.global(qos: .utility).async { release.run() }
    } else {
      release.run()
    }
  }

  func requestStop() { _ = anyone_runtime_request_stop(raw) }

  func replay(_ bytes: Data, grid: TerminalGrid, metrics: CellMetrics) throws -> UInt64 {
    let id = bytes.withUnsafeBytes { bytes in
      anyone_session_replay(
        raw, bytes.bindMemory(to: UInt8.self).baseAddress, bytes.count, grid.cols, grid.rows,
        UInt16(metrics.width), UInt16(metrics.height))
    }
    guard id != 0, events.waitForReplay(id) else { throw TerminalSessionError.replay }
    return id
  }

  func attach(_ uuid: String, grid: TerminalGrid, metrics: CellMetrics) throws -> UInt64 {
    var id: UInt64 = 0
    let status = withTerminalText(uuid) {
      anyone_session_attach(
        raw, $0, grid.cols, grid.rows, UInt16(metrics.width), UInt16(metrics.height), &id)
    }
    guard status == UInt32(AnyoneOk.rawValue) else { throw TerminalSessionError.attach(status) }
    return id
  }

  func listSessions() throws {
    let status = anyone_runtime_list_sessions(raw)
    guard status == UInt32(AnyoneOk.rawValue) else { throw TerminalSessionError.list(status) }
  }

  func spawn(_ argv: [String], cwd: String?, grid: TerminalGrid, metrics: CellMetrics) throws
    -> UInt64
  {
    guard let directory = cwd ?? ProcessInfo.processInfo.environment["HOME"],
      directory.hasPrefix("/")
    else { throw TerminalSessionError.spawn }
    let args = (argv + [directory]).map { Array($0.utf8) }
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

// All ordered navigation requests for one edit share the same lifetime.
final class TerminalFindQuery: Sendable {
  private let flag = OSAllocatedUnfairLock(initialState: false)
  var cancelled: Bool { flag.withLock { $0 } }
  func cancel() { flag.withLock { $0 = true } }
}

struct TerminalInputSession: Sendable {
  private static let log = Log.terminalInput
  // The render worker owns the runtime. Input borrows it only for the call,
  // so a readiness callback on main cannot delay joining IO at shutdown.
  private(set) weak var runtime: TerminalRuntime?
  let id: UInt64
  var rejection: (@Sendable (UInt32) -> Void)?

  func send(_ event: TerminalInputEvent) {
    guard let runtime else {
      rejection?(AnyoneStopped.rawValue)
      return
    }
    defer { withExtendedLifetime(runtime) {} }
    let status: UInt32
    switch event {
    case .key(let key):
      status = key.withEvent { anyone_session_key(runtime.raw, id, &$0) }
    case .text(let text):
      status = withTerminalText(text) { anyone_session_text(runtime.raw, id, $0) }
    case .focus(let focused):
      _ = anyone_session_focus(runtime.raw, id, focused)
      return
    case .selectAll:
      Self.logRejection(anyone_session_select_all(runtime.raw, id), input: "select all")
      return
    }
    if status != AnyoneOk.rawValue { rejection?(status) }
  }

  func mouse(_ event: AnyoneMouseEvent) {
    guard let runtime else { return }
    var event = event
    let status = anyone_session_mouse(runtime.raw, id, &event)
    if event.action != UInt32(ANYONE_MOUSE_MOTION), status != AnyoneOk.rawValue {
      rejection?(status)
    }
    withExtendedLifetime(runtime) {}
  }

  func scroll(_ wheel: TerminalWheel) {
    guard let runtime else { return }
    let status = anyone_session_scroll(
      runtime.raw, id, wheel.lines, wheel.x, wheel.y, wheel.modifiers)
    if status != AnyoneOk.rawValue { rejection?(status) }
    withExtendedLifetime(runtime) {}
  }

  private static func logRejection(_ status: UInt32, input: String) {
    if status != UInt32(AnyoneOk.rawValue) {
      log.error("\(input, privacy: .public) rejected (status=\(status, privacy: .public))")
    }
  }

  // Queries after earlier selection and wheel input. Never copy the text.
  func atLiveEdgeWithoutSelection() -> Bool {
    guard let runtime else { return false }
    return withExtendedLifetime(runtime) {
      anyone_session_at_live_edge_without_selection(runtime.raw, id)
    }
  }

  // Ordered on the terminal's input queue. Results contain no screen contents.
  func find(_ text: String, action: UInt32, query: TerminalFindQuery? = nil) -> (
    index: Int, total: Int, row: Int, column: Int
  )? {
    guard let runtime, query?.cancelled != true else { return nil }
    defer { withExtendedLifetime((runtime, query)) {} }
    let context = query.map { Unmanaged.passUnretained($0).toOpaque() }
    let result = withTerminalText(text) { needle in
      anyone_session_find(runtime.raw, id, needle, action, context) { pointer in
        guard let pointer else { return false }
        return Unmanaged<TerminalFindQuery>.fromOpaque(pointer).takeUnretainedValue().cancelled
      }
    }
    guard result.status == UInt32(AnyoneOk.rawValue) else { return nil }
    return (result.index, result.total, Int(result.viewport_row), Int(result.viewport_column))
  }

  // The formatter can traverse the full scrollback. Call on the paste queue.
  func selectionSnapshot() -> Result<String?, TerminalCopyError> {
    guard let runtime else { return .success(nil) }
    let result = anyone_session_selection_text(runtime.raw, id)
    defer {
      anyone_screen_text_free(result)
      withExtendedLifetime(runtime) {}
    }
    if result.status == UInt32(AnyoneSelectionTooLarge.rawValue) { return .failure(.tooLarge) }
    guard result.status == UInt32(AnyoneOk.rawValue), let bytes = result.text.ptr,
      result.text.len != 0
    else {
      return .success(nil)
    }
    return .success(
      String(
        decoding: UnsafeBufferPointer(start: bytes, count: result.text.len), as: UTF8.self))
  }
}

enum TerminalCopyError: Error {
  case tooLarge
}

enum TerminalSessionError: Error {
  case runtime, spawn, replay
  case attach(UInt32)
  case list(UInt32)

  var attachMessage: String? {
    switch self {
    case .attach(UInt32(AnyoneUnknownSession.rawValue)): "会话不存在"
    case .attach(UInt32(AnyoneNotRunning.rawValue)): "会话正在关闭"
    case .attach(UInt32(AnyoneDaemonIncompatible.rawValue)): "守护进程版本不兼容"
    case .attach: "无法挂接会话"
    default: nil
    }
  }
}
