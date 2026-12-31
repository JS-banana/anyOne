import CAnyoneCore
import Foundation
import os

struct WorkspaceError: Error, Equatable, Sendable {
  let status: UInt32
  var detail: String? = nil
  static let alreadyRunning = Self(status: UInt32(AnyoneAlreadyRunning.rawValue))
  static let stopped = Self(status: UInt32(AnyoneStopped.rawValue))

  var message: String {
    switch status {
    case AnyoneInvalidArgument.rawValue: detail ?? "参数无效"
    case AnyoneHomeConflict.rawValue: "测试目录与日常数据目录相同，请使用独立的 ANYONE_HOME。"
    case AnyoneQueueFull.rawValue: "工作区忙，请重试"
    case AnyoneUnknownSession.rawValue, AnyoneWorkspaceNotFound.rawValue: "项目、预设或会话已不存在"
    case AnyoneMissingTerminalProfile.rawValue: "没有终端预设"
    case AnyoneDirectoryUnverified.rawValue: "无法核实工作目录，请确认目录可访问且属于该项目。"
    case AnyoneProjectInUse.rawValue: "项目还有未关闭的会话"
    case AnyoneOldProcessRunning.rawValue: "原进程正在收尾，稍后再试"
    case AnyoneOldProcessUnavailable.rawValue: "无法确认原进程已退出，稍后再试"
    case AnyoneRecoveryCwdUnavailable.rawValue: "会话原来的工作目录不可用"
    case AnyoneWorkspaceDetached.rawValue: TerminalNotice.detached.rawValue
    case AnyoneDaemonIncompatible.rawValue: TerminalNotice.daemonIncompatible.rawValue
    case AnyoneDaemonUpdating.rawValue: "正在更新守护进程"
    case AnyoneDaemonProcessUnavailable.rawValue: "无法确认守护进程身份，请稍后再试"
    case AnyoneDaemonRestartTimedOut.rawValue: "守护进程没有按时退出，请稍后再试"
    case AnyoneDaemonChanged.rawValue: "守护进程的状态有变化，请重新确认"
    case AnyoneDaemonExecutableUnavailable.rawValue: "找不到新版守护进程，请重新打开 App"
    case AnyoneDaemonAdoptionPending.rawValue: "正在接管运行中的会话，请稍后再试"
    case AnyoneStoreError.rawValue: detail.map { "会话对账失败（\($0)）" } ?? "无法读写工作区数据库"
    case AnyoneLaunchError.rawValue: detail ?? "无法启动会话，请查看会话中的错误原因"
    case AnyoneSpawnUncertain.rawValue: "守护进程未确认启动结果"
    case AnyoneSystemError.rawValue: "系统错误，请检查运行目录权限和守护进程"
    case AnyoneStopped.rawValue: "工作区已关闭"
    default: "操作失败（状态码 \(status)）"
    }
  }
}

enum WorkspaceOutcome: Equatable, Sendable {
  case done
  case project(Int64)
  case directory(WorkspaceLaunchDirectory)
  case profile(Int64)
  case session(UUID)
  case launchReview(UInt64, LaunchReview)
  case rebuildTerminal(UInt64)
  case recovery(WorkspaceRecoveryPlan)
  case changes(Int64, WorkspaceGitChanges?)
  case filePreview(Result<WorkspaceFileDocument, WorkspaceFileIssue>)
  case history([WorkspaceHistoryRow])
}

struct WorkspaceLaunchDirectory: Equatable, Sendable {
  let request: UInt64
  let worktree: String?
  let branch: String?
}

struct LaunchReview: Equatable, Sendable {
  let agent: String
  let risks: UInt32
  let recovery: UUID?

  static func effects(_ risks: UInt32, for agent: String) -> String {
    [
      (ANYONE_LAUNCH_BYPASS, "跳过工具权限确认"),
      (ANYONE_LAUNCH_NO_SANDBOX, "关闭命令沙箱"),
      (ANYONE_LAUNCH_NO_PROMPT, "不再询问是否执行命令"),
      (ANYONE_LAUNCH_AUTO_REVIEW, "使用自动审批模式"),
      (ANYONE_LAUNCH_TRUST_HOOKS, "跳过钩子信任检查"),
      (ANYONE_LAUNCH_TRUST_PROJECT, agent == "claude" ? "跳过工作区信任确认" : "信任项目本地文件"),
      (ANYONE_LAUNCH_ACCEPT_EDITS, "自动接受文件编辑"),
      (ANYONE_LAUNCH_ALLOW_TOOLS, "预先允许指定工具操作"),
    ].compactMap { flag, text in risks & UInt32(flag) != 0 ? text : nil }
      .joined(separator: "，")
  }
}

