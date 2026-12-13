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
    let countdown: String?
    let spokenCountdown: String?

    init(window: QuotaWindow, quota: WorkspaceSnapshot.Quota, now: Date) {
      self.window = window
      observedAt = quota.observedAt
      // A window with no reset time is a dated observation, never a predicted reset.
      let horizon: TimeInterval = window == .fiveHours ? 5 * 3600 : 7 * 86400
      let expires = quota.resetsAt ?? observedAt.addingTimeInterval(horizon)
      let valid = expires > now && (0...100).contains(quota.usedPercent)
      percent = valid ? quota.usedPercent : nil
      resetsAt = valid ? quota.resetsAt : nil
      expiresAt = valid ? expires : nil
      if let remaining = resetsAt?.timeIntervalSince(now) {
        let duration = WorkspaceTitleBarContent.countdown(remaining)
        countdown = duration.short
        spokenCountdown = duration.spoken
      } else {
        countdown = nil
        spokenCountdown = nil
      }
    }

    static func limits(
      in quotas: [WorkspaceSnapshot.Quota], agent: String, account: UInt32,
      partner: Bool = false, now: Date
    ) -> [Quota] {
      guard account != 0 else { return [] }
      return QuotaWindow.allCases.compactMap { window in
        let key = partner ? "3p-" + window.rawValue : window.rawValue
        return quotas.first {
          $0.agentKind == agent && $0.accountID == account && $0.window == key
        }.map { Quota(window: window, quota: $0, now: now) }
      }
    }

    static func tightest(in limits: [Quota]) -> Quota? {
      limits.max { ($0.percent ?? -1) < ($1.percent ?? -1) }
    }

    var remaining: Double? { percent.map { 100 - $0 } }

    var percentText: String { Self.format(percent) }
    var remainingText: String { Self.format(remaining) }

    private static func format(_ value: Double?) -> String {
      guard let percent = value else { return "—" }
      if percent == 0 { return "0%" }
      if percent < 1 { return "<1%" }
      if percent > 99 && percent < 100 { return ">99%" }
      return String(format: "%.0f%%", percent)
    }

    var severity: Severity {
      guard let percent else { return .normal }
      if percent >= 90 { return .red }
      return percent >= 70 ? .amber : .normal
    }

    func accessibilityLabel(showCountdown: Bool) -> String {
      guard percent != nil else { return "\(window.spoken)用量未知" }
      let label = "\(window.spoken)用量 \(percentText)"
      guard showCountdown, let spokenCountdown else { return label }
      return "\(label)，\(spokenCountdown)后重置"
    }
  }

  enum Segment: Equatable, Identifiable {
    case quota(Quota)
    case tokens(WorkspaceSnapshot.TokenUsage)
    case cost(Double)
    case speed(Double)

    enum ID: Hashable {
      case quota(QuotaWindow)
      case tokens
      case cost
      case speed
    }

    var id: ID {
      switch self {
      case .quota(let quota): .quota(quota.window)
      case .tokens: .tokens
      case .cost: .cost
      case .speed: .speed
      }
    }
  }

  struct Session: Equatable {
    let agent: String
    let model: String?
    let effort: String?
    let segments: [Segment]

    init(_ session: WorkspaceSnapshot.Session, quotas: [WorkspaceSnapshot.Quota], now: Date) {
      agent = session.agentKind
      guard agent != "shell" else {
        model = nil
        effort = nil
        segments = []
        return
      }
      let usage = session.usage
      model = Self.preferred(usage.observedModel, session.model)
      effort = Self.preferred(usage.observedEffort, session.effort)
      var segments: [Segment] = []
      // An unknown agy model must not inherit another pool's usage.
      let modelID = model?.lowercased() ?? ""
      let partner = agent == "agy" && modelID.hasPrefix("3p-")
      let gemini =
        modelID == "gemini" || modelID.hasPrefix("gemini-") || modelID.hasPrefix("gemini ")
      if agent != "agy" || gemini || partner {
        segments = Quota.limits(
          in: quotas, agent: agent, account: usage.quotaAccountID, partner: partner, now: now
        ).map(Segment.quota)
      }
      if usage.tokens.hasValues { segments.append(.tokens(usage.tokens)) }
      if let cost = usage.costUSD, cost.isFinite, cost >= 0 { segments.append(.cost(cost)) }
      if usage.outputTokensPerSecond.isFinite, usage.outputTokensPerSecond > 0 {
        segments.append(.speed(usage.outputTokensPerSecond))
      }
      self.segments = segments
    }

    var effortBadge: String? {
      // agy also reports raw model IDs that include the selected effort.
      if agent == "agy", let effort,
        model?.lowercased().hasSuffix("-" + effort.lowercased()) == true
      {
        return nil
      }
      return effort
    }

    func displayedModel(showEffort: Bool) -> String? {
      guard showEffort, let model, let effort else { return model }
      let suffix = " (\(effort))"
      guard model.count > suffix.count,
        model.suffix(suffix.count).caseInsensitiveCompare(suffix) == .orderedSame
      else { return model }
      return String(model.dropLast(suffix.count))
    }

    func segments(for detail: Detail) -> [Segment] {
      switch detail {
      case .full: return segments
      case .compact: return segments.filter { $0.id != .speed }
      case .minimal:
        let limits = segments.compactMap { segment -> Quota? in
          if case .quota(let limit) = segment { return limit }
          return nil
        }
        guard let tightest = Quota.tightest(in: limits) else { return [] }
        return [.quota(tightest)]
      }
    }

    func nextRefresh(for detail: Detail, now: Date) -> Date? {
      segments(for: detail).compactMap { segment -> Date? in
        guard case .quota(let quota) = segment else { return nil }
        if detail == .full, let reset = quota.resetsAt {
          return WorkspaceTitleBarContent.nextCountdownRefresh(now: now, nextReset: reset)
        }
        return quota.expiresAt
      }.min()
    }

    private static func preferred(_ observed: String?, _ configured: String?) -> String? {
      [observed, configured].compactMap { $0 }.first { !$0.isEmpty }
    }
  }

  struct Overview: Equatable, Identifiable {
    let agent: String
    let partner: Bool
    let limit: Quota
    var id: String { agent }

    init?(_ account: WorkspaceQuotaContent.Account) {
      // The top bar has no room to disambiguate multiple account directories.
      guard account.number == nil, ["codex", "agy"].contains(account.agent),
        let tightest = Quota.tightest(in: account.primary + account.partner),
        tightest.percent != nil
      else { return nil }
      agent = account.agent
      partner = !account.primary.contains(tightest)
      limit = tightest
    }
  }

  /// For an unselected workspace, keep accounts and agy's two pools distinct.
  struct RemainingPool: Equatable, Identifiable {
    let agent: String
    let number: Int?
    let partner: Bool
    let label: String
    let limits: [Quota]
    let id: String

    init?(_ account: WorkspaceQuotaContent.Account, partner: Bool) {
      let fresh = (partner ? account.partner : account.primary).filter { $0.percent != nil }
      guard !fresh.isEmpty else { return nil }
      agent = account.agent
      number = account.number
      self.partner = partner
      let pool = partner ? "第三方模型" : account.primaryGroup
      label = [account.name, pool].compactMap { $0 }.joined(separator: " · ")
      limits = fresh
      id = account.id + (partner ? "-partner" : "-primary")
    }

    var spoken: String {
      label + "，"
        + limits.map { $0.window.spoken + "剩余 " + $0.remainingText }.joined(separator: "，")
    }
  }

  let remaining: [RemainingPool]
  let overview: [Overview]
  let project: String?
  let branch: String?
  let session: Session?

  init(
    project: WorkspaceSnapshot.Project? = nil, session: WorkspaceSnapshot.Session? = nil,
    quotas: [WorkspaceSnapshot.Quota] = [], now: Date = .distantPast
  ) {
    self.project = project?.name
    if let git = project?.git, git.state == AnyoneGitReady.rawValue,
      let name = git.branch, !name.isEmpty
    {
      branch = git.changedFiles > 0 ? "\(name)*" : name
    } else {
      branch = nil
    }
    self.session = session.map { Session($0, quotas: quotas, now: now) }
    if !quotas.isEmpty {
      let accounts = WorkspaceQuotaContent(session: nil, quotas: quotas, now: now).accounts
      if let session {
        overview = accounts.filter { $0.agent != session.agentKind }.compactMap(Overview.init)
        remaining = []
      } else {
        overview = []
        // Put the first account of each provider ahead of additional pools.
        let pools = accounts.flatMap { account in
          [false, true].compactMap { RemainingPool(account, partner: $0) }
        }
        var shown = Set<String>()
        var first: [RemainingPool] = []
        var extra: [RemainingPool] = []
        for pool in pools {
          if shown.insert(pool.agent).inserted { first.append(pool) } else { extra.append(pool) }
        }
        remaining = first + extra
      }
    } else {
      overview = []
      remaining = []
    }
  }

  func nextRefresh(for detail: Detail, now: Date) -> Date? {
    if session == nil {
      return remaining.flatMap(\.limits).compactMap(\.expiresAt).min()
    }
    let next = session?.nextRefresh(for: detail, now: now)
    guard detail == .full, let expires = overview.compactMap({ $0.limit.expiresAt }).min()
    else { return next }
    return min(next ?? expires, expires)
  }

  static func nextCountdownRefresh(now: Date, nextReset: Date) -> Date {
    let unixSeconds = now.timeIntervalSince1970
    let nextMinute = Date(timeIntervalSince1970: (floor(unixSeconds / 60) + 1) * 60)
    return min(nextMinute, nextReset)
  }

  static func countdown(_ seconds: TimeInterval) -> (short: String, spoken: String) {
    // Quota resets are carried as signed millisecond timestamps over the ABI.
    if seconds < 60 { return ("<1m", "不到 1 分钟") }
    let minutes = Int(seconds / 60)
    if minutes >= 24 * 60 {
      let (days, hours) = (minutes / (24 * 60), minutes / 60 % 24)
      return ("\(days)d\(hours)h", "\(days) 天 \(hours) 小时")
    }
    if minutes >= 60 {
      let (hours, remainder) = (minutes / 60, minutes % 60)
      return ("\(hours)h\(remainder)m", "\(hours) 小时 \(remainder) 分")
    }
    return ("\(minutes)m", "\(minutes) 分")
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

  static func speed(_ perSecond: Double) -> String { String(format: "%.1f", perSecond) }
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
