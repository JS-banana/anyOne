import CAnyoneCore
import Foundation

struct WorkspaceSessionStatus: Equatable {
  let text: String
  let rgb: UInt32
  let hollow: Bool

  init(_ lifecycle: UInt32) {
    let neutral: UInt32 = 0xa3b0c4
    let gray: UInt32 = 0x858c9c
    let orange: UInt32 = 0xf4ac65
    (text, rgb, hollow) =
      switch lifecycle {
      case AnyoneStarting.rawValue: ("启动中", neutral, false)
      case AnyoneRunning.rawValue: ("运行中", 0x78aaff, false)
      case AnyoneWaitingPermission.rawValue: ("等你确认权限", orange, false)
      case AnyoneWaitingQuestion.rawValue: ("等你回答提问", orange, false)
      case AnyoneWaitingAuth.rawValue: ("等你登录", orange, false)
      case AnyoneReady.rawValue: ("就绪", 0x9acb84, false)
      case AnyoneError.rawValue: ("错误", 0xf38b89, false)
      case AnyoneExited.rawValue: ("已退出", gray, false)
      case AnyoneDormant.rawValue: ("休眠", gray, true)
      case AnyoneClosing.rawValue: ("关闭中", neutral, false)
      default: ("未知状态", gray, false)
      }
  }
}

enum WorkspacePresentation {
  static func defaultProfile(
    for agent: String?, profiles: [WorkspaceSnapshot.Profile]
  ) -> WorkspaceSnapshot.Profile? {
    profiles.first { $0.isDefault && $0.agentKind == (agent ?? "claude") }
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

  static func canClose(_ lifecycle: UInt32) -> Bool { lifecycle != AnyoneClosing.rawValue }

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

  static func canReattach(_ session: WorkspaceSnapshot.Session) -> Bool {
    !session.displaced
      && (isLive(session) || session.exitCode != nil || session.exitSignal != nil
        || (isExited(session) && session.lastError == nil))
  }

  struct Banner: Equatable {
    let text: String
    var canClose = false
    var canRecover = false
    var recoveryConfirmation = false
  }

  static func banner(
    for session: WorkspaceSnapshot.Session?, failure: WorkspaceError? = nil,
    notice: TerminalNotice? = nil
  ) -> Banner? {
    guard let session else { return nil }
    if session.lifecycle == AnyoneDormant.rawValue {
      return Banner(
        text: session.lastError ?? failure?.message ?? "守护进程重启过，这个会话需要恢复",
        canRecover: true, recoveryConfirmation: session.recoveryConfirmation)
    }
    let exited = isExited(session)
    if let error = session.lastError, !error.isEmpty {
      return Banner(text: error, canClose: exited)
    }
    if exited {
      let exit: String
      if let signal = session.exitSignal {
        exit = "已退出 · 信号 \(signal)"
      } else if let code = session.exitCode {
        exit = "已退出 · 退出码 \(code)"
      } else {
        exit = "会话已退出"
      }
      let text = failure.map { "\(exit) · 无法回看：\($0.message)" } ?? exit
      return Banner(text: text, canClose: true)
    }
    if session.displaced || notice == .detached {
      return Banner(text: TerminalNotice.detached.rawValue)
    }
    if let failure { return Banner(text: failure.message) }
    if let notice { return Banner(text: notice.rawValue) }
    return nil
  }

  static func title(_ session: WorkspaceSnapshot.Session) -> String {
    if let title = session.title, !title.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
      return title
    }
    return session.agentKind == "shell" ? "终端" : "新会话"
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

    var rgb: UInt32 { self == .log ? 0xf38b89 : 0xf2cd77 }

    func message(line: String?) -> String {
      switch self {
      case .log: line ?? "日志出现错误"
      case .waitingStdin: "疑似在等 stdin：管道没关，45 秒没有输出"
      case .noFinalOutput: "结束但没有最终输出"
      }
    }

    func summaryReason(line: String?) -> String {
      switch self {
      case .log: line.map { "日志出现 \($0)" } ?? "日志出现错误"
      case .waitingStdin: "疑似在等 stdin"
      case .noFinalOutput: "结束但没有最终输出"
      }
    }
  }