enum WorkspaceDiagnostic: Sendable {
  case warning(WorkspaceError, UUID?)
  case storeRebuilt, daemonDisconnected
}

struct WorkspaceNotificationTarget: Equatable, Sendable {
  let session: UUID
  let runUS: Int64
  let subcall: UInt64?
}

struct WorkspaceNotification: Sendable {
  let target: WorkspaceNotificationTarget
  let title: String
  let body: String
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
    case systemMetrics(WorkspaceSnapshot.SystemMetrics)
    case excerpt(UInt64, WorkspaceExcerpt)
    case result(UInt64, Result<WorkspaceOutcome, WorkspaceError>)
    case subcallLog(WorkspaceSubcallLog)
    case subcallTimeline(WorkspaceSubcallTimeline)
    case diagnostic(WorkspaceDiagnostic)
    case notification(WorkspaceNotification)
  }

  let io: TerminalEvents
  private let previousSnapshot = OSAllocatedUnfairLock<WorkspaceSnapshot?>(initialState: nil)
  private let commands: DispatchQueue
  private let update: @MainActor @Sendable (Update) -> Void

  init(
    io: TerminalEvents, commands: DispatchQueue,
    update: @escaping @MainActor @Sendable (Update) -> Void
  ) {
    self.io = io
    self.commands = commands
    self.update = update
  }

  // Compare copied values on the callback thread, before waking workspace observers.
  func publish(_ snapshot: WorkspaceSnapshot) {
    let change = previousSnapshot.withLock { previous -> Update? in
      let old = previous
      previous = snapshot
      guard var old else { return .snapshot(snapshot) }
      let oldSystem = old.system
      old.system = snapshot.system
      guard old == snapshot else { return .snapshot(snapshot) }
      return oldSystem == snapshot.system ? nil : .systemMetrics(snapshot.system)
    }
    if let change { DispatchQueue.main.async { self.update(change) } }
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
      publish(WorkspaceSnapshot(snapshot.pointee))
      return
    case UInt32(AnyoneWorkspaceCommand.rawValue):
      let result: Result<WorkspaceOutcome, WorkspaceError>
      if borrowed.status == UInt32(AnyoneOk.rawValue) {
        switch borrowed.outcome {
        case UInt32(AnyoneWorkspaceProject.rawValue): result = .success(.project(borrowed.row_id))
        case AnyoneWorkspaceDirectory.rawValue:
          result = .success(
            .directory(
              .init(
                request: borrowed.request, worktree: copy(borrowed.worktree),
                branch: copy(borrowed.branch))))
        case UInt32(AnyoneWorkspaceProfile.rawValue): result = .success(.profile(borrowed.row_id))
        case UInt32(AnyoneWorkspaceSessionId.rawValue):
          result = .success(.session(UUID(uuid: borrowed.uuid.bytes)))
        case AnyoneWorkspaceLaunchReview.rawValue:
          result = .success(
            .launchReview(
              borrowed.request,
              LaunchReview(
                agent: copy(borrowed.launch_agent) ?? "", risks: borrowed.launch_risks,
                recovery: borrowed.has_uuid ? UUID(uuid: borrowed.uuid.bytes) : nil)))
        case AnyoneWorkspaceRecoveryPlan.rawValue:
          result = .success(.recovery(WorkspaceRecoveryPlan(borrowed.recovery)))
        case UInt32(AnyoneWorkspaceChanges.rawValue):
          result = .success(
            .changes(borrowed.row_id, borrowed.changes.map { WorkspaceGitChanges($0.pointee) }))
        case AnyoneWorkspaceFilePreview.rawValue:
          let document = borrowed.preview.map {
            WorkspaceFileDocument.decode($0.pointee, token: borrowed.request)
          }
          result = .success(.filePreview(document ?? .failure(.unavailable)))
        case UInt32(AnyoneWorkspaceHistory.rawValue):
          let list = borrowed.history?.pointee
          result = .success(
            .history(
              UnsafeBufferPointer(start: list?.sessions, count: list?.session_count ?? 0)
                .map(WorkspaceHistoryRow.init)))
        default: result = .success(.done)
        }
      } else if borrowed.status == AnyoneMissingTerminalProfile.rawValue {
        result = .success(.rebuildTerminal(borrowed.request))
      } else {
        result = .failure(
          WorkspaceError(status: borrowed.status, detail: copy(borrowed.error_detail)))
      }
      copied = .result(borrowed.request, result)
    case AnyoneWorkspaceExcerpt.rawValue:
      guard borrowed.request != 0 else { return }
      copied = .excerpt(
        borrowed.request, borrowed.excerpt.map { WorkspaceExcerpt($0.pointee) } ?? .invalid)
    case UInt32(AnyoneWorkspaceWarning.rawValue):
      let uuid = borrowed.has_uuid ? UUID(uuid: borrowed.uuid.bytes) : nil
      copied = .diagnostic(.warning(WorkspaceError(status: borrowed.status), uuid))
    case UInt32(AnyoneWorkspaceStoreRebuilt.rawValue): copied = .diagnostic(.storeRebuilt)
    case UInt32(AnyoneWorkspaceDaemonDisconnected.rawValue):
      copied = .diagnostic(.daemonDisconnected)
    case UInt32(AnyoneWorkspaceNotification.rawValue):
      guard borrowed.has_uuid, borrowed.notification_run_us > 0,
        let title = copy(borrowed.notification_title), let body = copy(borrowed.notification_body)
      else { return }
      let target = WorkspaceNotificationTarget(
        session: UUID(uuid: borrowed.uuid.bytes), runUS: borrowed.notification_run_us,
        subcall: borrowed.notification_subcall_id == 0 ? nil : borrowed.notification_subcall_id)
      copied = .notification(WorkspaceNotification(target: target, title: title, body: body))
    case UInt32(AnyoneWorkspaceSubcallLog.rawValue):
      guard let log = borrowed.subcall_log.flatMap({ WorkspaceSubcallLog($0.pointee) }) else {
        return
      }
      copied = .subcallLog(log)
    case UInt32(AnyoneWorkspaceSubcallTimeline.rawValue):
      guard let view = borrowed.subcall_timeline.flatMap({ WorkspaceSubcallTimeline($0.pointee) })
      else { return }
      copied = .subcallTimeline(view)
    default: return
    }
    switch copied {
    case .result, .subcallLog, .subcallTimeline:
      // A result can arrive inside the enqueue call. Let that call post
      // registration first, and keep detail events ordered after follow results.
      commands.async { DispatchQueue.main.async { self.update(copied) } }
    default:
      DispatchQueue.main.async { self.update(copied) }
    }
  }
}

