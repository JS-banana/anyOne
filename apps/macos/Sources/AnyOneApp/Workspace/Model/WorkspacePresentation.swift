import CAnyoneCore
import Foundation

struct WorkspaceSessionStatus: Equatable {
  let text: String
  let tone: Theme.Tone
  let hollow: Bool
  let running: Bool
  let needsInput: Bool
  let failed: Bool
  let unreadResult: Bool
  let ready: Bool

  init(_ lifecycle: UInt32, unread: Bool = false) {
    failed = lifecycle == AnyoneError.rawValue
    running = lifecycle == AnyoneRunning.rawValue
    unreadResult = unread && lifecycle == AnyoneReady.rawValue
    ready = !unread && lifecycle == AnyoneReady.rawValue
    needsInput =
      lifecycle == AnyoneWaitingPermission.rawValue
      || lifecycle == AnyoneWaitingQuestion.rawValue || lifecycle == AnyoneWaitingAuth.rawValue
    (text, tone, hollow) =
      switch lifecycle {
      case AnyoneStarting.rawValue: ("启动中", Theme.neutral, false)
      case AnyoneRunning.rawValue: ("运行中", Theme.running, false)
      case AnyoneWaitingPermission.rawValue: ("等你确认权限", Theme.amber, false)
      case AnyoneWaitingQuestion.rawValue: ("等你回答提问", Theme.amber, false)
      case AnyoneWaitingAuth.rawValue: ("等你登录", Theme.amber, false)
      case AnyoneReady.rawValue:
        unreadResult ? ("已完成 · 未读", Theme.success, false) : ("就绪", Theme.ready, false)
      case AnyoneError.rawValue: ("错误", Theme.error, false)
      case AnyoneExited.rawValue: ("已退出", Theme.muted, false)
      case AnyoneDormant.rawValue: ("休眠", Theme.muted, true)
      case AnyoneClosing.rawValue: ("关闭中", Theme.neutral, false)
      default: ("未知状态", Theme.muted, false)
      }
  }
}

extension WorkspaceSnapshot.Session {
  var activeModel: String? {
    if agentKind == "shell" && shellAgent == nil { return nil }
    if let model = usage.observedModel, !model.isEmpty { return model }
    return agentKind == "shell" ? nil : model
  }

  var modelSummary: String? {
    guard agentKind != "shell" || shellAgent != nil else { return nil }
    let level = [usage.observedEffort, agentKind == "shell" ? nil : effort]
      .compactMap { $0 }.first { !$0.isEmpty }
    let badge = AgentAppearance.effortBadge(kind: displayedAgent, model: activeModel, effort: level)
    let name = AgentAppearance.displayedModel(activeModel, showing: badge)
    let parts = [name, badge].compactMap { $0 }.filter { !$0.isEmpty }
    return parts.isEmpty ? nil : parts.joined(separator: " · ")
  }
}

// The launch path is stable even if a shell later changes directory.
struct WorkspaceDirectory: Equatable, Sendable {
  let projectID: Int64
  let root: String
  let path: String
  let isRoot: Bool

  init?(
    project: WorkspaceSnapshot.Project, session: WorkspaceSnapshot.Session?,
    rootAliases: Set<UUID> = [], launchDirectory: String? = nil
  ) {
    if let session, session.projectID != project.id { return nil }
    let path = session?.cwd ?? launchDirectory ?? project.root
    guard path.hasPrefix("/"), !path.contains("\0") else { return nil }
    projectID = project.id
    root = project.root
    self.path = path
    isRoot =
      path.utf8.elementsEqual(root.utf8) || session.map { rootAliases.contains($0.id) } == true
  }

  // Called on a utility queue only. Keep the original spelling for actions.
  func refersToRoot() -> Bool {
    let project = URL(filePath: root, directoryHint: .isDirectory).resolvingSymlinksInPath()
    let directory = URL(filePath: path, directoryHint: .isDirectory).resolvingSymlinksInPath()
    var relationship = FileManager.URLRelationship.other
    do {
      try FileManager.default.getRelationship(
        &relationship, ofDirectoryAt: project, toItemAt: directory)
      return relationship == .same
    } catch {
      return false
    }
  }

  var description: String {
    (isRoot ? "项目根目录 " : "会话启动目录 ") + Self.display(path)
  }

