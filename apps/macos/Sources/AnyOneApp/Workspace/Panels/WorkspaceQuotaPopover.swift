import AppKit
import SwiftUI

struct WorkspaceQuotaContent: Equatable {
  typealias Quota = WorkspaceTitleBarContent.Quota

  private struct Source: Hashable {
    let agent: String
    let account: UInt32
    let partner: Bool
  }

  // The opaque ID identifies a local configuration, not a signed-in user.
  // A shell's temporary foreground agent has no quota identity of its own.
  private static func source(for session: WorkspaceSnapshot.Session) -> Source? {
    let agent = session.agentKind
    let account = session.usage.quotaAccountID
    guard providers.contains(agent), account != 0 else { return nil }
    let model = session.activeModel?.lowercased() ?? ""
    let partner = agent == "agy" && model.hasPrefix("3p-") && model.count > 3
    if agent == "agy", !partner,
      !(model == "gemini" || model.hasPrefix("gemini-") || model.hasPrefix("gemini "))
    {
      return nil
    }
    return Source(agent: agent, account: account, partner: partner)
  }

  struct Account: Identifiable, Equatable {
    let agent: String
    let accountID: UInt32
    let number: Int?
    let current: Bool
    let currentPartner: Bool?
    let primary: [Quota]
    let partner: [Quota]

    var id: String { "\(agent)-\(accountID)" }
    var name: String {
      let label = AgentAppearance.name(agent)
      return number.map { "\(label) · 配置 \($0)" } ?? label
    }

    var sharedObservation: Date? {
      let limits = primary + partner
      guard let date = limits.first?.observedAt, limits.allSatisfy({ $0.observedAt == date })
      else { return nil }
      return date
    }

    var primaryGroup: String? {
      switch agent {
      case "agy": "Gemini"
      case "codex": "默认池"
      default: nil
      }
    }

    var hint: String {
      switch agent {
      case "codex": "在 anyOne 里完成一轮 Codex 对话后查看。"
      case "agy": "打开 agy 会话后，从状态栏获取额度。"
      default: "等待 Claude 状态栏上报订阅额度。"
      }
    }
  }

  let accounts: [Account]
  let unmappedAgent: String?
  let display: QuotaPreferences
  static let providers = ["codex", "agy", "claude"]
  let nextExpiration: Date?

  static func window(for record: WorkspaceSnapshot.Quota) -> WorkspaceTitleBarContent.QuotaWindow? {
    guard record.accountID != 0, providers.contains(record.agentKind) else { return nil }
    if record.agentKind == "agy", record.window.hasPrefix("3p-") {
      return .init(rawValue: String(record.window.dropFirst(3)))
    }
    return .init(rawValue: record.window)
  }

  init(
    session: WorkspaceSnapshot.Session?, quotas: [WorkspaceSnapshot.Quota], now: Date,
    display: QuotaPreferences = .init(), sessions: [WorkspaceSnapshot.Session] = []
  ) {
    self.display = display
    if let session, Self.providers.contains(session.agentKind), session.usage.quotaAccountID == 0 {
      unmappedAgent = session.agentKind
    } else {
      unmappedAgent = nil
    }
    let source = session.flatMap(Self.source)
    var accounts: [Account] = []
    for agent in Self.providers {
      let selected = session?.agentKind == agent ? session?.usage.quotaAccountID ?? 0 : 0
      let grouped = Dictionary(
        grouping: quotas.filter { $0.agentKind == agent && Self.window(for: $0) != nil },
        by: \.accountID)
      var ids = Set(grouped.keys)
      for row in sessions where row.agentKind == agent && row.usage.quotaAccountID != 0 {
        ids.insert(row.usage.quotaAccountID)
      }
      if selected != 0 { ids.insert(selected) }
      if ids.isEmpty, agent != "claude" || session?.agentKind == agent { ids.insert(0) }
      for (index, id) in ids.sorted().enumerated() {
        let records = grouped[id] ?? []
        let current = selected != 0 && selected == id
        let account = Account(
          agent: agent, accountID: id, number: ids.count > 1 ? index + 1 : nil,
          current: current, currentPartner: current ? source?.partner : nil,
          primary: Quota.limits(in: records, agent: agent, account: id, now: now, display: display),
          partner: agent == "agy"
            ? Quota.limits(
              in: records, agent: agent, account: id, partner: true, now: now, display: display)
            : [])
        if account.current {
          accounts.insert(account, at: 0)
        } else {
          accounts.append(account)
        }
      }
    }
    self.accounts = accounts
    nextExpiration = accounts.flatMap { $0.primary + $0.partner }.compactMap(\.expiresAt).min()
  }

