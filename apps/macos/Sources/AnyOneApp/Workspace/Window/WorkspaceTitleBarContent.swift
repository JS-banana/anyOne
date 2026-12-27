import CAnyoneCore
import Foundation

struct WorkspaceTitleBarContent: Equatable {
  enum Detail {
    case full
    case compact
    case minimal
  }

  enum QuotaWindow: String, CaseIterable {
    case fiveHours = "5h"
    case sevenDays = "7d"

    var spoken: String { self == .fiveHours ? "5 小时" : "7 天" }
  }

  struct Quota: Equatable {
    enum Severity {
      case normal
      case amber
      case red
    }

    let window: QuotaWindow
    let percent: Double?
    let observedAt: Date
    let resetsAt: Date?
    let expiresAt: Date?
    let display: QuotaPreferences
    private let expired: Bool

    init(
      window: QuotaWindow, quota: WorkspaceSnapshot.Quota, now: Date,
      display: QuotaPreferences = .init()
    ) {
      self.display = display
      self.window = window
      observedAt = quota.observedAt
      // A window with no reset time is a dated observation, never a predicted reset.
      let horizon: TimeInterval = window == .fiveHours ? 5 * 3600 : 7 * 86400
      let expires = quota.resetsAt ?? observedAt.addingTimeInterval(horizon)
      let available = (0...100).contains(quota.usedPercent)
      expired = available && expires <= now
      let valid = available && expires > now
      percent = valid ? quota.usedPercent : nil
      resetsAt = valid ? quota.resetsAt : nil
      expiresAt = valid ? expires : nil
    }

    static func limits(
      in quotas: [WorkspaceSnapshot.Quota], agent: String, account: UInt32,
      partner: Bool = false, now: Date, display: QuotaPreferences = .init()
    ) -> [Quota] {
      guard account != 0 else { return [] }
      return QuotaWindow.allCases.compactMap { window in
        let key = partner ? "3p-" + window.rawValue : window.rawValue
        return quotas.first {
          $0.agentKind == agent && $0.accountID == account && $0.window == key
        }.map { Quota(window: window, quota: $0, now: now, display: display) }
      }
    }

    static func tightest(in limits: [Quota]) -> Quota? {
      limits.filter { $0.percent != nil }.max { ($0.percent ?? -1) < ($1.percent ?? -1) }
    }

    var remaining: Double? { percent.map { 100 - $0 } }

    var remainingText: String { format(remaining) }
    var displayPercent: Double? { display.value == .remaining ? remaining : percent }
    var displayText: String { format(displayPercent) }

    private func format(_ value: Double?) -> String {
      guard let percent = value else { return expired ? "已过期" : "未提供" }
      if percent == 0 { return "0%" }
      if percent < 1 { return "<1%" }
      if percent > 99 && percent < 100 { return ">99%" }
      return String(format: "%.0f%%", percent)
    }

    var severity: Severity {
      guard display.colorsLowBalance, let remaining,
        remaining <= Double(display.threshold)
      else { return .normal }
      return remaining <= 10 ? .red : .amber
    }

    var accessibilityLabel: String {
      displayPercent == nil
        ? "\(window.spoken)\(displayText)"
        : "\(window.spoken)\(display.value.rawValue) \(displayText)"
    }
  }

  struct Pool: Equatable, Identifiable {
    let agent: String
    let partner: Bool
    let limits: [Quota]
    var id: String { agent }

    var spoken: String {
      let group = agent == "agy" ? (partner ? "第三方模型" : "Gemini") : nil
      return
        ([AgentAppearance.name(agent), group].compactMap { $0 }
        + limits.map(\.accessibilityLabel)).joined(separator: "，")
    }
  }

  let display: QuotaPreferences
  let project: String?
  let branch: String?
  var folder: String? { directory?.label }
  let title: String?
  let positionLabel: String?
  let positionHelp: String?
  let directory: WorkspaceDirectory?
  let pools: [Pool]
  let agent: String?
  let configuration: String?
  let toolDetail: String?
  let effort: String?
  let model: String?
  let usage: WorkspaceSnapshot.SessionUsage?