  var label: String? {
    guard !isRoot else { return nil }
    let prefix = root == "/" ? "/" : root + "/"
    if path.utf8.starts(with: prefix.utf8), path.utf8.count > prefix.utf8.count {
      return Self.display(String(decoding: path.utf8.dropFirst(prefix.utf8.count), as: UTF8.self))
    }
    // Sibling checkouts often share a leaf name. Keep its parent as well.
    if path == "/" { return path }
    return Self.display(path.split(separator: "/").suffix(2).joined(separator: "/"))
  }

  // A root alias can be confirmed while the menu is tracking. Its commands
  // are still valid if the exact project and original path haven't changed.
  func hasSameDestination(as other: Self) -> Bool {
    projectID == other.projectID && root.utf8.elementsEqual(other.root.utf8)
      && path.utf8.elementsEqual(other.path.utf8)
  }

  static func == (lhs: Self, rhs: Self) -> Bool {
    lhs.isRoot == rhs.isRoot && lhs.hasSameDestination(as: rhs)
  }

  static func display(_ path: String) -> String {
    path.replacingOccurrences(of: "\\", with: "\\\\")
      .replacingOccurrences(of: "\n", with: "\\n")
      .replacingOccurrences(of: "\r", with: "\\r")
      .replacingOccurrences(of: "\t", with: "\\t")
  }
}

// Continuing a conversation can replace the run without removing the row.
// Only a check for this binding and run may confirm a root alias.
struct WorkspaceDirectoryChecks {
  struct Request: Sendable {
    let directory: WorkspaceDirectory
    let coreID: UInt64?
    let finishedRunUS: Int64
    let token = UUID()
  }

  private var current: [UUID: Request] = [:]
  private(set) var rootAliases: Set<UUID> = []

  mutating func update(_ snapshot: WorkspaceSnapshot) -> [UUID: Request] {
    let projects = Dictionary(uniqueKeysWithValues: snapshot.projects.map { ($0.id, $0) })
    var checks: [UUID: Request] = [:]
    var pending: [UUID: Request] = [:]
    for session in snapshot.sessions {
      guard let project = projects[session.projectID],
        let directory = WorkspaceDirectory(project: project, session: session),
        !directory.isRoot
      else { continue }
      if let previous = current[session.id], previous.directory == directory,
        previous.coreID == session.coreID, previous.finishedRunUS == session.finishedRunUS
      {
        checks[session.id] = previous
      } else {
        let request = Request(
          directory: directory, coreID: session.coreID, finishedRunUS: session.finishedRunUS)
        checks[session.id] = request
        pending[session.id] = request
        rootAliases.remove(session.id)
      }
    }
    current = checks
    rootAliases.formIntersection(checks.keys)
    return pending
  }

  mutating func accept(_ aliases: [UUID: Request]) -> Bool {
    let verified = aliases.filter { current[$0.key]?.token == $0.value.token }
    rootAliases.formUnion(verified.keys)
    return !verified.isEmpty
  }
}

enum WorkspacePresentation {
  /// The default preset of the locally selected agent kind, otherwise the
  /// core's fallback. Callers pass the kind they hold now, not a pending one.
  static func defaultProfile(
    for agent: String?, profiles: [WorkspaceSnapshot.Profile], fallback: Int64?
  ) -> WorkspaceSnapshot.Profile? {
    profiles.first { $0.isDefault && $0.agentKind == agent }
      ?? profiles.first { $0.id == fallback }
  }

  static func numberedSession(_ number: Int, in sessions: [UUID]) -> UUID? {
    guard (1...9).contains(number), number <= sessions.count else { return nil }
    return sessions[number - 1]
  }

  static func cycle(_ sessions: [UUID], from selected: UUID?, by offset: Int) -> UUID? {
    guard !sessions.isEmpty else { return nil }
    guard let selected, let index = sessions.firstIndex(of: selected) else {
      return offset > 0 ? sessions.first : sessions.last
    }
    let count = sessions.count
    return sessions[(index + offset % count + count) % count]
  }

  enum CloseAction: Equatable {
    case archive
    case confirm(running: Int)

    var title: String {
      switch self {
      case .archive: "移入历史"
      case .confirm: "关闭会话…"
      }
    }
  }

  static func runningSubcalls(_ calls: [WorkspaceSnapshot.Subcall], extra: Int) -> Int {
    calls.lazy.filter(\.isRunning).count + extra
  }