let onWorkspaceEvent:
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
    home: URL?, daemonURL: URL?, refreshEnvironment: Bool, autoArchive: Bool,
    events: WorkspaceCallbacks
  )
    throws(WorkspaceError)
  {
    self.events = events
    var handle: OpaquePointer?
    let executable = daemonURL ?? bundledDaemonURL()
    let status = withTerminalText(home?.path ?? "") { home in
      withTerminalText(executable?.path ?? "") { daemon in
        let open = refreshEnvironment ? anyone_workspace_open : anyone_workspace_open_cached
        return open(
          home, daemon, autoArchive, onWorkspaceEvent, Unmanaged.passUnretained(events).toOpaque(),
          &handle)
      }
    }
    guard let handle else { throw WorkspaceError(status: status) }
    raw = handle
  }

  fileprivate func enqueue(_ command: WorkspaceRuntime.Command, eventTime: UInt64 = 0) -> (
    UInt32, UInt64
  ) {
    var request: UInt64 = 0
    func uuid(_ id: UUID) -> AnyoneUuid { AnyoneUuid(bytes: id.uuid) }
    let status =
      switch command {
      case .addProject(let path):
        withTerminalText(path) { anyone_workspace_add_project(raw, $0, &request) }
      case .validateDirectory(let project, let cwd):
        withTerminalText(cwd) { anyone_workspace_validate_directory(raw, project, $0, &request) }
      case .removeProject(let id): anyone_workspace_remove_project(raw, id, &request)
      case .refreshGit(let projects):
        projects.withUnsafeBufferPointer {
          anyone_workspace_refresh_git(raw, $0.baseAddress, $0.count, &request)
        }
      case .cachedChanges(let id): anyone_workspace_cached_changes(raw, id, &request)
      case .listChanges(let id): anyone_workspace_list_changes(raw, id, &request)
      case .checkChange(let id, let revision, let path):
        path.withUnsafeBufferPointer {
          anyone_workspace_check_change(raw, id, revision, $0.baseAddress, $0.count, &request)
        }
      case .previewChange(let id, let revision, let path, let mode, let previous):
        path.withUnsafeBufferPointer {
          anyone_workspace_preview_change(
            raw, id, revision, $0.baseAddress, $0.count, mode == .source, previous, &request)
        }
      case .listHistory(let project, let filter):
        withTerminalText(filter) { anyone_workspace_list_history(raw, project ?? 0, $0, &request) }
      case .inspectRecovery(let run):
        anyone_workspace_inspect_recovery(
          raw, AnyoneFinishedRun(uuid: uuid(run.id), started_us: run.startedUS), &request)
      case .reopenSession(let id):
        if let id {
          withUnsafePointer(to: uuid(id)) { anyone_workspace_reopen_session(raw, $0, &request) }
        } else {
          anyone_workspace_reopen_session(raw, nil, &request)
        }
      case .addProfile(let kind):
        withTerminalText(kind) { anyone_workspace_add_profile(raw, $0, &request) }
      case .updateProfile(let id, let field, let value):
        withTerminalText(value) {
          anyone_workspace_update_profile(raw, id, field.code, $0, &request)
        }
      case .removeProfile(let id): anyone_workspace_remove_profile(raw, id, &request)
      case .setDefaultProfile(let id): anyone_workspace_set_default_profile(raw, id, &request)
      case .createSession(let project, let cwd, let profile):
        withTerminalText(cwd ?? "") {
          anyone_workspace_create_session(raw, project, $0, profile, &request)
        }
      case .createPickedSession(
        let project, let cwd, let profile, let revision, let model, let effort, let directoryRequest
      ):
        withTerminalText(cwd ?? "") { cwd in
          withTerminalText(model) { model in
            withTerminalText(effort) { effort in
              anyone_workspace_create_picked_session(
                raw, project, cwd, profile, revision, directoryRequest, model, effort, &request)
            }
          }
        }
      case .createTerminal(let project, let cwd):
        withTerminalText(cwd ?? "") {
          anyone_workspace_create_terminal(raw, project, $0, &request)
        }
      case .focus(let id, let recover):
        if recover {
          anyone_workspace_focus_at(raw, uuid(id), eventTime, &request)
        } else {
          anyone_workspace_focus_existing_at(raw, uuid(id), eventTime, &request)
        }
      case .confirmRecovery(let id): anyone_workspace_confirm_recovery(raw, uuid(id), &request)
      case .resolveLaunch(let proposal, let accept):
        anyone_workspace_resolve_launch(raw, proposal, accept, &request)
      case .restartDaemon(let generation, let aliveSessions):
        anyone_workspace_restart_daemon(raw, generation, aliveSessions, &request)
      case .setVisible(let id, let visible):
        anyone_workspace_set_visible(raw, uuid(id), visible, &request)
      case .setAutoArchive(let enabled):
        anyone_workspace_set_auto_archive(raw, enabled, &request)
      case .finishExited(let runs, let reopen):
        runs.map { AnyoneFinishedRun(uuid: uuid($0.id), started_us: $0.startedUS) }
          .withUnsafeBufferPointer {
            anyone_workspace_finish_exited(raw, $0.baseAddress, $0.count, reopen, &request)
          }
      case .closeSession(let id): anyone_workspace_close_session(raw, uuid(id), &request)
      case .renameSession(let id, let title):
        withTerminalText(title) { anyone_workspace_rename_session(raw, uuid(id), $0, &request) }
      case .setAppActive(let active):
        anyone_workspace_set_app_active_at(raw, active, eventTime, &request)
      case .setReader(let reading):
        if let reading {
          withUnsafePointer(
            to: AnyoneReading(
              uuid: uuid(reading.id), core_id: reading.coreID ?? 0, run_us: reading.runUS,
              version: reading.version)
          ) { anyone_workspace_set_reader_at(raw, $0, eventTime, &request) }
        } else {
          anyone_workspace_set_reader_at(raw, nil, eventTime, &request)
        }
      case .setSubcallAlerts(let enabled):
        anyone_workspace_set_subcall_alerts(raw, enabled, &request)
      case .readSubcallWarning(let parent, let run, let call, let version):
        anyone_workspace_read_subcall_warning(raw, uuid(parent), run, call, version, &request)
      case .setCompanion(let enabled, let threshold, let reminders):
        anyone_workspace_set_companion(
          raw, enabled, threshold, reminders.breaks, reminders.recap, &request)
      case .companionRecapShown(let day):
        anyone_workspace_companion_recap_shown(raw, day, &request)
      case .setSystemMetrics(let enabled):
        anyone_workspace_set_system_metrics(raw, enabled, &request)
      case .setWindowVisible(let visible):
        anyone_workspace_set_window_visible(raw, visible, &request)
      case .followSubcallTimeline(let id, let subscription):
        anyone_workspace_follow_subcall_timeline(raw, id, subscription, &request)
      case .followSubcallLog(let id, let stream):
        anyone_workspace_follow_subcall_log(raw, id, stream.code, &request)
      case .stopSubcallLog: anyone_workspace_stop_subcall_log(raw, &request)
      }
    return (status, request)
  }

  deinit {
    let release = Release(raw: raw, events: events)
    DispatchQueue.global(qos: .utility).async { release.run() }
  }
}

