import CAnyoneCore
import SwiftUI

struct CompanionNotice: Equatable {
  let event: CompanionEvent
  let pose: CompanionArtwork.Pose
  let lines: [String]
  var headline: String { lines.joined(separator: " ") }
  let detail: String
  private(set) var cue: CompanionCue?
  private(set) var quotaExpiresAt: Date?
  private var attachment: UInt64?
  // A new unread result or a second warning can replace the same text,
  // in the same invocation, between mouse down and mouse up.
  private var evidence: UInt64?
  private(set) var target: WorkspaceNotificationTarget?
  var message: String { detail.isEmpty ? headline : headline + " · " + detail }

  // Only known product names and local status strings belong on the bubble.
  // Never interpolate a session title, directory, account, or warning line.
  init?(_ event: CompanionEvent, in snapshot: WorkspaceSnapshot, now: Date) {
    self.event = event
    switch event {
    case .waiting(let id), .finished(let id, _), .stalled(let id, _):
      guard let session = snapshot.sessions.first(where: { $0.id == id }),
        let core = session.coreID, !session.displaced, WorkspacePresentation.isLive(session),
        AgentAppearance.kinds.contains(session.displayedAgent)
      else { return nil }
      attachment = core
      var subcall: UInt64?
      let name = AgentAppearance.name(session.displayedAgent)
      switch event {
      case .waiting:
        let status = WorkspaceSessionStatus(session.displayedStatus)
        guard status.needsInput else { return nil }
        evidence = session.readVersion
        pose = .waiting
        lines = [name, status.text]
        detail = ""
      case .finished(_, let seconds):
        guard session.unread, session.lifecycle == AnyoneReady.rawValue, snapshot.focused != id
        else { return nil }
        evidence = session.readVersion
        pose = .finished
        lines = ["\(name) 已完成"]
        detail =
          seconds < 3600 ? "\(seconds / 60) 分钟" : "\(seconds / 3600) 小时 \(seconds / 60 % 60) 分钟"
      case .stalled(_, let callID):
        guard let call = snapshot.subcallsBySession[id]?.first(where: { $0.id == callID }),
          call.session == id, call.isRunning,
          WorkspacePresentation.pendingSubcallWarning(call) == .waitingStdin,
          AgentAppearance.kinds.contains(call.agentKind)
        else { return nil }
        subcall = call.id
        evidence = call.pendingWarning
        pose = .waiting
        lines = [AgentAppearance.name(call.agentKind) + " 子调用"]
        detail = "可能在等输入"
      default: return nil
      }
      target = .init(session: id, runUS: session.runUS, subcall: subcall)
      cue = CompanionCue(id: id, project: session.projectID, mood: pose)
    case .low(let quota):
      guard snapshot.quotas.contains(quota), let window = WorkspaceQuotaContent.window(for: quota)
      else { return nil }
      let limit = WorkspaceTitleBarContent.Quota(window: window, quota: quota, now: now)
      guard limit.remaining != nil else { return nil }
      quotaExpiresAt = limit.expiresAt
      pose = .low
      let group = quota.window.hasPrefix("3p-") ? " 第三方" : ""
      lines = [
        "\(AgentAppearance.name(quota.agentKind))\(group) \(window.rawValue)",
        "剩 \(limit.remainingText)",
      ]
      if let reset = limit.resetsAt {
        let clock = WorkspacePresentation.localTime(reset)
        let calendar = Calendar.current
        let day =
          calendar.isDate(reset, inSameDayAs: now)
          ? ""
          : "\(calendar.component(.month, from: reset))/\(calendar.component(.day, from: reset)) "
        detail = "\(day)\(clock) 重置"
      } else {
        detail = "重置时间未知"
      }
    case .rest:
      pose = .sleeping
      lines = ["已连续工作 3 小时"]
      detail = "休息一下吧"
    case .recap:
      guard snapshot.completedYesterday > 0 else { return nil }
      pose = .finished
      lines = ["昨日完成 \(snapshot.completedYesterday) 轮"]
      detail = ""
    }
  }
}

struct CompanionBubble: View {
  let notice: CompanionNotice
  var pointsRight = false
  let open: () -> Void

  var body: some View {
    Button(action: open) {
      ViewThatFits {
        Text(notice.message).fixedSize().lineLimit(1)
        Text([notice.headline, notice.detail].filter { !$0.isEmpty }.joined(separator: "\n"))
          .fixedSize(horizontal: false, vertical: true)
        Text(notice.lines.joined(separator: "\n")).lineLimit(2)
      }
      .font(.system(size: 11, weight: .medium).monospacedDigit())
      .foregroundStyle(DesignTokens.Text.primary.color)
      .multilineTextAlignment(.leading)
      .padding(.horizontal, 6)
      .padding(.vertical, 4)
      .frame(minHeight: 24)
      .background {
        GeometryReader { geometry in
          let w = geometry.size.width
          let h = geometry.size.height
          Path { path in
            path.addRoundedRect(
              in: CGRect(x: 0, y: 0, width: w, height: h), cornerSize: CGSize(width: 8, height: 8))
            let edge = pointsRight ? w : 0
            path.move(to: CGPoint(x: edge, y: h / 2 - 4))
            path.addLine(to: CGPoint(x: edge + (pointsRight ? 4 : -4), y: h / 2))
            path.addLine(to: CGPoint(x: edge, y: h / 2 + 4))
            path.closeSubpath()
          }
          .fill(DesignTokens.Surface.elevated.color)
          .overlay {
            RoundedRectangle(cornerRadius: 8, style: .continuous)
              .strokeBorder(DesignTokens.Stroke.hairline.color, lineWidth: 0.5)
          }
        }
      }
      .contentShape(Rectangle())
    }
    .buttonStyle(SidebarRowStyle(radius: DesignTokens.Radius.row))
    .accessibilityLabel(notice.message)
    .accessibilityHint(notice.cue == nil ? "查看详情" : "定位会话")
    .help(notice.message)
  }
}