  static func closeAction(
    for session: WorkspaceSnapshot.Session, calls: [WorkspaceSnapshot.Subcall]
  ) -> CloseAction? {
    guard !session.verifyingExit, session.lifecycle != AnyoneClosing.rawValue,
      !(session.displaced && session.finishedRunUS > 0)
    else { return nil }
    // A child can outlive the leader and still receive the group's close signals.
    let running = runningSubcalls(calls, extra: session.extraRunningSubcalls)
    return isLive(session) || session.remainingProcesses || running > 0
      ? .confirm(running: running) : .archive
  }

  static func isExited(_ session: WorkspaceSnapshot.Session) -> Bool {
    session.lifecycle == AnyoneExited.rawValue
      || (session.lifecycle == AnyoneError.rawValue
        && (session.exitCode != nil || session.exitSignal != nil))
  }

  static func isLive(_ session: WorkspaceSnapshot.Session) -> Bool {
    switch session.lifecycle {
    case AnyoneStarting.rawValue, AnyoneRunning.rawValue, AnyoneReady.rawValue,
      AnyoneWaitingPermission.rawValue, AnyoneWaitingQuestion.rawValue, AnyoneWaitingAuth.rawValue:
      true
    case AnyoneError.rawValue:
      !isExited(session)
    default:
      false
    }
  }

  static func canVisitActivity(_ session: WorkspaceSnapshot.Session) -> Bool {
    !session.displaced && (isLive(session) || isExited(session))
  }

  static func canReattach(_ session: WorkspaceSnapshot.Session) -> Bool {
    !session.displaced
      && (isLive(session) || session.exitCode != nil || session.exitSignal != nil
        || (isExited(session) && session.lastError == nil))
  }

  struct Banner: Equatable {
    enum Recovery: String {
      case resume = "恢复"
      case retry = "重试"
      case confirm = "仍然恢复"
      case choosePreset = "选择预设…"
      case inspect = "检查原因…"
    }
    let text: String
    var closeAction: CloseAction?
    var recovery: Recovery?
    var replayCoreID: UInt64?
  }

  static func banner(
    for session: WorkspaceSnapshot.Session?, calls: [WorkspaceSnapshot.Subcall] = [],
    workspaceFailure: String? = nil, failure: WorkspaceError? = nil,
    notice: TerminalNotice? = nil
  ) -> Banner? {
    let action = session.flatMap { isExited($0) ? closeAction(for: $0, calls: calls) : nil }
    if let workspaceFailure { return Banner(text: workspaceFailure, closeAction: action) }
    guard let session, !session.verifyingExit else { return nil }
    if session.lifecycle == AnyoneDormant.rawValue {
      if session.adopted {
        return Banner(
          text: "已接回的进程不再可用，原启动参数无法核实", recovery: .choosePreset)
      }
      let action: Banner.Recovery
      if session.recoveryConfirmation {
        action = .confirm
      } else if failure?.status == AnyoneLaunchError.rawValue
        || failure?.status == AnyoneRecoveryCwdUnavailable.rawValue
      {
        action = .inspect
      } else {
        action = failure != nil || session.lastError != nil ? .retry : .resume
      }
      return Banner(
        text: session.lastError ?? failure?.message ?? "守护进程重启过，这个会话需要恢复",
        recovery: action)
    }
    if let notice, isLive(session), !session.displaced,
      notice == .inputFull || notice == .inputRejected || notice == .pasteUnavailable
    {
      return Banner(text: notice.rawValue)
    }
    if let error = session.lastError, !error.isEmpty {
      return Banner(text: error, closeAction: action)
    }
    if isExited(session) {
      let exit: String
      if let signal = session.exitSignal {
        exit = "已退出 · 信号 \(signal)"
      } else if let code = session.exitCode {
        exit = "已退出 · 退出码 \(code)"
      } else {
        exit = "会话已退出"
      }
      let text = failure.map { "\(exit) · 无法回看：\($0.message)" } ?? exit
      return Banner(text: text, closeAction: action)
    }
    if session.displaced || notice == .detached {
      return Banner(text: TerminalNotice.detached.rawValue)
    }
    if let failure { return Banner(text: failure.message) }
    if let notice { return Banner(text: notice.rawValue) }
    if isLive(session) {
      guard let id = session.coreID else { return Banner(text: "正在连接，暂时无法输入") }
      switch session.replay {
      case AnyoneReplayTruncated.rawValue:
        return Banner(text: "已接回原进程，仅保留最近输出", replayCoreID: id)
      case AnyoneReplayComplete.rawValue:
        return Banner(
          text: session.adopted ? "已接回原进程，原启动参数无法核实" : "已接回原进程",
          replayCoreID: id)
      default: break
      }
    }
    return nil
  }