@MainActor
final class WorkspaceRuntime {
  enum Command: Sendable {
    case addProject(String)
    case validateDirectory(projectID: Int64, cwd: String)
    case removeProject(Int64)
    case refreshGit([Int64])
    case cachedChanges(Int64)
    case listChanges(Int64)
    case checkChange(Int64, UInt64, [UInt8])
    case previewChange(
      project: Int64, revision: UInt64, path: [UInt8], mode: WorkspaceFileDocument.Mode,
      previous: UInt64)
    case listHistory(preferredProject: Int64?, filter: String)
    case inspectRecovery(WorkspaceSnapshot.FinishedRun)
    case reopenSession(UUID?)
    case addProfile(String)
    case updateProfile(Int64, LaunchProfileForm.Field, String)
    case removeProfile(Int64)
    case setDefaultProfile(Int64)
    case createSession(projectID: Int64, cwd: String? = nil, profileID: Int64)
    case createPickedSession(
      projectID: Int64, cwd: String?, profileID: Int64, revision: UInt64, model: String,
      effort: String, directoryRequest: UInt64 = 0)
    case createTerminal(projectID: Int64, cwd: String?)
    case focus(UUID, recoverIfDormant: Bool)
    case confirmRecovery(UUID)
    case resolveLaunch(UInt64, Bool)
    case restartDaemon(generation: UInt64, aliveSessions: Int)
    case setVisible(UUID, Bool)
    case setAutoArchive(Bool)
    case finishExited([WorkspaceSnapshot.FinishedRun], reopen: Bool)
    case closeSession(UUID)
    case renameSession(UUID, String)
    case setAppActive(Bool)
    case setReader(WorkspaceSnapshot.Reading?)
    case setSubcallAlerts(Bool)
    case readSubcallWarning(parent: UUID, run: Int64, call: UInt64, version: UInt64)
    case setWindowVisible(Bool)
    case setCompanion(Bool, UInt8, CompanionReminders)
    case companionRecapShown(UInt32)
    case setSystemMetrics(Bool)
    case followSubcallLog(UInt64, WorkspaceSubcallStream)
    case followSubcallTimeline(UInt64, UInt64)
    case stopSubcallLog
  }
  typealias Completion = @MainActor @Sendable (Result<WorkspaceOutcome, WorkspaceError>) -> Void

