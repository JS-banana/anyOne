import CAnyoneCore
import SwiftUI

/// An edge from the state thread. Resolve the quota in the *same* borrowed
/// snapshot. A later snapshot may contain accounts in a different order.
enum CompanionEvent: Equatable, Sendable {
  case waiting(UUID)
  case finished(UUID, UInt64)
  case stalled(UUID, UInt64)
  case low(WorkspaceSnapshot.Quota)
  case rest
  case recap(UInt32)

  init?(_ raw: AnyoneCompanionSnapshot, quotas: [WorkspaceSnapshot.Quota]) {
    let id = UUID(uuid: raw.session.bytes)
    switch raw.kind {
    case AnyoneCompanionWaiting.rawValue: self = .waiting(id)
    case AnyoneCompanionFinished.rawValue: self = .finished(id, raw.elapsed_seconds)
    case AnyoneCompanionStalled.rawValue: self = .stalled(id, raw.subcall_id)
    case AnyoneCompanionLowQuota.rawValue where quotas.indices.contains(raw.quota_index):
      self = .low(quotas[raw.quota_index])
    case AnyoneCompanionBreak.rawValue: self = .rest
    case AnyoneCompanionRecap.rawValue: self = .recap(raw.recap_day)
    default: return nil
    }
  }
}

struct CompanionNotice: Equatable {
  let event: CompanionEvent
  let pose: CompanionArtwork.Pose
  let headline: String
  let detail: String
  private(set) var cue: CompanionCue?
  private var attachment: UInt64?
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
      let name = AgentAppearance.name(session.displayedAgent)
      switch event {
      case .waiting:
        let status = WorkspaceSessionStatus(session.displayedStatus)
        guard status.needsInput else { return nil }
        pose = .waiting
        headline = "\(name) \(status.text)"
        detail = ""
      case .finished(_, let seconds):
        guard session.unread, session.lifecycle == AnyoneReady.rawValue, snapshot.focused != id
        else { return nil }
        pose = .finished
        headline = "\(name) 已完成"
        detail =
          seconds < 3600 ? "\(seconds / 60) 分钟" : "\(seconds / 3600) 小时 \(seconds / 60 % 60) 分钟"
      case .stalled(_, let callID):
        guard let call = snapshot.subcallsBySession[id]?.first(where: { $0.id == callID }),
          call.isRunning, call.warning == AnyoneSubcallWarningWaitingStdin.rawValue,
          AgentAppearance.kinds.contains(call.agentKind)
        else { return nil }
        pose = .waiting
        headline = AgentAppearance.name(call.agentKind) + " 子调用"
        detail = "可能在等待标准输入"
      default: return nil
      }
      cue = CompanionCue(id: id, project: session.projectID, mood: pose)
    case .low(let quota):
      guard WorkspaceQuotaContent.providers.contains(quota.agentKind),
        snapshot.quotas.contains(quota),
        let window = WorkspaceTitleBarContent.QuotaWindow(
          rawValue: quota.window.hasPrefix("3p-") ? String(quota.window.dropFirst(3)) : quota.window
        )
      else { return nil }
      let limit = WorkspaceTitleBarContent.Quota(window: window, quota: quota, now: now)
      guard limit.remaining != nil else { return nil }
      pose = .low
      let group = quota.window.hasPrefix("3p-") ? " 第三方" : ""
      headline =
        "\(AgentAppearance.name(quota.agentKind))\(group) \(window.rawValue) 剩 \(limit.remainingText)"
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
      headline = "已连续工作 3 小时"
      detail = "休息一下吧"
    case .recap:
      guard snapshot.completedYesterday > 0 else { return nil }
      pose = .finished
      headline = "昨日完成 \(snapshot.completedYesterday) 轮"
      detail = ""
    }
  }
}

struct CompanionBubble: View {
  let notice: CompanionNotice
  let tip: CGFloat
  let open: () -> Void

  var body: some View {
    Button(action: open) {
      ViewThatFits(in: .horizontal) {
        Text(notice.message).fixedSize()
        VStack(spacing: 0) {
          Text(notice.headline)
          if !notice.detail.isEmpty { Text(notice.detail).fontWeight(.regular) }
        }
      }
      .font(.system(size: 11, weight: .medium).monospacedDigit())
      .lineLimit(1)
      .frame(minWidth: max(0, tip), minHeight: 24)
      .padding(.horizontal, 9)
      .background {
        GeometryReader { geometry in
          let w = geometry.size.width
          let x = min(max(12, tip), w - 12)
          let h = geometry.size.height
          Path { path in
            path.addRoundedRect(
              in: CGRect(x: 0, y: 0, width: w, height: h), cornerSize: CGSize(width: 8, height: 8))
            path.move(to: CGPoint(x: x - 5, y: h))
            path.addLine(to: CGPoint(x: x, y: h + 5))
            path.addLine(to: CGPoint(x: x + 5, y: h))
            path.closeSubpath()
          }
          .fill(Color.primary.opacity(0.1))
        }
      }
      .contentShape(Rectangle())
      .padding(.bottom, 3)
    }
    .buttonStyle(.plain)
    .accessibilityLabel(notice.message)
    .accessibilityHint(notice.cue == nil ? "查看详情" : "定位会话")
    .help(notice.message)
  }
}