  static func title(_ session: WorkspaceSnapshot.Session) -> String {
    title(
      session.title, agent: session.displayedAgent,
      createdAt: session.shellAgent == nil ? session.createdAt : nil)
  }

  static func title(_ title: String?, agent: String, createdAt: Date?) -> String {
    if let title, !title.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { return title }
    let name = AgentAppearance.name(agent)
    guard agent != "shell", let createdAt else { return name }
    return name + " · " + localTime(createdAt)
  }

  static func localTime(_ date: Date) -> String {
    let clock = Calendar.current.dateComponents([.hour, .minute], from: date)
    return String(format: "%02d:%02d", clock.hour ?? 0, clock.minute ?? 0)
  }

  static func relativeTime(since date: Date, now: Date) -> String {
    let seconds = now.timeIntervalSince(date)
    if seconds < 60 { return "刚刚" }
    if seconds < 3_600 { return "\(Int(seconds / 60)) 分钟" }
    if seconds < 86_400 { return "\(Int(seconds / 3_600)) 小时" }
    return "\(Int(seconds / 86_400)) 天"
  }

  enum SubcallWarning: Int, Comparable {
    case noFinalOutput, waitingStdin, log

    static func < (lhs: Self, rhs: Self) -> Bool { lhs.rawValue < rhs.rawValue }

    var tone: Theme.Tone { self == .log ? Theme.error : Theme.warning }

    func message(line: String?, keyword: String? = nil) -> String {
      let observation = self == .waitingStdin ? "管道未关闭，45 秒无输出，可能在等输入" : summaryReason
      guard let keyword else { return self == .log ? line ?? summaryReason : observation }
      let cause = "日志命中「\(keyword)」"
      let heading = self == .log ? cause : "\(observation) · \(cause)"
      return line.map { "\(heading)\n\($0)" } ?? heading
    }

    var shortReason: String {
      switch self {
      case .log: "日志告警"
      case .waitingStdin: "可能在等输入"
      case .noFinalOutput: "无最终输出"
      }
    }

    var summaryReason: String {
      switch self {
      case .log: "日志含告警关键词"
      case .waitingStdin: "可能在等待标准输入"
      case .noFinalOutput: "结束但没有最终输出"
      }
    }
  }

  struct SubcallSummary: Equatable {
    let statusText: String
    let warning: SubcallWarning?
    let warningSource: String?
    let canExpand: Bool

    var text: String { statusText + sourceSuffix }

    var accessibilityWarning: String? {
      warning.map { "告警：\($0.summaryReason)\(sourceSuffix)" }
    }

    private var sourceSuffix: String { warningSource.map { "；\($0)" } ?? "" }
  }

  static func subcallWarning(_ call: WorkspaceSnapshot.Subcall) -> SubcallWarning? {
    switch call.warning {
    case AnyoneSubcallWarningLog.rawValue: .log
    case AnyoneSubcallWarningWaitingStdin.rawValue: .waitingStdin
    case AnyoneSubcallWarningNoFinalOutput.rawValue: .noFinalOutput
    default: nil
    }
  }

  static func pendingSubcallWarning(_ call: WorkspaceSnapshot.Subcall) -> SubcallWarning? {
    call.pendingWarning == 0 ? nil : subcallWarning(call)
  }

  static func subcallSummary(
    _ calls: [WorkspaceSnapshot.Subcall], extraRunning: Int, now: Date
  ) -> SubcallSummary? {
    guard !calls.isEmpty || extraRunning > 0 else { return nil }
    let running = calls.filter(\.isRunning)
    let count = running.count + extraRunning
    let warning = calls.compactMap(pendingSubcallWarning).max()
    let prefix = warning == .log ? "⚠ ↳ " : "↳ "
    let status = count > 0 ? "\(count) 个子调用运行中" : "子调用已结束"
    let listed = count > 0 ? running : calls
    let shown = listed.prefix(2)
    var details = shown.map {
      "\(subcallName($0, includeEffort: false)) \(subcallDuration($0, now: now))"
    }
    if listed.count > 2 { details.append("…") }
    if !listed.isEmpty, extraRunning > 0 { details.append("等 \(extraRunning) 个") }
    if listed.isEmpty, !calls.isEmpty { details.append("未列出") }
    let suffix = details.isEmpty ? "" : "（\(details.joined(separator: "，"))）"
    return SubcallSummary(
      statusText: "\(prefix)\(status)\(suffix)", warning: warning,
      warningSource: warning.flatMap { unlistedWarningSource($0, in: calls, shown: shown) },
      canExpand: !calls.isEmpty)
  }