  private let commands = DispatchQueue(label: "anyone.workspace-commands", qos: .userInitiated)

  private var handle: WorkspaceHandle?
  private(set) var terminalRuntime: TerminalRuntime?
  private(set) var snapshot: WorkspaceSnapshot?
  private var pending: [UInt64: Completion] = [:]
  private var excerpt: (request: UInt64, receive: @MainActor (WorkspaceExcerpt) -> Void)?
  private var observers: [UUID: (WorkspaceSnapshot) -> Void] = [:]
  private(set) var mouseModes: [UInt64: TerminalMouseMode] = [:]
  var terminalEvent: ((WorkspaceIO.Event) -> Void)?
  private(set) var daemonIncompatible = false
  var onDaemonCompatibilityChanged: (() -> Void)?
  var onLaunchReview: ((LaunchReview, @escaping @MainActor (Bool) -> Void) -> Void)?
  var onDiagnostic: ((WorkspaceDiagnostic) -> Void)?
  var onNotification: ((WorkspaceNotification) -> Void)?
  var onSubcallLog: ((WorkspaceSubcallLog) -> Void)?
  var onSubcallTimeline: ((WorkspaceSubcallTimeline) -> Void)?
  var onSystemMetrics: ((WorkspaceSnapshot.SystemMetrics) -> Void)?