  func lowBalances(in sessions: [WorkspaceSnapshot.Session], excluding selected: UUID?)
    -> [UUID: Quota]
  {
    guard display.colorsLowBalance else { return [:] }
    var low: [Source: Quota] = [:]
    for account in accounts {
      for (partner, limits) in [(false, account.primary), (true, account.partner)] {
        guard let limit = Quota.tightest(in: limits), limit.severity != .normal else { continue }
        let source = Source(agent: account.agent, account: account.accountID, partner: partner)
        low[source] = limit
      }
    }
    guard !low.isEmpty else { return [:] }
    var hints: [UUID: Quota] = [:]
    for session in sessions where session.id != selected && !session.displaced {
      guard WorkspacePresentation.isLive(session), let source = Self.source(for: session),
        let limit = low[source]
      else { continue }
      hints[session.id] = limit
    }
    return hints
  }
}

struct WorkspaceQuotaView: View {
  typealias Account = WorkspaceQuotaContent.Account
  typealias Quota = WorkspaceQuotaContent.Quota
  static let width: CGFloat = 398
  let content: WorkspaceQuotaContent

  var body: some View {
    VStack(alignment: .leading, spacing: 14) {
      HStack {
        Text("订阅额度")
          .font(.system(size: 14.5, weight: .semibold))
          .foregroundStyle(DesignTokens.Text.primary.color)
        Spacer()
        Text(content.display.value.rawValue + "比例")
          .font(.system(size: 11))
          .foregroundStyle(DesignTokens.Text.secondary.color)
      }
      .accessibilityAddTraits(.isHeader)
      rule
      ViewThatFits(in: .vertical) {
        groups.fixedSize(horizontal: false, vertical: true)
        ScrollView { groups }
      }
      .frame(maxHeight: 438)
      rule
      Text("按本地配置与额度池分组。pi 暂无订阅额度数据。")
        .font(.system(size: 11))
        .foregroundStyle(DesignTokens.Text.tertiary.color)
    }
    .padding(18)
    .frame(width: Self.width)
    .background(DesignTokens.Surface.elevated.color)
  }

  private var rule: some View {
    Rectangle()
      .fill(DesignTokens.Stroke.subtle.color)
      .frame(height: 0.5)
      .accessibilityHidden(true)
  }

  private var groups: some View {
    let chipShape = RoundedRectangle(cornerRadius: DesignTokens.Radius.chip, style: .continuous)
    return VStack(alignment: .leading, spacing: 15) {
      if let agent = content.unmappedAgent {
        Text("未确认当前 \(AgentAppearance.name(agent)) 会话的额度配置。以下列出各配置的记录。")
          .font(.system(size: 11))
          .foregroundStyle(DesignTokens.Text.secondary.color)
      }
      ForEach(content.accounts) { account in
        if account.id != content.accounts.first?.id { rule }
        VStack(alignment: .leading, spacing: 10) {
          HStack(spacing: 6) {
            AgentIcon(agent: account.agent, size: 17).accessibilityHidden(true)
            Text(account.name)
              .font(.system(size: 13, weight: .semibold))
              .foregroundStyle(DesignTokens.Text.primary.color)
            if account.current {
              Text("当前")
                .font(.system(size: 10, weight: .semibold))
                .foregroundStyle(DesignTokens.Semantic.running.color)
                .padding(.horizontal, 6).padding(.vertical, 2)
                .background(DesignTokens.Semantic.running.color.opacity(0.11), in: chipShape)
                .overlay(
                  chipShape.strokeBorder(
                    DesignTokens.Semantic.running.color.opacity(0.24), lineWidth: 0.5))
            }
            Spacer()
            let source = account.agent == "codex" ? "会话记录" : "状态栏"
            Text(
              account.sharedObservation.map { source + " · " + Self.stamp($0) + " 更新" } ?? source
            )
            .font(.system(size: 11).monospacedDigit())
            .foregroundStyle(DesignTokens.Text.tertiary.color)
          }
          .accessibilityElement(children: .combine)
          if account.primary.isEmpty && account.partner.isEmpty {
            Text("未提供额度。\(account.hint)")
              .font(.system(size: 11))
              .foregroundStyle(DesignTokens.Text.secondary.color)
          } else {
            if account.current && account.currentPartner == nil {
              Text("当前模型的额度池尚未确认")
                .font(.system(size: 11))
                .foregroundStyle(DesignTokens.Text.secondary.color)
            }
            pool(account, partner: false)
            pool(account, partner: true)
          }
        }
      }
    }
  }