  private static func unlistedWarningSource(
    _ warning: SubcallWarning, in calls: [WorkspaceSnapshot.Subcall],
    shown: ArraySlice<WorkspaceSnapshot.Subcall>
  ) -> String? {
    let shownIDs = Set(shown.map(\.id))
    let unlisted = calls.filter {
      !shownIDs.contains($0.id) && pendingSubcallWarning($0) == warning
    }
    guard !unlisted.isEmpty else { return nil }
    let ended = unlisted.filter { !$0.isRunning }
    let running = unlisted.count - ended.count
    var sources: [String] = []
    if ended.count == 1, let call = ended.first { sources.append("已结束的 \(call.agentKind) 有告警") }
    if ended.count > 1 { sources.append("另有 \(ended.count) 个已结束的调用有告警") }
    if running > 0 { sources.append("另有 \(running) 个调用有告警") }
    return sources.joined(separator: "；")
  }

  static func subcallName(
    _ call: WorkspaceSnapshot.Subcall, includeAgent: Bool = true, includeEffort: Bool = true,
    observedModel: String? = nil, observedEffort: String? = nil
  ) -> String {
    let model = observedModel ?? call.model
    let effort = AgentAppearance.effortBadge(
      kind: call.agentKind, model: model,
      effort: includeEffort ? observedEffort ?? call.effort : nil)
    return [
      includeAgent ? call.agentKind : nil, AgentAppearance.displayedModel(model, showing: effort),
      effort,
    ]
    .compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: " · ")
  }

  static func subcallDuration(_ call: WorkspaceSnapshot.Subcall, now: Date) -> String {
    let seconds = Int(max(0, (call.endedAt ?? now).timeIntervalSince(call.startedAt)))
    if seconds < 60 { return "\(seconds)s" }
    if seconds < 3_600 { return "\(seconds / 60)m" }
    if seconds < 86_400 { return "\(seconds / 3_600)h \(seconds % 3_600 / 60)m" }
    return "\(seconds / 86_400)d \(seconds % 86_400 / 3_600)h"
  }

  static func subcallCPU(_ call: WorkspaceSnapshot.Subcall) -> String {
    let seconds = Double(call.cpuNS) / 1_000_000_000
    return "CPU \(seconds.formatted(.number.precision(.fractionLength(1))))s"
  }

  static func subcallStatus(_ call: WorkspaceSnapshot.Subcall) -> String {
    call.isRunning ? "运行中" : "已结束"
  }
}

/// The core supplies the verified edges. Keep siblings in discovery order,
/// even when their parent first appeared after them in a later snapshot.
struct SubcallBranch: Identifiable {
  let call: WorkspaceSnapshot.Subcall
  let children: [Self]
  var id: UInt64 { call.id }

  static func forest(_ calls: [WorkspaceSnapshot.Subcall]) -> [Self] {
    let children = Dictionary(grouping: calls, by: \.parentID)
    var seen = Set<UInt64>()
    func group(_ members: [WorkspaceSnapshot.Subcall]) -> [Self] {
      members.compactMap { call in
        guard seen.insert(call.id).inserted else { return nil }
        let nested = children[call.id]?.filter { $0.session == call.session } ?? []
        return Self(call: call, children: group(nested))
      }
    }
    let roots = group(children[nil] ?? [])
    return roots + group(calls)
  }
}

struct WorkspaceSidebarContent: Equatable {
  // A conversation can be relaunched under the same UUID. Activity rows
  // and back navigation also pin the dispatch while attachment is pending.
  struct Run: Equatable {
    let id: UUID
    let runUS: Int64
    let coreID: UInt64?
    let finishedRunUS: Int64

    init(_ session: WorkspaceSnapshot.Session) {
      id = session.id
      runUS = session.runUS
      coreID = session.coreID
      finishedRunUS = session.finishedRunUS
    }
  }

  struct Group: Equatable, Identifiable {
    let id: Int64
    let name: String
    let root: String
    let collapsed: Bool
    let git: WorkspaceGitSummary
    let sessions: [Row]
    var parentHint: String?

