import CAnyoneCore
import Foundation

struct WorkspaceError: Error, Equatable, Sendable {
  let status: UInt32
  static let alreadyRunning = Self(status: UInt32(AnyoneAlreadyRunning.rawValue))
  static let stopped = Self(status: UInt32(AnyoneStopped.rawValue))
}

enum WorkspaceOutcome: Equatable, Sendable {
  case done
  case project(Int64)
  case profile(Int64)
  case session(UUID)
}

enum WorkspaceDiagnostic: Sendable {
  case warning(WorkspaceError, UUID?)
  case storeRebuilt, daemonDisconnected
}

struct WorkspaceIO {
  enum Event {
    case dirty
    case mouseMode(UInt64, TerminalMouseMode)
    case notice(UInt64, TerminalNotice)
  }
}

final class WorkspaceCallbacks: Sendable {
  enum Update: Sendable {
    case snapshot(WorkspaceSnapshot)
    case result(UInt64, Result<WorkspaceOutcome, WorkspaceError>)
    case diagnostic(WorkspaceDiagnostic)
  }

  let io: TerminalEvents
  private let update: @MainActor @Sendable (Update) -> Void

  init(io: TerminalEvents, update: @escaping @MainActor @Sendable (Update) -> Void) {
    self.io = io
    self.update = update
  }

  fileprivate func receive(_ event: UnsafePointer<AnyoneWorkspaceEvent>) {
    let borrowed = event.pointee
    let copied: Update
    switch borrowed.kind {
    case UInt32(AnyoneWorkspaceIo.rawValue):
      if let payload = borrowed.io { io.receive(payload.pointee) }
      return
    case UInt32(AnyoneWorkspaceUpdated.rawValue):
      guard let snapshot = borrowed.snapshot else { return }
      copied = .snapshot(WorkspaceSnapshot(snapshot.pointee))
    case UInt32(AnyoneWorkspaceCommand.rawValue):
      let result: Result<WorkspaceOutcome, WorkspaceError>
      if borrowed.status == UInt32(AnyoneOk.rawValue) {
        switch borrowed.outcome {
        case UInt32(AnyoneWorkspaceProject.rawValue): result = .success(.project(borrowed.row_id))
        case UInt32(AnyoneWorkspaceProfile.rawValue): result = .success(.profile(borrowed.row_id))
        case UInt32(AnyoneWorkspaceSessionId.rawValue):
          result = .success(.session(UUID(uuid: borrowed.uuid.bytes)))
        default: result = .success(.done)
        }
      } else {
        result = .failure(WorkspaceError(status: borrowed.status))
      }
      copied = .result(borrowed.request, result)
    case UInt32(AnyoneWorkspaceWarning.rawValue):
      let uuid = borrowed.has_uuid ? UUID(uuid: borrowed.uuid.bytes) : nil
      copied = .diagnostic(.warning(WorkspaceError(status: borrowed.status), uuid))
    case UInt32(AnyoneWorkspaceStoreRebuilt.rawValue): copied = .diagnostic(.storeRebuilt)
    case UInt32(AnyoneWorkspaceDaemonDisconnected.rawValue):
      copied = .diagnostic(.daemonDisconnected)
    default: return
    }
    DispatchQueue.main.async { self.update(copied) }
  }
}

private let onWorkspaceEvent:
  @convention(c) (UnsafeMutableRawPointer?, UnsafePointer<AnyoneWorkspaceEvent>?) -> Void = {
    ctx, event in
    guard let ctx, let event else { return }
    Unmanaged<WorkspaceCallbacks>.fromOpaque(ctx).takeUnretainedValue().receive(event)
  }

// ARC ties the borrowed TerminalRuntime to the workspace allocation. Last
// release joins on utility before dropping the unretained callback context.
final class WorkspaceHandle: @unchecked Sendable {
  private struct Release: @unchecked Sendable {
    let raw: OpaquePointer
    let events: WorkspaceCallbacks

    func run() {
      _ = anyone_workspace_free(raw)
      withExtendedLifetime(events) {}
    }
  }

  let raw: OpaquePointer
  let events: WorkspaceCallbacks

  fileprivate init(
    home: URL?, daemonURL: URL?, refreshEnvironment: Bool, events: WorkspaceCallbacks
  )
    throws(WorkspaceError)
  {
    self.events = events
    var handle: OpaquePointer?
    let executable = daemonURL ?? Bundle.main.url(forAuxiliaryExecutable: "anyoned")
    let status = withTerminalText(home?.path ?? "") { home in
      withTerminalText(executable?.path ?? "") { daemon in
        let open = refreshEnvironment ? anyone_workspace_open : anyone_workspace_open_cached
        return open(
          home, daemon, onWorkspaceEvent, Unmanaged.passUnretained(events).toOpaque(), &handle)
      }
    }
    guard let handle else { throw WorkspaceError(status: status) }
    raw = handle
  }

  deinit {
    let release = Release(raw: raw, events: events)
    DispatchQueue.global(qos: .utility).async { release.run() }
  }
}