  @ViewBuilder
  private func pool(_ account: Account, partner: Bool) -> some View {
    let limits = partner ? account.partner : account.primary
    let active = account.currentPartner == partner
    if !limits.isEmpty || active {
      if let name = partner ? "第三方模型" : account.primaryGroup {
        HStack(spacing: 7) {
          Text(name)
          if account.agent == "agy" && active {
            Text("当前池").foregroundStyle(DesignTokens.Semantic.running.color)
          }
          Rectangle().fill(DesignTokens.Stroke.subtle.color).frame(height: 0.5)
        }
        .font(.system(size: 11, weight: .medium))
        .foregroundStyle(DesignTokens.Text.secondary.color)
        .accessibilityAddTraits(.isHeader)
      }
      ForEach(WorkspaceTitleBarContent.QuotaWindow.allCases, id: \.self) { window in
        let value = limits.first { $0.window == window }
        row(window, limit: value, showDate: account.sharedObservation == nil)
      }
    }
  }

  private func row(
    _ window: WorkspaceTitleBarContent.QuotaWindow, limit: Quota?, showDate: Bool
  ) -> some View {
    let normalColor =
      window == .fiveHours
      ? DesignTokens.Semantic.running.color : DesignTokens.Semantic.success.color
    let color: Color =
      switch limit?.severity {
      case .amber: DesignTokens.Semantic.waiting.color
      case .red: DesignTokens.Semantic.error.color
      default: limit?.percent == nil ? DesignTokens.Text.tertiary.color : normalColor
      }
    let reset = limit?.resetsAt.map { Self.stamp($0) + " 重置" } ?? "未提供重置时间"
    let updated = limit.map { Self.stamp($0.observedAt) + " 更新" }
    let reading = limit?.accessibilityLabel ?? "\(window.spoken)未提供"
    return HStack(spacing: 8) {
      Text(window.spoken)
        .foregroundStyle(DesignTokens.Text.secondary.color)
        .frame(width: 44, alignment: .leading)
      if let percent = limit?.displayPercent {
        Capsule().fill(DesignTokens.Fill.chip.color).frame(height: 4)
          .overlay(alignment: .leading) {
            GeometryReader { geometry in
              Capsule().fill(color).frame(width: geometry.size.width * CGFloat(percent / 100))
            }
          }
      } else {
        Spacer()
      }
      Text(limit?.displayText ?? "未提供")
        .font(.system(size: 13, weight: .semibold).monospacedDigit())
        .foregroundStyle(
          limit?.severity == .normal ? DesignTokens.Text.primary.color : color
        )
        .frame(width: 52, alignment: .trailing)
      VStack(alignment: .trailing, spacing: 2) {
        if limit?.percent != nil { Text(reset) }
        if showDate, let updated { Text(updated) }
      }
      .font(.system(size: 11).monospacedDigit())
      .foregroundStyle(DesignTokens.Text.tertiary.color)
      .frame(width: 122, alignment: .trailing)
    }
    .font(.system(size: 12, weight: .medium))
    .accessibilityElement(children: .ignore)
    .accessibilityLabel(
      [reading, limit?.percent == nil ? nil : reset, updated].compactMap { $0 }.joined(
        separator: "，"))
  }

  private static func stamp(_ date: Date) -> String {
    let fields = Calendar.current.dateComponents([.month, .day, .hour, .minute], from: date)
    return String(
      format: "%02d/%02d %02d:%02d", fields.month ?? 0, fields.day ?? 0,
      fields.hour ?? 0, fields.minute ?? 0)
  }

}

@MainActor
final class WorkspaceQuotaPopover: NSObject, NSPopoverDelegate, WorkspacePanel {
  private let popover = NSPopover()
  private let hosting: NSHostingView<WorkspaceQuotaView>
  var onDismiss: () -> Void = {}
  var nextExpiration: Date? { hosting.rootView.content.nextExpiration }

  init(_ content: WorkspaceQuotaContent) {
    hosting = NSHostingView(rootView: WorkspaceQuotaView(content: content))
    super.init()
    let controller = NSViewController()
    controller.view = hosting
    popover.contentViewController = controller
    popover.behavior = .transient
    popover.animates = false
    popover.delegate = self
  }

  func show(in bar: NSView, button: NSView?) {
    // The button may disappear as records expire. The menu also works with an empty bar.
    let rect = button.flatMap { $0.window === bar.window ? $0.convert($0.bounds, to: bar) : nil }
    popover.contentSize = hosting.fittingSize
    popover.show(relativeTo: rect ?? bar.bounds, of: bar, preferredEdge: .minY)
  }

  func receive(_ content: WorkspaceQuotaContent) {
    guard hosting.rootView.content != content else { return }
    hosting.rootView = WorkspaceQuotaView(content: content)
    popover.contentSize = hosting.fittingSize
  }

  func close() { popover.close() }

  func popoverDidShow(_ notification: Notification) {
    MotionTokens.animatePopoverEntry(hosting, edge: .minY)
  }

  func popoverDidClose(_ notification: Notification) { onDismiss() }
}