    var finishedRuns: [WorkspaceSnapshot.FinishedRun] { sessions.compactMap(\.archivableRun) }

    var runningSubcalls: Int { sessions.reduce(0) { $0 + $1.runningSubcalls } }

    var alerts: [String] {
      sessions.flatMap { row in
        row.alerts.map { "\(row.title) · \($0)" }
      }
    }

    var warning: WorkspacePresentation.SubcallWarning? {
      sessions.compactMap(\.warning).max()
    }
  }

  struct Row: Equatable, Identifiable {
    let run: Run
    var id: UUID { run.id }
    let title: String
    let agent: String
    let status: WorkspaceSessionStatus
    let closeTitle: String?
    let unread: Bool
    let model: String?
    let directory: WorkspaceDirectory?
    let lastActive: Date
    let subcalls: [WorkspaceSnapshot.Subcall]
    let extraRunningSubcalls: Int
    let isDefault: Bool
    let reason: Activity.Reason?
    var activity: Activity.Kind? { reason?.kind }
    var shortModel: String?
    var checkoutLabel: String?
    var inShell = false
    var hasExited = false
    var displaced = false
    var archivableRun: WorkspaceSnapshot.FinishedRun?
    var errorDetail: String?

    func activityTarget(in filter: Activity.Kind? = nil) -> Activity.Target {
      if case .warning(let id, _) = reason, filter == nil || filter == .waiting {
        return .init(run: run, subcall: id)
      }
      return .init(run: run, subcall: nil)
    }

    func activityDetail(_ kind: Activity.Kind) -> String {
      switch kind {
      case .waiting:
        switch reason {
        case .error(let detail): return detail
        case .warning(_, let warning):
          let count = warningCount
          return "子调用" + warning.shortReason + (count > 1 ? " · 共 \(count) 条" : "")
        default: return status.text
        }
      case .completed:
        let count = runningSubcalls
        return count > 0 ? "本轮结束 · \(count) 个子调用运行中" : "本轮结束 · 未读"
      case .working:
        return status.running ? status.text : "子调用运行中"
      }
    }

    var directoryLabel: String? {
      guard let directory else { return nil }
      if directory.isRoot && agent == "shell" {
        return WorkspaceDirectory.display(String(directory.path.split(separator: "/").last ?? "/"))
      }
      return directory.label
    }

    var runningSubcalls: Int {
      WorkspacePresentation.runningSubcalls(subcalls, extra: extraRunningSubcalls)
    }
    var endedSubcalls: Int { subcalls.count + extraRunningSubcalls - runningSubcalls }
    var warningCount: Int {
      subcalls.lazy.filter { WorkspacePresentation.pendingSubcallWarning($0) != nil }.count
    }
    var warning: WorkspacePresentation.SubcallWarning? {
      subcalls.compactMap(WorkspacePresentation.pendingSubcallWarning).max()
    }

    func callName(_ call: WorkspaceSnapshot.Subcall) -> String {
      let repeated = subcalls.contains { $0.id != call.id && $0.agentKind == call.agentKind }
      return repeated ? "\(call.agentKind) · PID \(call.pid)" : call.agentKind
    }

    func callDetails(_ call: WorkspaceSnapshot.Subcall, now: Date) -> [String] {
      [
        WorkspacePresentation.subcallName(call), "PID \(call.pid)", call.parentLabel(in: subcalls),
        call.cwd,
        WorkspacePresentation.subcallDuration(call, now: now),
        WorkspacePresentation.subcallCPU(call), WorkspacePresentation.subcallStatus(call),
        WorkspacePresentation.subcallWarning(call).map {
          call.pendingWarning == 0 ? "\($0.summaryReason)（已查看）" : $0.summaryReason
        },
      ].compactMap { $0 }.filter { !$0.isEmpty }
    }

    var alerts: [String] {
      subcalls.compactMap { call in
        guard let warning = WorkspacePresentation.pendingSubcallWarning(call) else { return nil }
        return
          "\(callName(call)) · \(WorkspacePresentation.subcallStatus(call)) · \(warning.shortReason)"
      }
    }
  }

  struct Activity: Equatable {
    static let counterOrder: [Kind] = [.waiting, .working, .completed]

    struct Target: Equatable {
      let run: Run
      let subcall: UInt64?
    }

    enum Reason: Equatable {
      case request
      case error(String)
      case warning(UInt64, WorkspacePresentation.SubcallWarning)
      case completed, working