  private init() {}

  static func open(
    home: URL? = nil, daemonURL: URL? = nil, refreshEnvironment: Bool = true,
    autoArchive: Bool = false, terminalStyle: TerminalStyle = TerminalStyle(),
    onDiagnostic: ((WorkspaceDiagnostic) -> Void)? = nil,
    onNotification: ((WorkspaceNotification) -> Void)? = nil
  ) async throws(WorkspaceError) -> WorkspaceRuntime {
    let workspace = WorkspaceRuntime()
    workspace.onDiagnostic = onDiagnostic
    workspace.onNotification = onNotification
    let io = TerminalEvents(
      dirty: { [weak workspace] in workspace?.receiveTerminalEvent(.dirty) },
      mouseMode: { [weak workspace] id, mode in
        workspace?.receiveTerminalEvent(.mouseMode(id, mode))
      },
      notice: { [weak workspace] id, notice in
        workspace?.receiveTerminalEvent(.notice(id, notice))
      })
    let events = WorkspaceCallbacks(io: io, commands: workspace.commands) {
      [weak workspace] in workspace?.receive($0)
    }
    let opened: Result<(WorkspaceHandle, TerminalRuntime?), WorkspaceError> = await onUtility {
      do throws(WorkspaceError) {
        let handle = try WorkspaceHandle(
          home: home, daemonURL: daemonURL, refreshEnvironment: refreshEnvironment,
          autoArchive: autoArchive, events: events)
        let terminal = anyone_workspace_runtime(handle.raw).map {
          TerminalRuntime(borrowing: $0, workspace: handle)
        }
        if let terminal, !terminalStyle.apply(to: terminal) {
          return .failure(WorkspaceError(status: AnyoneSystemError.rawValue, detail: "无法设置终端配色。"))
        }
        return .success((handle, terminal))
      } catch {
        return .failure(error)
      }
    }
    (workspace.handle, workspace.terminalRuntime) = try opened.get()
    return workspace
  }

  func observe(_ observer: @escaping (WorkspaceSnapshot) -> Void) -> UUID {
    let id = UUID()
    observers[id] = observer
    return id
  }

  func removeObserver(_ id: UUID) { observers.removeValue(forKey: id) }

  // Unlike a normal selection, a notification can wait for the first List.
  // Keep its command ID so a newer interaction can withdraw just this visit.
  func visitNotification(
    _ target: WorkspaceNotificationTarget,
    completed: @escaping @MainActor @Sendable (UInt64, Bool) -> Void
  ) -> UInt64? {
    guard let handle else { return nil }
    var request: UInt64 = 0
    let status = anyone_workspace_visit_notification_at(
      handle.raw, AnyoneUuid(bytes: target.session.uuid), target.runUS, target.subcall ?? 0,
      anyone_workspace_event_time(), &request)
    guard status == AnyoneOk.rawValue else { return nil }
    let id = request
    pending[id] = { result in
      completed(id, (try? result.get()) == .done)
    }
    return id
  }

  func withdrawNotification(_ visit: UInt64) {
    guard let handle else { return }
    var request: UInt64 = 0
    _ = anyone_workspace_withdraw_notification(handle.raw, visit, &request)
  }

  // Only enqueues an ID-checked read. On the main actor registration always
  // precedes delivery, even if the worker responds before this call returns.
  func readExcerpt(
    for session: WorkspaceSnapshot.Session,
    receive: @escaping @MainActor (WorkspaceExcerpt) -> Void
  ) -> UInt64? {
    guard let handle, session.canExcerpt, let core = session.coreID else { return nil }
    if let excerpt { withdrawExcerpt(excerpt.request) }
    var request: UInt64 = 0
    let status = anyone_workspace_read_excerpt(
      handle.raw, AnyoneUuid(bytes: session.id.uuid), session.runUS, core, &request)
    guard status == AnyoneOk.rawValue, request != 0 else { return nil }
    excerpt = (request, receive)
    return request
  }

