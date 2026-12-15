import AppKit
import SwiftUI

struct WorkspaceQuotaContent: Equatable {
  typealias Quota = WorkspaceTitleBarContent.Quota

  struct Account: Identifiable, Equatable {
    let agent: String
    let accountID: UInt32
    let number: Int?
    let current: Bool
    let primary: [Quota]
    let partner: [Quota]

    var id: String { "\(agent)-\(accountID)" }
    var name: String {
      let label = AgentAppearance.name(agent)
      return number.map { "\(label) · 账号 \($0)" } ?? label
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
  let display: QuotaPreferences
  static let providers = ["codex", "agy", "claude"]
  let nextExpiration: Date?

  init(
    session: WorkspaceSnapshot.Session?, quotas: [WorkspaceSnapshot.Quota], now: Date,
    display: QuotaPreferences = .init()
  ) {
    self.display = display
    var accounts: [Account] = []
    for agent in Self.providers {
      let selected = session?.agentKind == agent ? session?.usage.quotaAccountID ?? 0 : 0
      let records = quotas.filter { $0.agentKind == agent && $0.accountID != 0 }
      var ids = Set(records.map(\.accountID))
      if selected != 0 { ids.insert(selected) }
      if ids.isEmpty, agent != "claude" { ids.insert(0) }
      for (index, id) in ids.sorted().enumerated() {
        let account = Account(
          agent: agent, accountID: id, number: ids.count > 1 ? index + 1 : nil,
          current: selected != 0 && selected == id,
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
}

struct WorkspaceQuotaView: View {
  typealias Account = WorkspaceQuotaContent.Account
  typealias Quota = WorkspaceQuotaContent.Quota
  static let width: CGFloat = 368
  let content: WorkspaceQuotaContent

  var body: some View {
    VStack(alignment: .leading, spacing: 12) {
      HStack(spacing: 7) {
        Image(systemName: "gauge.with.dots.needle.67percent").accessibilityHidden(true)
        Text("订阅额度").font(.system(size: 14, weight: .semibold))
        Spacer()
        Text(content.display.value.rawValue + "比例").font(.system(size: 11)).foregroundStyle(
          .secondary)
      }
      .accessibilityAddTraits(.isHeader)
      ViewThatFits(in: .vertical) {
        cards.fixedSize(horizontal: false, vertical: true)
        ScrollView { cards }
      }
      .frame(maxHeight: 462)
      Text("随本地记录更新。可在 agy 中用 /usage 联网核对。")
        .font(.system(size: 11))
        .foregroundStyle(.secondary)
    }
    .padding(16)
    .frame(width: Self.width)
    .background(Color(red: 0.105, green: 0.115, blue: 0.14))
    .environment(\.colorScheme, .dark)
  }

  private var cards: some View {
    VStack(spacing: 10) {
      ForEach(content.accounts) { account in
        VStack(alignment: .leading, spacing: 8) {
          HStack(spacing: 6) {
            AgentIcon(agent: account.agent, size: 17)
              .accessibilityHidden(true)
            Text(account.name).font(.system(size: 13, weight: .semibold))
            if account.current {
              Text("当前").font(.system(size: 10, weight: .medium))
                .foregroundStyle(tint(account.agent))
                .padding(.horizontal, 5).padding(.vertical, 2)
                .background(tint(account.agent).opacity(0.12), in: Capsule())
            }
            Spacer()
            let source = account.agent == "codex" ? "会话记录" : "状态栏"
            Text(
              account.sharedObservation.map { source + " · " + Self.stamp($0) + " 更新" } ?? source
            )
            .font(.system(size: 10)).foregroundStyle(.secondary)
          }
          .accessibilityElement(children: .combine)
          if account.primary.isEmpty && account.partner.isEmpty {
            Text("暂无数据。\(account.hint)").font(.system(size: 11)).foregroundStyle(.secondary)
          } else {
            group(account.primary, name: account.primaryGroup, account: account)
            group(account.partner, name: "第三方模型", account: account)
          }
        }
        .padding(12)
        .background(.white.opacity(0.05), in: RoundedRectangle(cornerRadius: 10))
        .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(.white.opacity(0.08)))
      }
    }
  }

  @ViewBuilder
  private func group(_ limits: [Quota], name: String?, account: Account) -> some View {
    if !limits.isEmpty {
      if let name {
        HStack(spacing: 7) {
          Text(name).font(.system(size: 11, weight: .medium))
          Rectangle().fill(.white.opacity(0.1)).frame(height: 1)
        }
        .foregroundStyle(.secondary)
        .accessibilityAddTraits(.isHeader)
      }
      ForEach(limits, id: \.window) { limit in
        row(limit, accent: tint(account.agent), showDate: account.sharedObservation == nil)
      }
    }
  }

  private func row(_ limit: Quota, accent: Color, showDate: Bool) -> some View {
    let color: Color =
      switch limit.severity {
      case .normal: limit.percent == nil ? .secondary : accent
      case .amber: .orange
      case .red: Color(red: 1, green: 0.47, blue: 0.48)
      }
    let reset = limit.resetsAt.map { Self.stamp($0) + " 重置" } ?? "未提供重置时间"
    let percent = limit.displayPercent
    let text = limit.displayText
    let spoken = limit.accessibilityLabel
    let updated = Self.stamp(limit.observedAt) + " 更新"
    return HStack(spacing: 12) {
      VStack(spacing: 5) {
        HStack {
          Text(limit.window.spoken)
          Spacer()
          Text(text).font(.system(size: 13, weight: .semibold).monospacedDigit())
            .foregroundStyle(color)
        }
        Capsule().fill(.white.opacity(0.11)).frame(height: 4)
          .overlay(alignment: .leading) {
            GeometryReader { geometry in
              Capsule().fill(color)
                .frame(width: geometry.size.width * CGFloat(percent ?? 0) / 100)
            }
          }
      }
      VStack(alignment: .trailing, spacing: 2) {
        if percent != nil { Text(reset) }
        if showDate { Text(updated).foregroundStyle(.secondary) }
      }
      .font(.system(size: 11).monospacedDigit())
      .frame(width: 122, alignment: .trailing)
    }
    .font(.system(size: 11, weight: .medium))
    .accessibilityElement(children: .ignore)
    .accessibilityLabel(
      [spoken, percent == nil ? nil : reset, updated].compactMap { $0 }.joined(separator: "，"))
  }

  private static func stamp(_ date: Date) -> String {
    let fields = Calendar.current.dateComponents([.month, .day, .hour, .minute], from: date)
    return String(
      format: "%02d/%02d %02d:%02d", fields.month ?? 0, fields.day ?? 0,
      fields.hour ?? 0, fields.minute ?? 0)
  }

  private func tint(_ agent: String) -> Color {
    switch agent {
    case "codex": Color(red: 0.42, green: 0.86, blue: 0.78)
    case "agy": Color(red: 0.60, green: 0.76, blue: 1)
    default: Color(red: 0.98, green: 0.68, blue: 0.51)
    }
  }
}

@MainActor
final class WorkspaceQuotaPopover: NSObject, NSPopoverDelegate {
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

  func popoverDidClose(_ notification: Notification) { onDismiss() }
}
