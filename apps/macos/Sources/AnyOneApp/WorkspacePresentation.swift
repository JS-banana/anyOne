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
  struct Banner: Equatable {
    let text: String
    var canClose = false
  }

  static func banner(
    for session: WorkspaceSnapshot.Session?, failure: WorkspaceError? = nil,
    notice: TerminalNotice? = nil
  ) -> Banner? {
    guard let session else { return nil }
    let exited = session.lifecycle == AnyoneExited.rawValue
    if let error = session.lastError, !error.isEmpty {
      return Banner(text: error, canClose: exited)
    }
    if session.displaced || notice == .detached {
      return Banner(text: TerminalNotice.detached.rawValue, canClose: exited)
    }
    if session.lifecycle == AnyoneDormant.rawValue {
      return Banner(text: "守护进程重启过，这个会话需要恢复")
    }
    if let failure { return Banner(text: failure.message, canClose: exited) }
    if exited {
      if let signal = session.exitSignal {
        return Banner(text: "已退出 · 信号 \(signal)", canClose: true)
      }
      if let code = session.exitCode { return Banner(text: "已退出 · 退出码 \(code)", canClose: true) }
      return Banner(text: "会话已退出", canClose: true)
    }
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
