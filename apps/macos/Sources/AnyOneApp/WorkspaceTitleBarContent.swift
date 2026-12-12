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
    let resetsAt: Date?
    let countdown: String?
    let spokenCountdown: String?

    init(window: QuotaWindow, quota: WorkspaceSnapshot.Quota, now: Date) {
      self.window = window
      let remaining = quota.resetsAt?.timeIntervalSince(now)
      percent = remaining.map { $0 <= 0 } == true ? nil : quota.usedPercent
      resetsAt = percent == nil ? nil : quota.resetsAt
      if let remaining, remaining > 0 {
        let duration = WorkspaceTitleBarContent.countdown(remaining)
        countdown = duration.short
        spokenCountdown = duration.spoken
      } else {
        countdown = nil
        spokenCountdown = nil
      }
    }

    var percentText: String { percent.map { String(format: "%.0f%%", $0) } ?? "—" }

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
      if usage.quotaAccountID != 0 {
        for window in QuotaWindow.allCases {
          if let quota = quotas.first(where: {
            $0.agentKind == session.agentKind && $0.accountID == usage.quotaAccountID
              && $0.window == window.rawValue
          }) {
            segments.append(.quota(Quota(window: window, quota: quota, now: now)))
          }
        }
      }
      if usage.tokens.hasValues { segments.append(.tokens(usage.tokens)) }
      if let cost = usage.costUSD, cost.isFinite, cost >= 0 { segments.append(.cost(cost)) }
      if usage.outputTokensPerSecond.isFinite, usage.outputTokensPerSecond > 0 {
        segments.append(.speed(usage.outputTokensPerSecond))
      }
      self.segments = segments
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
      case .full: segments
      case .compact: segments.filter { $0.id != .speed }
      case .minimal: segments.filter { $0.id == .quota(.fiveHours) }
      }
    }

    func nextReset(for detail: Detail) -> Date? {
      segments(for: detail).compactMap { segment in
        if case .quota(let quota) = segment { return quota.resetsAt }
        return nil
      }.min()
    }

    private static func preferred(_ observed: String?, _ configured: String?) -> String? {
      [observed, configured].compactMap { $0 }.first { !$0.isEmpty }
    }
  }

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
  }

  static func nextCountdownRefresh(now: Date, nextReset: Date) -> Date {
    let unixSeconds = now.timeIntervalSince1970
    let nextMinute = Date(timeIntervalSince1970: (floor(unixSeconds / 60) + 1) * 60)
    return min(nextMinute, nextReset)
  }

  static func countdown(_ seconds: TimeInterval) -> (short: String, spoken: String) {
    // Quota resets are carried as signed millisecond timestamps over the ABI.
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