      var kind: Kind {
        switch self {
        case .request, .error, .warning: .waiting
        case .completed: .completed
        case .working: .working
        }
      }
    }

    struct Badge: Equatable {
      let kind: Kind
      let count: Int
      var label: String { "\(count) \(kind.rawValue)" }
      var text: String { count > 99 ? "99+ \(kind.rawValue)" : label }
    }

    enum Kind: String, CaseIterable {
      case waiting = "待处理"
      case completed = "未读"
      case working = "运行中"

      var tint: Theme.Tone {
        switch self {
        case .waiting: Theme.amber
        case .completed: Theme.success
        case .working: Theme.highlight
        }
      }
    }

    let waiting: [UUID]
    let working: [UUID]
    let completed: [UUID]
    let ordered: [UUID]
    let selected: UUID?

    subscript(kind: Kind) -> [UUID] {
      switch kind {
      case .waiting: waiting
      case .completed: completed
      case .working: working
      }
    }

    var badges: [Badge] {
      Kind.allCases.compactMap { kind in
        self[kind].isEmpty ? nil : Badge(kind: kind, count: self[kind].count)
      }
    }

    var next: UUID? { next(after: selected) }

    func next(after current: UUID?) -> UUID? {
      guard let next = WorkspacePresentation.cycle(ordered, from: current, by: 1),
        next != current
      else { return nil }
      return next
    }

    func contains(_ id: UUID) -> Bool { ordered.contains(id) }
  }

  let activity: Activity
  let bridge: [BridgePoint]
  let groups: [Group]
  let visibleSessions: [UUID]
  let duplicatePositions: [UUID: Int]
  let selected: UUID?
  let selectedProjectID: Int64?
  let daemonOutdated: Bool
  let daemonUpdating: Bool
  let daemonAliveSessionsValid: Bool