  /// Split model name and uppercase effort tag cleanly for the titlebar capsule
  /// while always prioritizing observed effort over static model suffixes.
  var modelDisplay: (name: String, effortBadge: String?)? {
    guard let detail = toolDetail, !detail.isEmpty else { return nil }
    if configuration != nil { return (detail, effort?.uppercased()) }
    if agent == "agy", let family = LaunchSuggestions.family(kind: "agy", model: detail),
      let level = family.level(for: detail)
    {
      if let effort, !effort.isEmpty, effort.caseInsensitiveCompare(level) != .orderedSame {
        return (detail, effort.uppercased())
      }
      return (family.prefix, level.uppercased())
    }
    if let effort, !effort.isEmpty {
      let cleaned = AgentAppearance.displayedModel(detail, showing: effort) ?? detail
      return (cleaned, effort.uppercased())
    }
    return (detail, nil)
  }

  /// Compact token and USD cost readout surfaced in the telemetry capsule when space allows.
  var compactUsageSummary: String? {
    guard let usage else { return nil }
    var parts: [String] = []
    if usage.tokens.hasValues { parts.append(Self.tokenCount(usage.tokens.total)) }
    if let cost = usage.costUSD, cost.isFinite, cost >= 0 { parts.append(Self.cost(cost)) }
    return parts.isEmpty ? nil : parts.joined(separator: " · ")
  }

  var path: String {
    [project, folder, branch, title].compactMap { $0 }.joined(separator: " › ")
  }
  var outputSpeed: String? {
    guard let speed = usage?.outputTokensPerSecond, speed.isFinite, speed > 0 else { return nil }
    return Self.speed(speed) + " t/s"
  }
  var speedHelp: String {
    "本会话近期均速按耗时加权，含首个 token 等待。统计最近最多 5 次输出不少于 200 token 的响应。"
  }
  var nextExpiration: Date? { pools.flatMap(\.limits).compactMap(\.expiresAt).min() }

  var tightestPool: Pool? {
    guard let limit = Quota.tightest(in: pools.flatMap(\.limits)),
      let pool = pools.first(where: { $0.limits.contains(limit) })
    else { return nil }
    return Pool(agent: pool.agent, partner: pool.partner, limits: [limit])
  }

  init(
    project: WorkspaceSnapshot.Project? = nil, session: WorkspaceSnapshot.Session? = nil,
    rootAliases: Set<UUID> = [], quotas: [WorkspaceSnapshot.Quota] = [], now: Date = .distantPast,
    display: QuotaPreferences = .init()
  ) {
    self.init(
      project: project, session: session, rootAliases: rootAliases,
      subscriptions: WorkspaceQuotaContent(
        session: session, quotas: quotas, now: now, display: display))
  }

  init(
    project: WorkspaceSnapshot.Project?, session: WorkspaceSnapshot.Session?,
    rootAliases: Set<UUID>, subscriptions: WorkspaceQuotaContent, launchDirectory: String? = nil,
    positionHint: (label: String, help: String)? = nil
  ) {
    display = subscriptions.display
    self.project = project?.name
    directory = project.flatMap {
      WorkspaceDirectory(
        project: $0, session: session, rootAliases: rootAliases, launchDirectory: launchDirectory)
    }
    if let directory, let git = project?.git, git.matches(directory), git.isReady,
      let name = git.branch, !name.isEmpty
    {
      branch = git.changedFiles > 0 ? "\(name)*" : name
    } else {
      branch = nil
    }
    title = session.map(WorkspacePresentation.title)
    positionLabel = positionHint?.label
    positionHelp = positionHint?.help

    // A temporary foreground identity does not give a shell its own account.
    if let session, session.agentKind != "shell" {
      agent = session.agentKind
      model = session.modelSummary
      let resolvedEffort = [session.usage.observedEffort, session.effort]
        .compactMap { $0 }.first { !$0.isEmpty }
      effort = resolvedEffort
      usage = display.showsUsage ? session.usage : nil
      let current = subscriptions.accounts.first {
        $0.current && $0.agent == session.agentKind && $0.accountID == session.usage.quotaAccountID
      }
      configuration = current?.number.map { "配置 \($0)" }
      if let configuration {
        toolDetail = configuration
      } else if session.agentKind == "agy", let partner = current?.currentPartner {
        toolDetail = partner ? "第三方模型" : "Gemini"
      } else if session.agentKind == "claude", let name = session.activeModel,
        name.lowercased().hasPrefix("claude-")
      {
        toolDetail = String(name.dropFirst("claude-".count))
      } else {
        toolDetail = session.activeModel?.split(separator: "/").last.map(String.init)
      }
      guard let current, let partner = current.currentPartner else {
        pools = []
        return
      }
      let limits = display.selectedLimits(partner ? current.partner : current.primary)
      pools = limits.isEmpty ? [] : [Pool(agent: current.agent, partner: partner, limits: limits)]
    } else {
      agent = nil
      configuration = nil
      toolDetail = nil
      effort = nil
      model = nil
      usage = nil
      pools = Self.summary(subscriptions.accounts)
    }
  }