  func excerptIsCurrent(_ request: UInt64) -> Bool {
    guard let handle, excerpt?.request == request else { return false }
    return anyone_workspace_excerpt_current(handle.raw, request)
  }

  func withdrawExcerpt(_ request: UInt64) {
    guard let handle, excerpt?.request == request else { return }
    excerpt = nil
    anyone_workspace_withdraw_excerpt(handle.raw, request)
  }

  func submit(_ command: Command, completion: Completion? = nil) {
    guard let handle else {
      completion?(.failure(.stopped))
      return
    }
    switch command {
    case .focus, .setAppActive, .setReader, .readSubcallWarning, .setWindowVisible, .setVisible:
      // The FFI call only enqueues. Post these events before IO can deliver
      // later activity with a timestamp between the UI event and enqueue.
      let (status, request) = handle.enqueue(command, eventTime: anyone_workspace_event_time())
      if let completion { register(status, request, completion) }
      return
    default: break
    }
    commands.async { [weak self] in
      let (status, request) = handle.enqueue(command)
      if let completion {
        DispatchQueue.main.async {
          if let self {
            self.register(status, request, completion)
          } else {
            completion(.failure(.stopped))
          }
        }
      }
    }
  }

  private func register(_ status: UInt32, _ request: UInt64, _ completion: @escaping Completion) {
    guard handle != nil else {
      completion(.failure(.stopped))
      return
    }
    if status == AnyoneOk.rawValue {
      pending[request] = completion
    } else {
      completion(.failure(WorkspaceError(status: status)))
    }
  }

  /// Stop all terminal users before closing. Dropping the workspace without
  /// explicit shutdown also disconnects once the last borrowed runtime ends.
  func shutdown() async {
    guard let handle else { return }
    if let excerpt { withdrawExcerpt(excerpt.request) }
    terminalRuntime = nil
    self.handle = nil
    terminalEvent = nil
    onDaemonCompatibilityChanged = nil
    onLaunchReview = nil
    observers.removeAll()
    onDiagnostic = nil
    onNotification = nil
    onSubcallLog = nil
    onSubcallTimeline = nil
    onSystemMetrics = nil
    let cancelled = pending
    pending.removeAll()
    for completion in cancelled.values { completion(.failure(.stopped)) }
    await withCheckedContinuation { done in
      commands.async {
        _ = anyone_workspace_close(handle.raw)
        done.resume()
      }
    }
  }

  private func receiveTerminalEvent(_ event: WorkspaceIO.Event) {
    switch event {
    case .notice(0, .daemonIncompatible):
      if !daemonIncompatible {
        daemonIncompatible = true
        onDaemonCompatibilityChanged?()
      }
      return
    case .mouseMode(let id, let mode):
      mouseModes[id] = mode
    case .dirty, .notice:
      break
    }
    terminalEvent?(event)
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
      let previous = self.snapshot
      self.snapshot = snapshot
      if daemonIncompatible {
        let previousIDs = Set(previous?.sessions.compactMap(\.coreID) ?? [])
        if snapshot.sessions.compactMap(\.coreID).contains(where: { !previousIDs.contains($0) }) {
          daemonIncompatible = false
          onDaemonCompatibilityChanged?()
        }
      }
      for observer in observers.values { observer(snapshot) }
    case .systemMetrics(let metrics):
      snapshot?.system = metrics
      onSystemMetrics?(metrics)
    case .excerpt(let request, let body):
      guard let excerpt, excerpt.request == request else { return }
      if case .ready = body, !excerptIsCurrent(request) { return }
      excerpt.receive(body)
    case .result(let id, let outcome):
      let completion = pending.removeValue(forKey: id)
      // Creation decisions belong to the originating window selection.
      // Recovery still follows the selected session's focus request.
      if case .success(.launchReview(_, let review)) = outcome, review.recovery != nil,
        let onLaunchReview
      {
        onLaunchReview(review) { [weak self] approved in
          guard let self else {
            completion?(.failure(.stopped))
            return
          }
          self.submit(.resolveLaunch(id, approved), completion: completion)
        }
      } else {
        completion?(outcome)
      }
    case .diagnostic(let diagnostic): onDiagnostic?(diagnostic)
    case .notification(let notification): onNotification?(notification)
    case .subcallLog(let log): onSubcallLog?(log)
    case .subcallTimeline(let view): onSubcallTimeline?(view)
    }
  }
}