@MainActor
final class WorkspaceRuntime {
  enum Command {
    case addProject(String)
    case removeProject(Int64)
    case createSession(projectID: Int64, cwd: String? = nil, profileID: Int64)
    case focus(UUID)
    case setVisible(UUID, Bool)
    case closeSession(UUID)
    case renameSession(UUID, String)
    case setAppActive(Bool)
  }
  typealias Completion = @MainActor (Result<WorkspaceOutcome, WorkspaceError>) -> Void

  private var handle: WorkspaceHandle?
  private(set) var terminalRuntime: TerminalRuntime?
  private(set) var snapshot: WorkspaceSnapshot?
  private var pending: [UInt64: Completion] = [:]
  private var observers: [UUID: (WorkspaceSnapshot) -> Void] = [:]
  private(set) var mouseModes: [UInt64: TerminalMouseMode] = [:]
  var terminalEvent: ((WorkspaceIO.Event) -> Void)?
  var onDiagnostic: ((WorkspaceDiagnostic) -> Void)?

  private init() {}

  static func open(
    home: URL? = nil, daemonURL: URL? = nil, refreshEnvironment: Bool = true,
    onDiagnostic: ((WorkspaceDiagnostic) -> Void)? = nil
  ) async throws(WorkspaceError) -> WorkspaceRuntime {
    let workspace = WorkspaceRuntime()
    workspace.onDiagnostic = onDiagnostic
    let io = TerminalEvents(
      dirty: { [weak workspace] in workspace?.terminalEvent?(.dirty) },
      mouseMode: { [weak workspace] id, mode in
        workspace?.mouseModes[id] = mode
        workspace?.terminalEvent?(.mouseMode(id, mode))
      },
      notice: { [weak workspace] id, notice in workspace?.terminalEvent?(.notice(id, notice)) })
    let events = WorkspaceCallbacks(io: io) { [weak workspace] in workspace?.receive($0) }
    let opened: Result<WorkspaceHandle, WorkspaceError> = await onUtility {
      do throws(WorkspaceError) {
        return .success(
          try WorkspaceHandle(
            home: home, daemonURL: daemonURL, refreshEnvironment: refreshEnvironment, events: events
          ))
      } catch {
        return .failure(error)
      }
    }
    let handle = try opened.get()
    workspace.handle = handle
    if let raw = anyone_workspace_runtime(handle.raw) {
      workspace.terminalRuntime = TerminalRuntime(borrowing: raw, workspace: handle)
    }
    return workspace
  }

  func observe(_ observer: @escaping (WorkspaceSnapshot) -> Void) -> UUID {
    let id = UUID()
    observers[id] = observer
    return id
  }

  func removeObserver(_ id: UUID) { observers.removeValue(forKey: id) }

  func submit(_ command: Command, completion: Completion? = nil) {
    guard let handle else {
      completion?(.failure(.stopped))
      return
    }
    let raw = handle.raw
    var request: UInt64 = 0
    func uuid(_ id: UUID) -> AnyoneUuid { AnyoneUuid(bytes: id.uuid) }
    let status =
      switch command {
      case .addProject(let path):
        withTerminalText(path) { anyone_workspace_add_project(raw, $0, &request) }
      case .removeProject(let id): anyone_workspace_remove_project(raw, id, &request)
      case .createSession(let project, let cwd, let profile):
        withTerminalText(cwd ?? "") {
          anyone_workspace_create_session(raw, project, $0, profile, &request)
        }
      case .focus(let id): anyone_workspace_focus(raw, uuid(id), &request)
      case .setVisible(let id, let visible):
        anyone_workspace_set_visible(raw, uuid(id), visible, &request)
      case .closeSession(let id): anyone_workspace_close_session(raw, uuid(id), &request)
      case .renameSession(let id, let title):
        withTerminalText(title) { anyone_workspace_rename_session(raw, uuid(id), $0, &request) }
      case .setAppActive(let active): anyone_workspace_set_app_active(raw, active, &request)
      }
    if status == UInt32(AnyoneOk.rawValue) {
      // All results hop asynchronously to main, so registration always wins
      // even when Rust already delivered the result on its worker.
      pending[request] = completion
    } else {
      completion?(.failure(WorkspaceError(status: status)))
    }
  }

  /// Stop all terminal users before closing. Dropping the workspace without
  /// explicit shutdown also disconnects once the last borrowed runtime ends.
  func shutdown() async {
    guard let handle else { return }
    terminalRuntime = nil
    self.handle = nil
    terminalEvent = nil
    observers.removeAll()
    onDiagnostic = nil
    let cancelled = pending
    pending.removeAll()
    for completion in cancelled.values { completion(.failure(.stopped)) }
    await onUtility { _ = anyone_workspace_close(handle.raw) }
  }

  private func receive(_ update: WorkspaceCallbacks.Update) {
    switch update {
    case .snapshot(let snapshot):
      if let previous = self.snapshot, !mouseModes.isEmpty {
        let live = Set(snapshot.sessions.compactMap(\.coreID))
        for id in previous.sessions.compactMap(\.coreID) where !live.contains(id) {
          mouseModes.removeValue(forKey: id)
        }
      }
      self.snapshot = snapshot
      for observer in observers.values { observer(snapshot) }
    case .result(let id, let outcome): pending.removeValue(forKey: id)?(outcome)
    case .diagnostic(let diagnostic): onDiagnostic?(diagnostic)
    }
  }
}