  struct SubcallSummary: Equatable {
    let text: String
    let warning: SubcallWarning?
    let warningReason: String?
    let canExpand: Bool
  }

  static func subcallWarning(_ call: WorkspaceSnapshot.Subcall) -> SubcallWarning? {
    switch call.warning {
    case AnyoneSubcallWarningLog.rawValue: .log
    case AnyoneSubcallWarningWaitingStdin.rawValue: .waitingStdin
    case AnyoneSubcallWarningNoFinalOutput.rawValue: .noFinalOutput
    default: nil
    }
  }

  static func subcallSummary(
    _ calls: [WorkspaceSnapshot.Subcall], extraRunning: Int, now: Date
  ) -> SubcallSummary? {
    guard !calls.isEmpty || extraRunning > 0 else { return nil }
    let running = calls.filter(\.isRunning)
    let count = running.count + extraRunning
    let issue = calls.compactMap { call in
      subcallWarning(call).map { (warning: $0, line: call.warningLine) }
    }.max { $0.warning < $1.warning }
    let warning = issue?.warning
    let prefix = warning == .log ? "⚠ ↳ " : "↳ "
    let status = count > 0 ? "\(count) 个子调用运行中" : "子调用已结束"
    let listed = count > 0 ? running : calls
    var details = listed.prefix(2).map {
      "\(subcallName($0, includeEffort: false)) \(subcallDuration($0, now: now))"
    }
    if listed.count > 2 { details.append("…") }
    if !listed.isEmpty, extraRunning > 0 { details.append("等 \(extraRunning) 个") }
    let suffix = details.isEmpty ? "" : "（\(details.joined(separator: "，"))）"
    return SubcallSummary(
      text: "\(prefix)\(status)\(suffix)", warning: warning,
      warningReason: issue.map { $0.warning.summaryReason(line: $0.line) },
      canExpand: !calls.isEmpty)
  }

  static func subcallName(_ call: WorkspaceSnapshot.Subcall, includeEffort: Bool = true) -> String {
    [call.agentKind, call.model, includeEffort ? call.effort : nil]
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

struct WorkspaceSidebarContent: Equatable {
  struct Group: Equatable, Identifiable {
    let id: Int64
    let name: String
    let collapsed: Bool
    let sessions: [Row]
  }

  struct Row: Equatable, Identifiable {
    let id: UUID
    let title: String
    let agent: String
    let status: WorkspaceSessionStatus
    let unread: Bool
    let model: String?
    let lastActive: Date
    let subcalls: [WorkspaceSnapshot.Subcall]
    let extraRunningSubcalls: Int
  }

  let groups: [Group]
  let selected: UUID?
  let runningCount: Int
  let sessionCount: Int

  init(snapshot: WorkspaceSnapshot? = nil, collapsed: Set<Int64> = [], selected: UUID? = nil) {
    self.selected = selected
    runningCount = snapshot?.runningCount ?? 0
    sessionCount = snapshot?.sessions.count ?? 0
    let rows = Dictionary(grouping: snapshot?.sessions ?? [], by: \.projectID)
    groups = (snapshot?.projects ?? []).map { project in
      Group(
        id: project.id, name: project.name, collapsed: collapsed.contains(project.id),
        sessions: (rows[project.id] ?? []).map { session in
          Row(
            id: session.id, title: WorkspacePresentation.title(session), agent: session.agentKind,
            status: WorkspaceSessionStatus(session.lifecycle), unread: session.unread,
            model: session.model,
            lastActive: session.lastActiveAt,
            subcalls: snapshot?.subcallsBySession[session.id] ?? [],
            extraRunningSubcalls: session.extraRunningSubcalls)
        })
    }
  }

  var visibleSessions: [UUID] {
    groups.filter { !$0.collapsed }.flatMap { $0.sessions.map(\.id) }
  }

  var hasVisibleRunningSubcalls: Bool {
    groups.contains { group in
      !group.collapsed && group.sessions.contains { $0.subcalls.contains(where: \.isRunning) }
    }
  }
}