  init(
    snapshot: WorkspaceSnapshot? = nil, collapsed: Set<Int64> = [], selected: UUID? = nil,
    showCompanion: Bool = true, rootAliases: Set<UUID> = []
  ) {
    self.selected = selected
    daemonOutdated = snapshot?.daemonOutdated ?? false
    daemonUpdating = snapshot?.daemonUpdating ?? false
    daemonAliveSessionsValid = snapshot?.daemonAliveSessionsValid ?? false
    let rows = Dictionary(grouping: snapshot?.sessions ?? [], by: \.projectID)
    let names = Dictionary(grouping: snapshot?.projects ?? [], by: \.name)
    var requests: [UUID] = []
    var errors: [UUID] = []
    var warnings: [UUID] = []
    var working: [UUID] = []
    var completed: [UUID] = []
    let defaults = Set((snapshot?.profiles ?? []).filter(\.isDefault).map(\.id))
    let current = snapshot?.sessions.first { $0.id == selected }
    selectedProjectID = current?.projectID
    groups = (snapshot?.projects ?? []).map { project in
      var git = project.git
      if let current, current.projectID == project.id,
        let directory = WorkspaceDirectory(
          project: project, session: current, rootAliases: rootAliases),
        !git.matches(directory)
      {
        // The UI can switch before the core processes focus. Never borrow
        // another checkout's numbers while waiting for that snapshot.
        git = .init(cwd: current.cwd, refreshing: true)
      }
      let projectRows = rows[project.id] ?? []
      // Shorten the common sibling-worktree case only when the leaf identifies
      // exactly one launch directory. Paths in actions and help stay untouched.
      var leaves: [String: Set<Data>] = [:]
      for row in projectRows where !row.cwd.utf8.elementsEqual(project.root.utf8) {
        if let leaf = row.cwd.split(separator: "/").last {
          leaves[String(leaf), default: []].insert(Data(row.cwd.utf8))
        }
      }
      let duplicate = names[project.name, default: []].count > 1
      let parent = project.root.split(separator: "/").dropLast().suffix(2).joined(separator: "/")
      return Group(
        id: project.id, name: project.name, root: project.root,
        collapsed: collapsed.contains(project.id),
        git: git,
        sessions: projectRows.map { session in
          let status = WorkspaceSessionStatus(session.displayedStatus, unread: session.unread)
          let error: String?
          if !status.failed {
            error = nil
          } else if let signal = session.exitSignal {
            error = "已退出 · 信号 \(signal)"
          } else if let code = session.exitCode {
            error = "已退出 · 退出码 \(code)"
          } else {
            error = session.coreID == nil ? "程序报错" : "运行中报错"
          }
          let calls = snapshot?.subcallsBySession[session.id] ?? []
          var reason: Activity.Reason?
          if WorkspacePresentation.canVisitActivity(session) {
            // Counters can overlap. The combined list and keyboard shortcut
            // use the most urgent active reason, once per parent.
            if status.running || session.extraRunningSubcalls > 0
              || calls.contains(where: \.isRunning)
            {
              working.append(session.id)
              reason = .working
            }
            if status.unreadResult {
              completed.append(session.id)
              reason = .completed
            }
            if status.needsInput {
              requests.append(session.id)
              reason = .request
            } else if let error, session.unread {
              errors.append(session.id)
              reason = .error(error)
            } else {
              for call in calls {
                guard let warning = WorkspacePresentation.pendingSubcallWarning(call) else {
                  continue
                }
                warnings.append(session.id)
                reason = .warning(call.id, warning)
                break
              }
            }
          }
          let close = WorkspacePresentation.closeAction(for: session, calls: calls)
          let title = WorkspacePresentation.title(session)
          let directory = WorkspaceDirectory(
            project: project, session: session, rootAliases: rootAliases)
          let leaf =
            directory?.isRoot == true
            ? nil : session.cwd.split(separator: "/").last.map(String.init)
          let compact = leaf.flatMap {
            leaves[$0]?.count == 1 ? WorkspaceDirectory.display($0) : nil
          }
          return Row(
            run: Run(session), title: title,
            agent: session.displayedAgent,
            status: status,
            closeTitle: close?.title,
            unread: session.unread,
            model: session.modelSummary,
            directory: directory,
            lastActive: session.lastActiveAt,
            subcalls: calls,
            extraRunningSubcalls: session.extraRunningSubcalls,
            isDefault: session.shellAgent == nil
              && session.profileID.map(defaults.contains) == true,
            reason: reason,
            shortModel: AgentAppearance.displayedModel(
              session.activeModel, showing: session.usage.observedEffort ?? session.effort
            )
            .map { AgentAppearance.modelName($0, agent: session.displayedAgent) },
            checkoutLabel: directory?.label.map { compact ?? $0 },
            inShell: session.shellAgent != nil, hasExited: session.finishedRunUS > 0,
            displaced: session.displaced,
            archivableRun: close == .archive ? session.finishedRun : nil, errorDetail: error)
        }, parentHint: duplicate ? WorkspaceDirectory.display(parent.isEmpty ? "/" : parent) : nil)
    }
    bridge = showCompanion ? groups.map(BridgePoint.init) : []
    let waiting = requests + errors + warnings
    var seen = Set<UUID>()
    let ordered = (waiting + completed + working).filter { seen.insert($0).inserted }
    activity = Activity(
      waiting: waiting, working: working, completed: completed, ordered: ordered, selected: selected
    )

    // Only identical titles within a project need a hint. Its position is
    // the one used by the window's shortcuts, never part of the saved name.
    var visible: [UUID] = []
    var repeated: [UUID: Int] = [:]
    for group in groups where !group.collapsed {
      let counts = Dictionary(group.sessions.map { ($0.title, 1) }, uniquingKeysWith: +)
      for row in group.sessions {
        visible.append(row.id)
        if counts[row.title, default: 0] > 1 { repeated[row.id] = visible.count }
      }
    }
    visibleSessions = visible
    duplicatePositions = repeated
  }

  func closeContext(for id: UUID) -> String {
    if let number = duplicatePositions[id] { return "第 \(number) 个会话" }
    for group in groups where group.collapsed {
      if let index = group.sessions.firstIndex(where: { $0.id == id }) {
        return "「\(group.name)」中的第 \(index + 1) 个会话"
      }
    }
    return ""
  }

  func positionHint(for id: UUID) -> (label: String, help: String)? {
    guard let number = duplicatePositions[id] else { return nil }
    let position = "第 \(number) 个可见会话"
    guard WorkspacePresentation.numberedSession(number, in: visibleSessions) == id else {
      return ("#\(number)", position)
    }
    let key = "⌘\(number)"
    return (key, "\(position)，按 \(key) 切换")
  }

  var hasVisibleRunningSubcalls: Bool {
    groups.contains { group in
      !group.collapsed && group.sessions.contains { $0.subcalls.contains(where: \.isRunning) }
    }
  }
}