  private static func summary(_ accounts: [WorkspaceQuotaContent.Account]) -> [Pool] {
    return WorkspaceQuotaContent.providers.compactMap { agent in
      let provider = accounts.filter { $0.agent == agent }
      let primary = provider.flatMap(\.primary)
      guard let tightest = Quota.tightest(in: primary + provider.flatMap(\.partner)) else {
        return nil
      }
      return Pool(agent: agent, partner: !primary.contains(tightest), limits: [tightest])
    }
  }

  var metricsHelp: String? { describeMetrics(spoken: false) }
  var metricsValue: String? { describeMetrics(spoken: true) }

  private func describeMetrics(spoken: Bool) -> String? {
    guard let usage else { return nil }
    var items: [String] = []
    if usage.tokens.hasValues {
      let tokens = spoken ? usage.tokens.spoken : Self.tokenCount(usage.tokens.total)
      items.append("本会话 \(tokens) token")
      if !spoken { items.append(usage.tokens.help) }
    }
    if let cost = usage.costUSD, cost.isFinite, cost >= 0 {
      let amount = Self.cost(cost)
      items.append(spoken ? "费用 \(amount.dropFirst()) 美元" : "费用 \(amount)")
    }
    let speed = usage.outputTokensPerSecond
    if speed.isFinite, speed > 0 {
      let value = Self.speed(speed)
      items.append(spoken ? "近期均速每秒 \(value) token" : "近期均速 \(value) t/s")
    }
    return items.isEmpty ? nil : items.joined(separator: spoken ? "，" : "\n")
  }

  static func tokenCount(_ count: UInt64) -> String {
    switch count {
    case 0..<1_000: String(count)
    case 1_000..<10_000: String(format: "%.1fk", Double(count) / 1_000)
    case 10_000..<1_000_000: String(format: "%.0fk", Double(count) / 1_000)
    default: String(format: "%.1fM", Double(count) / 1_000_000)
    }
  }

  static func cost(_ dollars: Double) -> String {
    String(format: dollars < 100 ? "$%.2f" : "$%.0f", dollars)
  }

  static func speed(_ perSecond: Double) -> String {
    perSecond > 0 && perSecond < 0.1 ? "<0.1" : String(format: "%.1f", perSecond)
  }
}

extension WorkspaceSnapshot.TokenUsage {
  var total: UInt64 {
    [input, cacheRead, cacheWrite, output].reduce(UInt64(0)) {
      let (sum, overflow) = $0.addingReportingOverflow($1)
      return overflow ? .max : sum
    }
  }

  var hasValues: Bool { total != 0 || reasoning != 0 || context != 0 }

  var help: String {
    let count = WorkspaceTitleBarContent.tokenCount
    return "输入 \(count(input)) · 缓存读 \(count(cacheRead)) · 缓存写 \(count(cacheWrite))"
      + "\n输出 \(count(output)) · 推理 \(count(reasoning)) · 上下文 \(count(context))"
  }

  var spoken: String {
    if total < 10_000 { return String(total) }
    return (Double(total) / 10_000).formatted(.number.precision(.fractionLength(0...1))) + " 万"
  }
}
