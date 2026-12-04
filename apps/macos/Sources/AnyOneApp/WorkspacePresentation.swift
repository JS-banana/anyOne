import CAnyoneCore
import Foundation

struct WorkspaceSessionStatus: Equatable {
  let text: String
  let rgb: UInt32
  let hollow: Bool

  init(_ lifecycle: UInt32) {
    let neutral: UInt32 = 0xa3b0c4
    let gray: UInt32 = 0x858c9c
    (text, rgb, hollow) =
      switch lifecycle {
      case AnyoneStarting.rawValue: ("启动中", neutral, false)
      case AnyoneLive.rawValue: ("在线", neutral, false)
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
  }

  static func canReattach(_ session: WorkspaceSnapshot.Session) -> Bool {
    !session.displaced
      && (session.lifecycle == AnyoneLive.rawValue
        || (isExited(session) && session.lastError == nil))
  }

  struct Banner: Equatable {
    let text: String
    var canClose = false
  }

  static func banner(
    for session: WorkspaceSnapshot.Session?, failure: WorkspaceError? = nil,
    notice: TerminalNotice? = nil
  ) -> Banner? {
    guard let session else { return nil }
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
    if session.lifecycle == AnyoneDormant.rawValue {
      return Banner(text: "守护进程重启过，这个会话需要恢复")
    }
    if session.displaced || notice == .detached {
      return Banner(text: TerminalNotice.detached.rawValue)
    }
    if let failure { return Banner(text: failure.message) }
    if let notice { return Banner(text: notice.rawValue) }
    return nil
  }

  static func confirmClose(_ lifecycle: UInt32) -> Bool {
    lifecycle == AnyoneLive.rawValue || lifecycle == AnyoneStarting.rawValue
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
    let model: String?
    let lastActive: Date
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
            status: WorkspaceSessionStatus(session.lifecycle), model: session.model,
            lastActive: session.lastActiveAt)
        })
    }
  }

  var visibleSessions: [UUID] {
    groups.filter { !$0.collapsed }.flatMap { $0.sessions.map(\.id) }
  }
}
