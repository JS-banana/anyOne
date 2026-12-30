import AppKit
import CAnyoneCore
import Observation
import SwiftUI
import Testing

@testable import AnyOneApp

@MainActor
struct WorkspaceTitleBarTests {
  private typealias Content = WorkspaceTitleBarContent
  private let now = Date(timeIntervalSince1970: 1_800_000_000)

  private func session(_ kind: String = "claude", cwd: String = "/project")
    -> WorkspaceSnapshot.Session
  {
    .make(
      cwd: cwd, agentKind: kind, model: "claude-opus-default", effort: "high",
      optionAsAlt: AnyoneAltBoth.rawValue, now: now)
  }

  private func quota(
    _ window: String, _ percent: Double, agent: String = "claude", account: UInt32 = 7,
    remaining: TimeInterval? = nil
  ) -> WorkspaceSnapshot.Quota {
    .init(
      agentKind: agent, accountID: account, window: window, usedPercent: percent,
      resetsAt: remaining.map { now.addingTimeInterval($0) }, observedAt: now,
      validUntil: now.addingTimeInterval(remaining ?? (window.hasSuffix("5h") ? 18_000 : 604_800)))
  }

  private var project: WorkspaceSnapshot.Project {
    .init(
      id: 1, name: "one-rust", root: "/project",
      git: .init(state: AnyoneGitReady.rawValue, branch: "main", changedFiles: 12))
  }

  private var system: WorkspaceSnapshot.SystemMetrics {
    .init(
      cpuPercent: 19, cpuHistory: [10, 15, 19], memUsedBytes: 54_653_458_842,
      memTotalBytes: 64 << 30)
  }

  @Test func hiddenSystemMetricsKeepTheRenderedSampleUntilShown() throws {
    let view = WorkspaceSystemMetricsView()
    let cpu = try #require(view.subviews.first)
    let graph = try #require(cpu.layer?.sublayers?.compactMap { $0 as? CAShapeLayer }.first)
    view.update(system)
    let oldPath = try #require(graph.path)

    view.setDetail(.minimal)
    let latest = WorkspaceSnapshot.SystemMetrics(
      cpuPercent: 50, cpuHistory: [25, 50], memUsedBytes: 2 << 30, memTotalBytes: 64 << 30)
    view.update(latest)
    #expect(view.isHidden && view.metrics == latest)
    #expect(graph.path == oldPath)
    #expect(cpu.accessibilityLabel() == "系统 CPU 19%")

    view.setDetail(.full)
    #expect(!view.isHidden && graph.path != oldPath)
    #expect(abs((graph.path?.currentPoint.y ?? 0) - 5.5) < 0.001)
    #expect(cpu.accessibilityLabel() == "系统 CPU 50%")
  }

  private var populatedSession: WorkspaceSnapshot.Session {
    var selected = session()
    selected.usage = .init(
      observedModel: "claude-opus-4-8", observedEffort: "xhigh",
      tokens: .init(input: 123_000, cacheRead: 612_000, cacheWrite: 57_000, output: 37_000),
      outputTokensPerSecond: 94.4, quotaAccountID: 7, quotaPartner: false, costUSD: 0.53)
    return selected
  }

  private var populated: Content {
    Content(
      project: project, session: populatedSession,
      quotas: [quota("5h", 0, remaining: 4 * 3600 + 53 * 60), quota("7d", 21, remaining: 406_800)],
      now: now)
  }

  @Test func copiesBorrowedSessionQuotaAndSystemTelemetry() throws {
    let copied = withTerminalText("claude") { kind in
      withTerminalText("observed") { model in
        withTerminalText("xhigh") { effort in
          withTerminalText("5h") { window in
            var session = AnyoneWorkspaceSession()
            session.observed_model = model
            session.observed_effort = effort
            session.tokens_input = 11
            session.tokens_cache_read = 22
            session.tokens_cache_write = 33
            session.tokens_output = 44
            session.tokens_reasoning = 5
            session.context_tokens = 66
            session.output_tokens_per_second = 94.4
            session.quota_account_id = 7
            session.quota_pool = AnyoneQuotaPrimary.rawValue
            session.cost_usd = 0.53
            var quota = AnyoneQuotaSnapshot(
              agent_kind: kind, account_id: 7, window: window, used_percent: 77.5,
              resets_at_ms: 1234, observed_at_ms: 1000, expires_at_ms: 1234)
            var history: [Float] = [12, 19, 11]
            return history.withUnsafeMutableBufferPointer { samples in
              withUnsafeMutablePointer(to: &session) { row in
                withUnsafeMutablePointer(to: &quota) { limit in
                  var raw = AnyoneWorkspaceSnapshot()
                  raw.sessions = UnsafePointer(row)
                  raw.session_count = 1
                  raw.quotas = UnsafePointer(limit)
                  raw.quota_count = 1
                  raw.system_cpu_percent = 11
                  raw.system_cpu_history = UnsafePointer(samples.baseAddress)
                  raw.system_cpu_history_count = samples.count
                  raw.system_mem_used_bytes = 100
                  raw.system_mem_total_bytes = 200
                  let copied = WorkspaceSnapshot(raw)
                  samples[0] = 99
                  row.pointee.tokens_input = 99
                  limit.pointee.used_percent = 99
                  return copied
                }
              }
            }
          }
        }
      }
    }
    let usage = try #require(copied.sessions.first?.usage)
    #expect(usage.observedModel == "observed")
    #expect(usage.observedEffort == "xhigh")
    #expect(
      usage.tokens
        == .init(input: 11, cacheRead: 22, cacheWrite: 33, output: 44, reasoning: 5, context: 66))
    #expect(usage.outputTokensPerSecond == 94.4)
    #expect(usage.quotaAccountID == 7 && usage.quotaPartner == false)
    #expect(usage.costUSD == 0.53)
    #expect(
      copied.quotas == [
        .init(
          agentKind: "claude", accountID: 7, window: "5h", usedPercent: 77.5,
          resetsAt: Date(timeIntervalSince1970: 1.234), observedAt: Date(timeIntervalSince1970: 1),
          validUntil: Date(timeIntervalSince1970: 1.234))
      ])
    #expect(
      copied.system
        == .init(cpuPercent: 11, cpuHistory: [12, 19, 11], memUsedBytes: 100, memTotalBytes: 200))
    var unknown = AnyoneWorkspaceSnapshot()
    unknown.system_cpu_percent = -1
    #expect(WorkspaceSnapshot(unknown).system == .init())
  }

  @Test func quotasRequireAgentAndNonzeroMatchingAccountAndHideExpiredPercentage() throws {
    var selected = session()
    selected.usage.quotaAccountID = 7
    selected.usage.quotaPartner = false
    let quotas = [
      quota("5h", 42, account: 6), quota("5h", 91, agent: "codex"),
      quota("5h", 88, remaining: -1), quota("7d", 21), quota("other", 12),
      quota("7d", 42, account: 0),
    ]
    let title = Content(session: selected, quotas: quotas, now: now)
    #expect(title.pools.count == 1)
    #expect(title.pools.first?.limits.map(\.window) == [.sevenDays])
    let weekly = try #require(title.pools.first?.limits.first)
    #expect(weekly.remainingText == "79%")
    #expect(weekly.resetsAt == nil)
    #expect(title.nextExpiration == now.addingTimeInterval(7 * 86400))
    let panel = WorkspaceQuotaContent(session: selected, quotas: quotas, now: now)
    let expired = try #require(panel.accounts.first?.primary.first)
    #expect(expired.percent == nil)
    #expect(expired.remainingText == "已过期")
    #expect(expired.accessibilityLabel.contains("已过期"))

    selected.usage.quotaAccountID = 0
    #expect(Content(session: selected, quotas: quotas, now: now).pools.isEmpty)
    let unknown = WorkspaceQuotaContent(session: selected, quotas: quotas, now: now)
    #expect(unknown.unmappedAgent == "claude" && !unknown.accounts.contains(where: \.current))
  }

  @Test func pathAndHelpUseSessionTitleAndObservedIdentity() {
    let ready = populated
    #expect(ready.branch == "main*")
    #expect(ready.path.hasPrefix("one-rust › main* › Claude · "))
    #expect(ready.model == "claude-opus-4-8 · xhigh")
    #expect(ready.pools.map(\.agent) == ["claude"])
    #expect(ready.pools.first?.limits.map(\.remainingText) == ["100%", "79%"])
    #expect(ready.metricsHelp?.contains("829k token") == true)
    #expect(ready.metricsHelp?.contains("$0.53") == true)
    #expect(ready.metricsHelp?.contains("94.4 t/s") == true)
    let withoutQuota = Content(project: project, session: populatedSession, now: now)
    #expect(withoutQuota.pools.isEmpty)
    #expect(withoutQuota.metricsValue == ready.metricsValue)
    #expect(ready.metricsValue?.contains("82.9 万 token") == true)
    #expect(ready.metricsValue?.contains("费用 0.53 美元") == true)
    #expect(ready.metricsValue?.contains("近期均速每秒 94.4 token") == true)

    var pending = project
    pending.git.state = AnyoneGitUnknown.rawValue
    #expect(Content(project: pending).branch == nil)
    pending.git.state = AnyoneGitNotRepository.rawValue
    #expect(Content(project: pending).branch == nil)
    var selected = session("codex")
    selected.usage.observedModel = ""
    let fallback = Content(session: selected, now: now)
    #expect(fallback.model == "claude-opus-default · high")
    #expect(fallback.pools.isEmpty && fallback.metricsHelp == nil)
    selected.usage.costUSD = 0
    #expect(Content(session: selected, now: now).metricsHelp == "费用 $0.00")
    selected.usage.costUSD = -1
    #expect(Content(session: selected, now: now).metricsHelp == nil)
    #expect(Content(session: session("shell")).title == "终端")
    #expect(Content(project: project).title == nil)
  }

  @Test func directoriesAndRatesFollowTheActiveSessionOnly() {
    let client = session("shell", cwd: "/project/client/Studio")
    let archive = session("shell", cwd: "/project-wt/archive/Studio")
    let first = Content(project: project, session: client)
    let second = Content(project: project, session: archive)
    #expect(first.folder == "client/Studio" && second.folder == "archive/Studio")
    #expect(first.branch == nil && second.branch == nil)
    let sidebar = WorkspaceSidebarContent(
      snapshot: .make(
        projects: [project], sessions: [client, archive], focused: client.id, appActive: true))
    #expect(sidebar.groups.first?.sessions.map(\.directoryLabel) == [first.folder, second.folder])
    #expect(populated.outputSpeed == "94.4 t/s")
    #expect(first.outputSpeed == nil && second.outputSpeed == nil)
    var noSpeed = populatedSession
    noSpeed.usage.outputTokensPerSecond = .infinity
    #expect(Content(session: noSpeed).outputSpeed == nil)
    noSpeed.usage.outputTokensPerSecond = 0
    #expect(Content(session: noSpeed).outputSpeed == nil)
    var hidden = QuotaPreferences()
    hidden.showsUsage = false
    #expect(Content(session: populatedSession, display: hidden).outputSpeed == nil)
  }

  @Test func formatsTokensCostAndSystemValuesAtBoundaries() {
    #expect(Content.tokenCount(999) == "999")
    #expect(Content.tokenCount(1000) == "1.0k")
    #expect(Content.tokenCount(8200) == "8.2k")
    #expect(Content.tokenCount(10_000) == "10k")
    #expect(Content.tokenCount(829_000) == "829k")
    #expect(Content.tokenCount(1_000_000) == "1.0M")
    #expect(Content.tokenCount(12_400_000) == "12.4M")
    let tokens = WorkspaceSnapshot.TokenUsage(
      input: 123_000, cacheRead: 612_000, cacheWrite: 57_000, output: 37_000,
      reasoning: 14_000, context: 123_000)
    #expect(tokens.total == 829_000)
    #expect(tokens.spoken == "82.9 万")
    #expect(tokens.help.contains("推理 14k · 上下文 123k"))
    #expect(WorkspaceSnapshot.TokenUsage(input: .max, output: 2).total == .max)
    #expect(Content.cost(0) == "$0.00")
    #expect(Content.cost(99.99) == "$99.99")
    #expect(Content.cost(100) == "$100")
    #expect(Content.speed(94.38) == "94.4")
    #expect(Content.speed(0.04) == "<0.1")
    #expect(WorkspaceSystemMetricsView.memoryUnits(system.memUsedBytes, multiplier: 10) == 509)
    #expect(WorkspaceSystemMetricsView.memoryUnits(system.memTotalBytes, multiplier: 1) == 64)
  }

  @Test func quotaChoicesFilterOnlyTheSelectedAccountAndKeepRiskBasedOnRemaining() throws {
    var active = session("codex")
    active.usage.quotaAccountID = 7
    active.usage.quotaPartner = false
    active.usage.costUSD = 1.25
    active.usage.tokens.input = 530
    let records = [
      quota("5h", 29, agent: "codex", remaining: 30),
      quota("7d", 85, agent: "codex", remaining: 15),
      quota("5h", 97, agent: "codex", account: 8, remaining: 55),
    ]
    var preferences = QuotaPreferences(window: .automatic, value: .used, style: .bar, threshold: 15)
    func title(_ target: WorkspaceSnapshot.Session?) -> Content {
      Content(session: target, quotas: records, now: now, display: preferences)
    }
    let current = title(active)
    let limit = try #require(current.pools.first?.limits.first)
    #expect(current.pools.first?.limits.count == 1)
    #expect(limit.displayText == "85%" && limit.severity == .amber)
    #expect(limit.accessibilityLabel == "7 天已用 85%")
    #expect(current.metricsHelp?.contains("$1.25") == true)
    #expect(current.nextExpiration == now.addingTimeInterval(15))
    preferences.window = .fiveHours
    preferences.showsUsage = false
    #expect(title(active).pools.first?.limits.map(\.displayText) == ["29%"])
    #expect(title(active).nextExpiration == now.addingTimeInterval(30))
    #expect(title(active).metricsHelp == nil && title(active).metricsValue == nil)
    preferences.window = .sevenDays
    preferences.colorsLowBalance = false
    #expect(title(active).pools.first?.limits.first?.severity == .normal)
    #expect(title(nil).pools.first?.limits.map(\.displayText) == ["97%"])
    #expect(title(session("shell")).pools == title(nil).pools)
    let expired = Content(
      session: active, quotas: records, now: now.addingTimeInterval(20), display: preferences)
    #expect(expired.pools.isEmpty && expired.nextExpiration == nil)
    let panel = WorkspaceQuotaContent(
      session: active, quotas: records, now: now, display: preferences)
    #expect(panel.accounts.first?.primary.map(\.displayText) == ["29%", "85%"])
    preferences.window = .both
    preferences.value = .remaining
    #expect(title(active).pools.first?.limits.map(\.displayText) == ["71%", "15%"])
  }

  @Test func settingsReflectInTheWindowAndStayPrivateInTestInstances() throws {
    _ = NSApplication.shared
    let instance = WorkspaceInstance.isolated(834)
    let main = MainWindow(size: .init(width: 1080, height: 560), instance: instance)
    let settings = SettingsState(page: .quotas)
    defer { main.window.close() }
    settings.connect(to: main)
    settings.quotas = .init(window: .sevenDays, value: .used, style: .text, threshold: 20)
    settings.metrics = true
    #expect(!settings.autoArchive && !main.autoArchive)
    settings.autoArchive = true
    #expect(main.autoArchive)
    settings.autoArchive = false
    #expect(!main.autoArchive)
    settings.motion = false
    settings.reminders = .init(breaks: true, recap: true)
    #expect(main.companionReminders == settings.reminders)
    settings.fontSize = .init(19)
    #expect(main.quotaPreferences == settings.quotas)
    #expect(main.titleContent.display.style == .text)
    #expect(main.showsSystemMetrics && !main.companionMotion)
    #expect(main.terminalFont.points == 19)
    settings.quotas.save(for: instance)
    #expect(QuotaPreferences.load(for: instance) == .init())
    let encoded = try JSONEncoder().encode(settings.quotas)
    #expect(QuotaPreferences.decode(encoded) == settings.quotas)
    var malformed = settings.quotas
    malformed.threshold = -1
    #expect(try QuotaPreferences.decode(JSONEncoder().encode(malformed)) == .init())
    #expect(QuotaPreferences.decode(Data("bad".utf8)) == .init())
  }

  @Test func freshStyleAndSavedChoicesAreIndependent() throws {
    #expect(QuotaPreferences().style == .bar)
    for style in QuotaPreferences.Style.allCases {
      let old = QuotaPreferences(
        window: .fiveHours, value: .used, style: style, threshold: 15,
        colorsLowBalance: false, showsUsage: false)
      #expect(try QuotaPreferences.decode(JSONEncoder().encode(old)) == old)
    }
  }

  @Test func firstLaunchKeepsBarsWhenOtherPreferencesAreLaterSaved() throws {
    let domain = "anyOne.tests.quotas.\(UUID().uuidString)"
    let defaults = try #require(UserDefaults(suiteName: domain))
    defer { defaults.removePersistentDomain(forName: domain) }
    defaults.set(true, forKey: "NSWindowRestoration")
    let fresh = QuotaPreferences.load(from: defaults, domain: domain)
    #expect(fresh.style == .bar)
    defaults.set(286, forKey: "workspaceSidebarWidth")
    #expect(QuotaPreferences.load(from: defaults, domain: domain) == fresh)
    defaults.removeObject(forKey: "workspaceQuotaPreferences")
    #expect(QuotaPreferences.load(from: defaults, domain: domain).style == .ring)
    let old = QuotaPreferences(
      window: .automatic, value: .used, style: .text, threshold: 10,
      colorsLowBalance: false, showsUsage: false)
    defaults.set(try JSONEncoder().encode(old), forKey: "workspaceQuotaPreferences")
    #expect(QuotaPreferences.load(from: defaults, domain: domain) == old)
  }

  @Test func onlySupportedAgentsCanClaimQuotaAndSpeedIsNotAnInstantaneousValue() {
    var pi = session("pi")
    pi.usage = .init(outputTokensPerSecond: 55, quotaAccountID: 7)
    let title = Content(session: pi, quotas: [quota("7d", 80, agent: "pi")], now: now)
    #expect(title.pools.isEmpty)
    #expect(title.outputSpeed == "55.0 t/s")
    let layout = WorkspaceToolbarLayout(
      width: 720, marked: false, content: title, metrics: true, hasTerminal: true)
    #expect(layout.showsSpeed && layout.pools.isEmpty && layout.pathWidth >= 248)
    #expect(title.speedHelp.contains("近期均速") && title.speedHelp.contains("加权"))
    #expect(!title.speedHelp.contains("刚刚"))
  }

  @Test func zeroExpiredAndUnavailableLimitsDoNotLookAlike() {
    let values = [
      quota("5h", 100), quota("5h", 50, remaining: -1), quota("5h", -1),
    ].map { Content.Quota(window: .fiveHours, quota: $0, now: now) }
    #expect(values.map(\.displayText) == ["0%", "已过期", "未提供"])
    #expect(values.allSatisfy { $0.resetsAt == nil })
    #expect(values.first?.severity == .red)
    #expect(values.dropFirst().allSatisfy { $0.severity == .normal })
  }

  @Test func lowBalancesRequireAnExplicitLiveOwnerAndTheCurrentModelPool() throws {
    func owner(_ kind: String, id: UInt32, model: String? = nil) -> WorkspaceSnapshot.Session {
      var row = session(kind)
      row.usage = .init(
        observedModel: model, quotaAccountID: id,
        quotaPartner: kind == "shell" || kind == "pi" ? nil : false)
      return row
    }
    let shared = (0..<3).map { _ in owner("codex", id: 7) }
    let other = owner("codex", id: 8)
    var shell = owner("shell", id: 7)
    shell.shellAgent = .init(kind: "codex", status: AnyoneRunning.rawValue)
    var ended = WorkspaceSnapshot.Session.make(agentKind: "codex", lifecycle: AnyoneExited.rawValue)
    ended.usage.quotaAccountID = 7
    ended.usage.quotaPartner = false
    var taken = WorkspaceSnapshot.Session.make(agentKind: "codex", displaced: true)
    taken.usage.quotaAccountID = 7
    taken.usage.quotaPartner = false
    var agy = owner("agy", id: 7, model: "Gemini 4")
    let owners =
      shared + [
        other, owner("codex", id: 0), owner("claude", id: 7), owner("pi", id: 7),
        shell, ended, taken,
      ]
    let records = [
      quota("5h", 77, agent: "codex"), quota("7d", 91, agent: "codex"),
      quota("7d", 100, agent: "codex", account: 8, remaining: -1),
      quota("5h", 10, agent: "agy"), quota("3p-5h", 90, agent: "agy"),
    ]
    let content = WorkspaceQuotaContent(
      session: shared[0], quotas: records, now: now, sessions: owners + [agy])
    #expect(
      content.accounts.filter { $0.agent == "codex" }.map(\.name) == [
        "Codex · 配置 1", "Codex · 配置 2",
      ])
    let hints = content.lowBalances(in: owners + [agy], excluding: shared[0].id)
    #expect(Set(hints.keys) == Set(shared.dropFirst().map(\.id)))
    #expect(hints.values.allSatisfy { $0.window == .sevenDays && $0.displayText == "9%" })
    agy.usage.observedModel = "3p-external"
    agy.usage.quotaPartner = true
    #expect(content.lowBalances(in: [agy], excluding: nil)[agy.id]?.displayText == "10%")
    for unknown in ["unidentified", "3p-"] {
      agy.usage.observedModel = unknown
      agy.usage.quotaPartner = nil
      #expect(content.lowBalances(in: [agy], excluding: nil).isEmpty)
      #expect(Content(session: agy, quotas: records, now: now).pools.isEmpty)
    }
    let hidden = WorkspaceQuotaContent(
      session: nil, quotas: records, now: now, display: .init(colorsLowBalance: false))
    #expect(hidden.lowBalances(in: owners, excluding: nil).isEmpty)
    let used = WorkspaceQuotaContent(
      session: nil, quotas: records, now: now, display: .init(value: .used, threshold: 5))
    #expect(used.lowBalances(in: owners, excluding: nil).isEmpty)
  }

  @Test func quotaDeadlinesRefreshTheSidebarAndOpenPanelWithoutNewSnapshots() throws {
    _ = NSApplication.shared
    let frame = NSRect(x: 0, y: 0, width: 1080, height: 560)
    let native = VisibleWorkspaceWindow(
      contentRect: frame, styleMask: .borderless, backing: .buffered, defer: false)
    var clock = now
    let main = MainWindow(size: frame.size, nativeWindow: native, titleClock: { clock })
    defer { main.windowWillClose(Notification(name: NSWindow.willCloseNotification)) }
    var current = session("claude")
    current.usage.quotaAccountID = 7
    current.usage.quotaPartner = false
    var background = session("codex")
    background.usage.quotaAccountID = 11
    background.usage.quotaPartner = false
    let limits = [
      quota("5h", 22, remaining: 400),
      quota("5h", 82, agent: "codex", account: 11, remaining: 300),
      quota("7d", 97, agent: "codex", account: 11, remaining: 200),
      quota("5h", 15, agent: "agy", remaining: 100),
    ]
    let snapshot = WorkspaceSnapshot.make(
      projects: [project], sessions: [current, background], focused: current.id, quotas: limits)
    main.updateWorkspace(snapshot)
    main.selectSession(current.id)
    main.updateWindowVisibility()
    #expect(main.titleContent.nextExpiration == now.addingTimeInterval(400))
    #expect(main.sidebarState.lowBalances[background.id]?.displayText == "3%")
    #expect(panel(Timer.self, in: main)?.fireDate == now.addingTimeInterval(200))
    let popup = WorkspaceQuotaPopover(
      WorkspaceQuotaContent(session: current, quotas: limits, now: clock))
    main.panels.present(popup, as: .quota)
    main.updateWorkspace(snapshot)
    for deadline in [100, 200, 300, 400] {
      let timer = try #require(panel(Timer.self, in: main))
      clock = now.addingTimeInterval(Double(deadline))
      #expect(timer.fireDate == clock)
      #expect(popup.nextExpiration == clock)
      timer.fire()
      if deadline == 200 {
        #expect(main.sidebarState.lowBalances[background.id]?.displayText == "18%")
      } else if deadline == 300 {
        #expect(main.sidebarState.lowBalances.isEmpty)
      }
    }
    #expect(main.titleContent.pools.isEmpty && popup.nextExpiration == nil)
    #expect(panel(Timer.self, in: main) == nil)
    #expect(main.snapshotValue == snapshot && main.selection == current.id)
  }

  @Test func revealingTheWindowRechecksHiddenQuotaDeadlines() throws {
    _ = NSApplication.shared
    let frame = NSRect(x: 0, y: 0, width: 720, height: 440)
    let native = VisibleWorkspaceWindow(
      contentRect: frame, styleMask: .borderless, backing: .buffered, defer: false)
    var clock = now
    let main = MainWindow(size: frame.size, nativeWindow: native, titleClock: { clock })
    defer { main.windowWillClose(Notification(name: NSWindow.willCloseNotification)) }
    let active = populatedSession
    var background = session()
    background.usage.quotaAccountID = 7
    background.usage.quotaPartner = false
    let snapshot = WorkspaceSnapshot.make(
      projects: [project], sessions: [active, background],
      quotas: [quota("5h", 95, remaining: 200)])
    main.updateWorkspace(snapshot)
    main.selectSession(active.id)
    #expect(main.sidebarState.lowBalances[background.id]?.remainingText == "5%")
    #expect(panel(Timer.self, in: main) == nil)
    clock = now.addingTimeInterval(250)
    main.updateWindowVisibility()
    #expect(main.titleContent.pools.isEmpty && main.sidebarState.lowBalances.isEmpty)
    #expect(panel(Timer.self, in: main) == nil && main.snapshotValue == snapshot)
  }

  @Test func lowQuotaBubbleCannotOutliveAnUnmappedObservation() throws {
    _ = NSApplication.shared
    let frame = NSRect(x: 0, y: 0, width: 720, height: 440)
    let native = VisibleWorkspaceWindow(
      contentRect: frame, styleMask: .borderless, backing: .buffered, defer: false)
    var clock = now
    let main = MainWindow(size: frame.size, nativeWindow: native, titleClock: { clock })
    defer { main.windowWillClose(Notification(name: NSWindow.willCloseNotification)) }
    let pi = session("pi")
    let limit = quota("5h", 99, remaining: 2)
    let snapshot = WorkspaceSnapshot.make(
      projects: [project], sessions: [pi], focused: pi.id, quotas: [limit])
    main.updateWorkspace(snapshot)
    main.selectSession(pi.id)
    main.updateWindowVisibility()
    #expect(panel(Timer.self, in: main) == nil)
    let companion = try #require(panel(CompanionController.self, in: main))
    let notice = try #require(CompanionNotice(.low(limit), in: snapshot, now: clock))
    companion.present(notice)
    let timer = try #require(panel(Timer.self, in: main))
    #expect(timer.fireDate == limit.resetsAt)
    clock = now.addingTimeInterval(2)
    timer.fire()
    #expect(main.sidebarState.notice == nil && panel(Timer.self, in: main) == nil)
  }

  @Test(arguments: [
    (69.999, Content.Quota.Severity.normal), (70, .amber), (89.999, .amber), (90, .red),
    (100, .red),
  ])
  private func quotaColorsUseRawPercent(value: Double, severity: Content.Quota.Severity) {
    #expect(
      Content.Quota(window: .fiveHours, quota: quota("5h", value), now: now).severity == severity)
  }

  @Test func quotaAccessibilityDescribesRemaining() {
    let limit = Content.Quota(
      window: .fiveHours, quota: quota("5h", 0, remaining: 4 * 3600 + 53 * 60), now: now)
    #expect(limit.accessibilityLabel == "5 小时剩余 100%")
  }

  @Test func sidebarAndQuotaHelpUseTheSameModelAndEffortWithoutRepeatingIt() {
    var source = session("agy")
    source.usage = .init(observedModel: "Gemini 4 Neon (High)", observedEffort: "high")
    #expect(source.modelSummary == "Gemini 4 Neon · high")
    source.usage.observedEffort = "xhigh"
    #expect(Content(session: source).model == "Gemini 4 Neon (High) · xhigh")
    source.usage.observedModel = "gemini-4-neon-xhigh"
    #expect(Content(session: source).model == "gemini-4-neon-xhigh")
    source.usage.observedEffort = "high"
    #expect(Content(session: source).model == "gemini-4-neon-xhigh · high")
  }

  @Test func subscriptionMenuRemainsAvailableWithoutAVisibleQuotaAndWithNoSelection() throws {
    _ = NSApplication.shared
    let frame = NSRect(x: 0, y: 0, width: 720, height: 440)
    let window = VisibleWorkspaceWindow(
      contentRect: frame, styleMask: .borderless, backing: .buffered, defer: false)
    let main = MainWindow(size: frame.size, instance: .isolated(12345), nativeWindow: window)
    defer { main.window.close() }
    let view = try #require(main.workspaceMenus().compactMap(\.submenu).first { $0.title == "显示" })
    let item = try #require(view.items.first { $0.title == "订阅额度…" })
    #expect(item.target === main)
    #expect(item.action == #selector(MainWindow.toggleQuotas))
    #expect(main.titleContent.pools.isEmpty)
    #expect(main.validateMenuItem(item))
    let pi = session("pi")
    let snapshot = WorkspaceSnapshot.make(
      projects: [project], sessions: [pi], focused: pi.id, quotas: [quota("5h", 15, agent: "codex")]
    )
    main.showSnapshot(snapshot, selected: pi.id, collapsed: [], now: now, preview: nil)
    #expect(main.titleContent.pools.isEmpty)
    #expect(main.validateMenuItem(item))
    #expect(
      WorkspaceQuotaContent(session: pi, quotas: snapshot.quotas, now: now)
        .accounts.first?.primary.first?.remainingText == "85%")
  }

  @Test func onlyTheVerifiedCheckoutCanShowItsGitBranchAndDirtyMarker() {
    let root = Content(project: project)
    #expect(root.branch == "main*" && root.directory?.label == nil)
    let nested = Content(project: project, session: session(cwd: "/project/apps/界面"))
    #expect(nested.directory?.label == "apps/界面")
    #expect(nested.path.hasPrefix("one-rust › apps/界面 › Claude"))
    #expect(nested.branch == nil)
    let external = Content(project: project, session: session("shell", cwd: "/project-wt/fix"))
    #expect(external.directory?.label == "project-wt/fix")
    #expect(external.branch == nil && !external.path.contains("main"))
    var verified = project
    verified.git.cwd = "/project-wt/fix/src"
    verified.git.worktree = "/project-wt/fix"
    verified.git.branch = "topic"
    let child = session("shell", cwd: "/project-wt/fix/src")
    let content = Content(project: verified, session: child)
    #expect(content.branch == "topic*" && content.folder == "fix/src")
    #expect(content.path.contains("fix/src › topic*"))
    #expect(Content(project: verified, session: session()).branch == nil)
  }

  @Test(arguments: ["", "relative", "/project/\0bad"])
  func invalidDirectoryHidesThePathAndBranch(cwd: String) {
    let invalid = Content(project: project, session: session(cwd: cwd))
    #expect(invalid.directory == nil && invalid.branch == nil)
  }

  @Test func aDelayedAliasCheckCannotRelabelAReopenedSession() {
    let source = session(cwd: "/alias")
    func snapshot(_ sessions: [WorkspaceSnapshot.Session]) -> WorkspaceSnapshot {
      WorkspaceSnapshot.make(projects: [project], sessions: sessions)
    }
    var checks = WorkspaceDirectoryChecks()
    let first = checks.update(snapshot([source]))
    #expect(first.count == 1)
    let unchanged = checks.update(snapshot([source]))
    #expect(unchanged.isEmpty)
    _ = checks.update(snapshot([]))
    let reopened = checks.update(snapshot([source]))
    #expect(reopened.count == 1)
    let acceptedOld = checks.accept(first)
    #expect(!acceptedOld)
    #expect(checks.rootAliases.isEmpty)
    let acceptedNew = checks.accept(reopened)
    #expect(acceptedNew)
    #expect(checks.rootAliases == [source.id])

    // Continue can replace an exited run without an intervening empty snapshot.
    var exited = source
    exited.finishedRunUS = 123
    let finished = checks.update(snapshot([exited]))
    let acceptedFinished = checks.accept(finished)
    #expect(acceptedFinished)
    let continued = checks.update(snapshot([source]))
    #expect(continued.count == 1)
    #expect(checks.rootAliases.isEmpty)
    let stale = checks.accept(finished)
    #expect(!stale)
    let acceptedContinued = checks.accept(continued)
    #expect(acceptedContinued)
    _ = checks.update(snapshot([]))
    #expect(checks.rootAliases.isEmpty)
  }

  @Test func resolvingAnAliasUpdatesTheBranchWithoutRetargetingPathActions() throws {
    let source = session(cwd: "/alias")
    let pending = Content(project: project, session: source)
    let verified = Content(project: project, session: source, rootAliases: [source.id])
    #expect(pending.branch == nil && verified.branch == "main*")
    let destination = try #require(pending.directory)
    #expect(verified.directory != destination)
    #expect(verified.directory?.hasSameDestination(as: destination) == true)
    #expect(verified.directory?.path == "/alias")
    let other = Content(project: project, session: session(cwd: "/other"))
    #expect(other.directory?.hasSameDestination(as: destination) == false)
  }

  @Test func repeatedTitleFollowsTheSameVisibleOrderAsTheSidebar() throws {
    _ = NSApplication.shared
    let main = MainWindow(size: NSSize(width: 720, height: 440), instance: .isolated(824))
    defer { main.window.close() }
    let other = WorkspaceSnapshot.Project(id: 2, name: "other", root: "/other")
    let separate = WorkspaceSnapshot.Session.make(
      projectID: other.id, cwd: other.root, agentKind: "shell", title: "构建")
    let repeated = (1...9).map { _ in
      WorkspaceSnapshot.Session.make(cwd: project.root, agentKind: "shell", title: "构建")
    }
    let selected = try #require(repeated.last)
    let snapshot = WorkspaceSnapshot.make(
      projects: [other, project], sessions: repeated + [separate], focused: selected.id)
    main.showSnapshot(snapshot, selected: selected.id, collapsed: [], now: now, preview: nil)
    func check(_ label: String?) {
      let hint = main.sidebarState.content.positionHint(for: selected.id)
      #expect(main.titleContent.positionLabel == label)
      #expect(main.titleContent.positionLabel == hint?.label)
      #expect(main.titleContent.positionHelp == hint?.help)
      #expect(main.titleContent.title == "构建")
      #expect(main.titleContent.path == "one-rust › main* › 构建")
    }
    check("#10")
    #expect(main.titleContent.positionHelp == "第 10 个可见会话")
    main.sidebarHost.rootView.toggleProject(other.id)
    check("⌘9")
    #expect(main.titleContent.positionHelp?.contains("按 ⌘9 切换") == true)
    main.sidebarHost.rootView.toggleProject(project.id)
    check(nil)
    main.revealProject(project.id)
    check("⌘9")
    main.setSidebarPreferences(.init(), persist: false)
    check("#10")
    main.updateWorkspace(.make(projects: [other, project], sessions: snapshot.sessions.reversed()))
    check("⌘2")
    main.updateWorkspace(.make(projects: [other, project], sessions: [selected, separate]))
    check(nil)
  }

  @Test func sidebarAndPathMenuUseTheSameDirectoryWithoutRenamingSessions() throws {
    _ = NSApplication.shared
    let main = MainWindow(size: NSSize(width: 900, height: 600))
    defer { main.window.close() }
    let first = session("shell", cwd: "/other/a/app")
    let second = session("shell", cwd: "/other/b/app")
    let third = session("shell", cwd: "/project/one\nline")
    let snapshot = WorkspaceSnapshot.make(
      projects: [project], sessions: [first, second, third, session("shell")])
    let group = try #require(WorkspaceSidebarContent(snapshot: snapshot).groups.first)
    #expect(group.git.branch == "main" && group.git.changedFiles == 12)
    #expect(group.sessions.map(\.title) == Array(repeating: "终端", count: 4))
    #expect(
      group.sessions.map(\.directoryLabel) == ["a/app", "b/app", "one\\nline", "project"])
    main.showSnapshot(snapshot, selected: third.id, collapsed: [1], now: now, preview: nil)
    let menu = try #require(main.pathMenu())
    #expect(main.titleContent.branch == nil)
    #expect(main.titleContent.directory == group.sessions[2].directory)
    #expect(main.titleContent.directory?.path == third.cwd)
    #expect(menu.items.first?.title == "会话启动目录  /project/one\\nline")
    #expect(menu.item(withTitle: "在此目录新建会话…")?.toolTip == "/project/one\\nline")
    #expect(menu.item(withTitle: "查看工作树改动")?.toolTip == "/project/one\\nline")
    main.selectSession(first.id)
    #expect(main.titleContent.directory?.label == "a/app")
    main.selectSession(try #require(snapshot.sessions.last?.id))
    #expect(main.titleContent.branch == "main*")
    #expect(main.pathMenu()?.items.first?.title == "项目根目录  /project")
    var plain = project
    plain.git.state = AnyoneGitNotRepository.rawValue
    main.updateWorkspace(
      WorkspaceSnapshot.make(projects: [plain], sessions: snapshot.sessions))
    #expect(main.pathMenu()?.item(withTitle: "查看工作树改动") == nil)
  }

  @Test func projectCopyConfirmsOnlyTheExactRootWithoutMovingFocus() throws {
    _ = NSApplication.shared
    let board = NSPasteboard.withUniqueName()
    defer { board.releaseGlobally() }
    let terminal = TerminalView(argv: [])
    let main = MainWindow(
      size: .init(width: 900, height: 600), terminal: terminal,
      writePathToPasteboard: { copyWorkspacePath($0, to: board) })
    defer { main.window.close() }
    let other = WorkspaceSnapshot.Project(id: 2, name: project.name, root: "/other/project")
    let root = session("shell")
    let checkout = session("shell", cwd: "/linked/project")
    let snapshot = WorkspaceSnapshot.make(projects: [project, other], sessions: [root, checkout])
    main.showSnapshot(snapshot, selected: root.id, collapsed: [2], now: now, preview: nil)
    try #require(main.window.makeFirstResponder(terminal))
    let revision = main.selectionRevision
    let groups = main.sidebarState.content.groups
    let active = try #require(groups.first { $0.id == project.id })
    let background = try #require(groups.first { $0.id == other.id })
    main.manageProject(active, .copy)
    #expect(board.string(forType: .string) == project.root)
    #expect(main.titleBarState.copyNotice == "已拷贝路径")
    main.manageProject(background, .copy)
    #expect(board.string(forType: .string) == other.root)
    #expect(main.titleBarState.copyNotice == nil)
    #expect(main.sidebarState.confirmsRootCopy(for: background))
    #expect(!main.sidebarState.confirmsRootCopy(for: active))
    #expect(main.selection == root.id && main.selectionRevision == revision)
    #expect(main.window.firstResponder === terminal)

    main.selectSession(checkout.id)
    #expect(main.sidebarState.copiedRoot == nil)
    main.manageProject(active, .copy)
    #expect(board.string(forType: .string) == project.root)
    #expect(main.titleContent.directory?.path == checkout.cwd)
    #expect(main.titleBarState.copyNotice == nil)
    #expect(main.sidebarState.confirmsRootCopy(for: active))
    main.selectSession(root.id)
    #expect(main.titleBarState.copyNotice == nil && main.sidebarState.copiedRoot == nil)

    main.manageProject(background, .copy)
    let marker = board.changeCount
    let replaced = WorkspaceSnapshot.Project(id: other.id, name: other.name, root: "/new/project")
    main.updateWorkspace(.make(projects: [project, replaced], sessions: snapshot.sessions))
    main.manageProject(background, .copy)
    #expect(board.changeCount == marker && main.sidebarState.copiedRoot == nil)
  }

  @Test func copyFeedbackTracksThePickedDirectoryWithoutASelectedSession() throws {
    _ = NSApplication.shared
    let main = MainWindow(
      size: .init(width: 900, height: 600), writePathToPasteboard: { _ in true })
    defer { main.window.close() }
    let root = WorkspaceSnapshot.Project(id: 1, name: "café", root: "/caf\u{e9}")
    main.updateWorkspace(.make(projects: [root, .init(id: 2, name: "B", root: "/b")]))
    let group = try #require(main.sidebarState.content.groups.first)
    main.manageProject(group, .copy)
    #expect(main.titleBarState.copyNotice != nil)
    // The displayed name is unchanged, but the copied bytes would differ.
    main.sidebarState.pickedDirectory = .init(
      project: root.id, root: root.root, cwd: "/cafe\u{301}")
    main.updateTitle()
    #expect(main.titleBarState.copiedDirectory == nil)
    main.manageProject(group, .copy)
    #expect(main.titleBarState.copyNotice == nil && main.sidebarState.confirmsRootCopy(for: group))
    main.projectContext = 2
    #expect(main.sidebarState.copiedRoot == nil)
  }

  @Test func pathMenuCopyDoesNotFollowSelectionOrSurviveAFailedWrite() throws {
    _ = NSApplication.shared
    let board = NSPasteboard.withUniqueName()
    defer { board.releaseGlobally() }
    let window = VisibleWorkspaceWindow(
      contentRect: .init(x: 0, y: 0, width: 900, height: 600),
      styleMask: .titled, backing: .buffered, defer: false)
    var succeeds = true
    let main = MainWindow(
      size: window.frame.size,
      writePathToPasteboard: { succeeds && copyWorkspacePath($0, to: board) }, nativeWindow: window)
    defer { window.close() }
    let first = session("shell", cwd: "/a/app")
    let second = session("shell", cwd: "/b/app")
    let snapshot = WorkspaceSnapshot.make(projects: [project], sessions: [first, second])
    main.showSnapshot(snapshot, selected: first.id, collapsed: [], now: now, preview: nil)
    let menu = try #require(main.pathMenu())
    let item = try #require(menu.item(withTitle: "拷贝目录路径"))
    let action = try #require(item.action)
    func copy() { NSApp.sendAction(action, to: item.target, from: item) }
    copy()
    #expect(board.string(forType: .string) == first.cwd)
    #expect(main.titleBarState.copyNotice == "已拷贝路径")
    main.selectSession(second.id)
    #expect(main.titleBarState.copyNotice == nil)
    let marker = board.changeCount
    copy()
    #expect(board.changeCount == marker && main.titleBarState.copyNotice == nil)
    main.selectSession(first.id)
    #expect(main.titleBarState.copyNotice == nil)
    copy()
    succeeds = false
    copy()
    #expect(main.titleBarState.copyNotice == nil)
    main.manageProject(try #require(main.sidebarState.content.groups.first), .copy)
    #expect(main.sidebarState.copiedRoot == nil)
  }

  @Test func folderUsesTheSelectedWorkingDirectoryAndFallsBackToTheProject() {
    _ = NSApplication.shared
    let main = MainWindow(size: NSSize(width: 720, height: 440))
    defer { main.window.close() }
    #expect(main.titleContent.directory?.path == nil)
    let source = session("shell")
    let other = WorkspaceSnapshot.Project(id: 1, name: "one-rust", root: "/checkout")
    let content = WorkspaceSnapshot.make(projects: [other], sessions: [source])
    main.updateWorkspace(content)
    #expect(main.titleContent.directory?.path == "/checkout")
    main.selectSession(source.id)
    #expect(main.titleContent.directory?.path == source.cwd)
    #expect(MainWindow.existingDirectory("file://something") == nil)
  }

  @Test func anExistingWorkspacePathCanContainALineBreak() throws {
    let folder = URL(filePath: "/tmp/anyone-\n\(UUID().uuidString)", directoryHint: .isDirectory)
    try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: false)
    defer { try? FileManager.default.removeItem(at: folder) }
    #expect(MainWindow.existingDirectory(folder.path)?.path == folder.path)
  }

  @Test func companionBubbleOpensTheCurrentTargetAndWithdrawsOnInputAndHide() async throws {
    _ = NSApplication.shared
    let frame = NSRect(x: 0, y: 0, width: 720, height: 440)
    let native = VisibleWorkspaceWindow(
      contentRect: frame, styleMask: .borderless, backing: .buffered, defer: false)
    let main = MainWindow(
      size: frame.size, instance: .isolated(124), nativeWindow: native)
    defer { native.close() }
    var target = WorkspaceSnapshot.Session.make(
      cwd: "/private/directory", title: "private prompt",
      lifecycle: AnyoneWaitingPermission.rawValue, unread: true, coreID: 71, now: now)
    target.runUS = 101
    var snapshot = WorkspaceSnapshot.make(projects: [project], sessions: [target], appActive: true)
    main.showSnapshot(snapshot, selected: nil, collapsed: [1], now: now, preview: nil)
    main.setCompanionMotion(false)
    try #require(main.snapshotPNG() != nil)
    snapshot.companionEvent = .waiting(target.id)
    try #require(main.hasVisibleCompanion && native.isKeyWindow)
    main.updateWorkspace(snapshot)
    try await poll(
      until: { main.sidebarState.notice != nil }, timeout: .seconds(10),
      interval: .milliseconds(10))
    try #require(main.sidebarState.notice?.message == "Claude 等你确认权限")
    #expect(main.selection == nil)
    let shown = try #require(main.sidebarState.notice)
    main.sidebarHost.rootView.openNotice(shown)
    #expect(main.selection == target.id && main.visibleSessionIDs == [target.id])
    #expect(main.sidebarState.notice == nil)
    main.updateWorkspace(snapshot)
    native.noteWorkspaceInteraction()
    await Task.yield()
    #expect(main.sidebarState.notice == nil)
    main.updateWorkspace(snapshot)
    main.setCompanionVisible(false)
    main.updateWorkspace(snapshot)
    await Task.yield()
    #expect(main.sidebarState.notice == nil)
  }

  @Test func recapWaitsForTheWorkspaceToBecomeKeyAndDoesNotRepeat() async throws {
    _ = NSApplication.shared
    let frame = NSRect(x: 0, y: 0, width: 800, height: 480)
    let native = VisibleWorkspaceWindow(
      contentRect: frame, styleMask: .borderless, backing: .buffered, defer: false)
    let main = MainWindow(size: frame.size, instance: .isolated(311), nativeWindow: native)
    defer { native.close() }
    var source = WorkspaceSnapshot.make(projects: [project], appActive: true)
    main.showSnapshot(source, selected: nil, collapsed: [], now: now, preview: nil)
    try #require(main.snapshotPNG() != nil)
    native.key = false
    main.setCompanionReminders(.init(recap: true))
    source.completedYesterday = 8
    source.companionEvent = .recap(20_261_215)
    main.updateWorkspace(source)
    await Task.yield()
    #expect(main.sidebarState.notice == nil)
    native.key = true
    main.windowDidBecomeKey(Notification(name: NSWindow.didBecomeKeyNotification))
    try await poll(
      until: { main.sidebarState.notice != nil }, timeout: .seconds(10),
      interval: .milliseconds(10))
    try #require(main.sidebarState.notice?.message == "昨日完成 8 轮")
    main.windowDidResignKey(Notification(name: NSWindow.didResignKeyNotification))
    main.updateWorkspace(source)
    main.windowDidBecomeKey(Notification(name: NSWindow.didBecomeKeyNotification))
    try await Task.sleep(for: .milliseconds(20))
    #expect(main.sidebarState.notice == nil)
  }

  @Test func headerAndFindOverlayFitWithoutMovingTheTerminalOrDivider() throws {
    let main = MainWindow(size: NSSize(width: 1353, height: 853))
    defer { main.window.close() }
    let scene = WorkspaceScenes.snapshot(busy: true)
    main.showSnapshot(
      scene, selected: scene.focused, collapsed: [3], now: WorkspaceScenes.now, preview: nil)
    let root = try #require(main.window.contentView)
    for (width, height, sidebar) in [(1353, 853, 308), (720, 440, 420), (720, 440, 240)] {
      main.window.setContentSize(NSSize(width: width, height: height))
      main.setSidebarPreferences(.init(width: CGFloat(sidebar)), persist: false)
      root.layoutSubtreeIfNeeded()
      let pane = main.terminalPane
      let before = pane.convert(pane.bounds, to: root)
      let bar = main.titleBar.convert(main.titleBar.bounds, to: root)
      #expect(bar.height == 44)
      #expect(before.width == CGFloat(width - sidebar))
      #expect(before.height == CGFloat(height - 44))
      main.findBar.isHidden = false
      root.layoutSubtreeIfNeeded()
      let find = main.findBar.convert(main.findBar.bounds, to: root)
      #expect(pane.convert(pane.bounds, to: root) == before)
      #expect(find.width == min(387, before.width - 24))
      #expect(find.height == 46)
      #expect(find.maxX == before.maxX - 16 && find.maxY == before.maxY - 6)
      #expect(before.contains(find))
      #expect(main.findBar.field.frame.width > 60)
      main.findBar.isHidden = true
    }
  }

  @Test func hiddenSidebarRestoresToolsWithoutCoveringTheTitle() throws {
    let main = MainWindow(size: .init(width: 720, height: 440), instance: .isolated(500))
    defer { main.window.close() }
    let scene = WorkspaceScenes.snapshot(busy: true)
    main.showSnapshot(
      scene, selected: scene.focused, collapsed: [3], now: WorkspaceScenes.now, preview: nil)
    for hidden in [true, false, true, false] {
      main.toggleSidebar(nil)
      main.window.contentView?.layoutSubtreeIfNeeded()
      #expect(main.titleBarState.sidebarHidden == hidden)
      let layout = WorkspaceToolbarLayout(
        width: 720, marked: true, content: main.titleContent, metrics: true,
        activity: main.titleBarState.activity != nil, hasTerminal: true, sidebarHidden: hidden)
      #expect((layout.settingsX != nil) == hidden)
      #expect((layout.historyX != nil) == hidden)
      if hidden {
        let find = try #require(layout.findX)
        let history = try #require(layout.historyX)
        let settings = try #require(layout.settingsX)
        #expect(history - find >= 28 && settings - history >= 28)
        #expect(layout.pathWidth >= 109)
        #expect(layout.quotaX + layout.quotaWidth / 2 <= find - 14)
      }
    }
  }

  @Test func compactMetricsLeaveTheTrailingEdgeOfTheTitleInteractive() throws {
    _ = NSApplication.shared
    let main = MainWindow(size: NSSize(width: 1200, height: 440))
    defer { main.window.close() }
    let selected = populatedSession
    var snapshot = WorkspaceSnapshot.make(
      projects: [project], sessions: [selected], focused: selected.id,
      quotas: [quota("5h", 0), quota("7d", 21)])
    snapshot.system = system
    main.showSnapshot(snapshot, selected: selected.id, collapsed: [], now: now, preview: nil)
    main.setSystemMetrics(true)
    try #require(main.snapshotPNG() != nil)
    try #require(main.titleDetail == .compact)
    let root = try #require(main.window.contentView)
    let metrics = try #require(
      root.subviews.flatMap(\.subviews).compactMap { $0 as? WorkspaceSystemMetricsView }.first)
    let bar = try #require(metrics.superview)
    let title = try #require(bar.subviews.first { $0 is NSHostingView<WorkspaceTitleBar> })
    let right = bar.bounds.maxX - WorkspaceToolbarLayout.trailing(.compact)
    let edge = NSPoint(x: right - 3, y: bar.bounds.midY)
    let hit = try #require(bar.hitTest(bar.convert(edge, to: root)))
    #expect(hit === title || hit.isDescendant(of: title))
    for metric in metrics.subviews where !metric.isHidden {
      let middle = NSPoint(x: metric.bounds.midX, y: metric.bounds.midY)
      #expect(bar.hitTest(metric.convert(middle, to: root)) === metric)
    }
  }

  @Test func networkRatesAreBoundToTheFullWidthSystemReadout() {
    let view = WorkspaceSystemMetricsView()
    var raw = AnyoneWorkspaceSnapshot()
    raw.system_network = (1_205_003, 318_202)
    #expect(WorkspaceSnapshot(raw).system.network == nil)
    raw.system_network_valid = true
    let metrics = WorkspaceSnapshot(raw).system
    view.update(metrics)
    #expect(view.subviews.contains { $0.accessibilityLabel() == "下载 1.2MB/s" && !$0.isHidden })
    #expect(view.subviews.contains { $0.accessibilityLabel() == "上传 318KB/s" && !$0.isHidden })
    view.setDetail(.compact)
    #expect(!view.subviews.contains { $0.toolTip?.contains("en 接口") == true && !$0.isHidden })
    var next = metrics
    next.network = .init(down: 0, up: 999_999)
    view.update(next)
    view.setDetail(.full)
    #expect(view.subviews.contains { $0.accessibilityLabel() == "下载 0B/s" && !$0.isHidden })
    #expect(view.subviews.contains { $0.accessibilityLabel() == "上传 1.0MB/s" && !$0.isHidden })
    view.update(.init())
    #expect(view.subviews.allSatisfy { $0.isHidden })
  }

  @Test(
    arguments: [720.0, 900, 1080, 1440],
    [(false, false), (false, true), (true, false), (true, true)])
  func toolbarReservesTheMarkerProjectAndHistoryBeforeAddingMetrics(
    width: CGFloat, options: (Bool, Bool)
  ) {
    let (marked, metrics) = options
    let slots = WorkspaceToolbarLayout(
      width: width, marked: marked, content: populated, metrics: metrics)
    #expect(slots.leading == (marked ? 232 : 116))
    #expect(slots.pathWidth >= 76)
    let half = slots.quotaWidth / 2
    #expect(slots.quotaX - half >= slots.leading + slots.pathWidth + 11)
    #expect(slots.quotaX + half + WorkspaceToolbarLayout.trailing(slots.detail) <= width)
    if !metrics { #expect(slots.detail == .minimal) }
  }

  @Test(
    arguments: [720.0, 800, 900, 1080, 1440],
    [(false, false), (false, true), (true, false), (true, true)])
  func activityEntryReservesRoomForProjectQuotasAndInstanceMarker(
    width: CGFloat, options: (Bool, Bool)
  ) {
    let (marked, metrics) = options
    let slots = WorkspaceToolbarLayout(
      width: width, marked: marked, content: populated, metrics: metrics, activity: true)
    #expect(slots.activityWidth == (marked && width == 720 ? 36 : 92))
    #expect(slots.leading == (marked ? 232 : 116) + slots.activityWidth)
    #expect(slots.pathWidth >= 76)
    let right = slots.quotaX + slots.quotaWidth / 2
    #expect(right + WorkspaceToolbarLayout.trailing(slots.detail) <= width)
  }

  @Test func togglingMetricsAndResizingAVisibleTitleDoesNotChangeTheQuotas() throws {
    _ = NSApplication.shared
    let main = MainWindow(size: NSSize(width: 1080, height: 440), instance: .isolated(12345))
    defer { main.window.close() }
    let selected = populatedSession
    let snapshot = WorkspaceSnapshot.make(
      projects: [project], sessions: [selected], focused: selected.id,
      quotas: [quota("5h", 2), quota("7d", 21)], system: system)
    main.showSnapshot(snapshot, selected: selected.id, collapsed: [], now: now, preview: nil)
    #expect(!main.showsSystemMetrics)
    #expect(main.titleDetail == .minimal)
    let content = main.titleContent
    main.setSystemMetrics(true)
    for (width, expected): (CGFloat, Content.Detail) in [
      (1440, .full), (1280, .compact), (1080, .minimal), (900, .minimal), (720, .minimal),
      (1440, .full),
    ] {
      main.window.setContentSize(NSSize(width: width, height: 440))
      try #require(main.snapshotPNG() != nil)
      #expect(main.titleDetail == expected)
      #expect(main.titleContent == content)
    }
    main.setSystemMetrics(false)
    try #require(main.snapshotPNG() != nil)
    #expect(main.titleDetail == .minimal)
    #expect(!SidebarPreferences.load(for: .isolated(12345)).systemMetrics)
  }

  @Test func narrowTitlesRetainTheTightestWindowBeforeShorteningThePath() throws {
    var current = populatedSession
    current.usage.outputTokensPerSecond = 76
    let content = Content(
      session: current, quotas: [quota("5h", 24), quota("7d", 94)], now: now,
      display: .init(value: .used))
    func slots(_ width: CGFloat) -> WorkspaceToolbarLayout {
      WorkspaceToolbarLayout(
        width: width, marked: false, content: content, metrics: true, returning: true,
        hasTerminal: true)
    }
    let roomy = slots(1480)
    #expect(roomy.detail == .full && roomy.showsSpeed)
    let focused = slots(1100)
    #expect(focused.detail == .minimal && focused.showsSpeed)
    let compact = slots(888)
    #expect(!compact.showsSpeed && compact.pools.first?.limits.count == 2)
    let narrow = slots(720)
    #expect(narrow.pools.first?.limits.map(\.displayText) == ["94%"])
    for width in stride(from: CGFloat(720), through: 1580, by: 20) {
      let slot = WorkspaceToolbarLayout(
        width: width, marked: true, content: content, metrics: true, activity: true,
        returning: true,
        hasTerminal: true)
      let find = try #require(slot.findX)
      #expect(slot.pathWidth >= 110)
      #expect(slot.leading + slot.pathWidth + 11 <= slot.quotaX - slot.quotaWidth / 2)
      #expect(slot.quotaX + slot.quotaWidth / 2 + 13 < find)
      #expect(find + 13 + WorkspaceToolbarLayout.trailing(slot.detail) <= width)
      if slot.detail != .minimal { #expect(slot.showsSpeed) }
      if slot.showsSpeed { #expect(slot.pools == content.pools) }
    }
  }

  @Test func systemOnlySnapshotUpdatesOnlyTheSystemView() async {
    _ = NSApplication.shared
    let selected = populatedSession
    let snapshot = WorkspaceSnapshot.make(
      projects: [project], sessions: [selected], focused: selected.id)
    let window = MainWindow(size: NSSize(width: 1440, height: 900))
    window.showSnapshot(snapshot, selected: selected.id, collapsed: [], now: now, preview: nil)

    var workspaceUpdates = 0
    var metricUpdates = 0
    let callbacks = WorkspaceCallbacks(io: TerminalEvents(), commands: .main) { update in
      switch update {
      case .snapshot(let value):
        workspaceUpdates += 1
        window.updateWorkspace(value)
      case .systemMetrics(let metrics):
        metricUpdates += 1
        window.updateSystemMetrics(metrics)
      default: Issue.record("Unexpected callback")
      }
    }
    callbacks.publish(snapshot)
    await deliveredUpdates()
    #expect(workspaceUpdates == 1)
    let title = window.titleContent
    var sidebarChanged = false
    withObservationTracking {
      #expect(window.visibleSessionIDs == [selected.id])
    } onChange: {
      MainActor.assumeIsolated { sidebarChanged = true }
    }
    var updated = snapshot
    updated.system = system
    callbacks.publish(updated)
    callbacks.publish(updated)
    await deliveredUpdates()
    #expect(workspaceUpdates == 1)
    #expect(metricUpdates == 1)
    #expect(!sidebarChanged)
    #expect(window.titleContent == title)
    #expect(window.displayedSystemMetrics == system)
    #expect(window.snapshotValue?.system == system)

    updated.quotas = [quota("5h", 70)]
    callbacks.publish(updated)
    await deliveredUpdates()
    #expect(workspaceUpdates == 2)
    #expect(window.titleContent != title)
  }

  private func deliveredUpdates() async {
    await withCheckedContinuation { done in
      DispatchQueue.main.async { done.resume() }
    }
  }

  @Test(arguments: [
    (Content.QuotaWindow.fiveHours, 0.0, nil as TimeInterval?, 17_999.0, 18_000.0 as TimeInterval?),
    (.fiveHours, 100, nil, 18_000, nil),
    (.sevenDays, 100, nil, 604_799, 604_800),
    (.sevenDays, 50, nil, 604_800, nil),
    (.fiveHours, 50, 30, 29, 30),
    (.fiveHours, 50, 30, 30, nil),
    (.fiveHours, 50, 30, 31, nil),
    (.fiveHours, 50, 20_000, 19_000, 20_000),
    (.sevenDays, -0.01, 30, 1, nil),
    (.sevenDays, 100.01, 30, 1, nil),
    (.sevenDays, Double.nan, 30, 1, nil),
  ])
  private func quotaValidity(
    window: Content.QuotaWindow, used: Double, reset: TimeInterval?, elapsed: TimeInterval,
    expiry: TimeInterval?
  ) {
    let observation = quota(window.rawValue, used, remaining: reset)
    let limit = Content.Quota(
      window: window, quota: observation, now: now.addingTimeInterval(elapsed))
    #expect(limit.percent == (expiry == nil ? nil : used))
    #expect(limit.expiresAt == expiry.map { now.addingTimeInterval($0) })
    #expect(limit.resetsAt == (expiry == nil ? nil : observation.resetsAt))
  }

  @Test(arguments: [900.0, 720.0])
  func quotaExpiresWithoutANewSnapshot(width: Double) throws {
    _ = NSApplication.shared
    let frame = NSRect(x: 0, y: 0, width: width, height: 440)
    let native = VisibleWorkspaceWindow(
      contentRect: frame, styleMask: .borderless, backing: .buffered, defer: false)
    var clock = Date()
    let window = MainWindow(size: frame.size, nativeWindow: native, titleClock: { clock })
    defer { window.windowWillClose(Notification(name: NSWindow.willCloseNotification)) }

    let selected = populatedSession
    let reset = clock.addingTimeInterval(3600)
    let limits: [WorkspaceSnapshot.Quota] = [
      .init(
        agentKind: "claude", accountID: 7, window: "5h", usedPercent: 23, resetsAt: reset,
        observedAt: clock, validUntil: reset),
      .init(
        agentKind: "claude", accountID: 7, window: "7d", usedPercent: 17,
        resetsAt: clock.addingTimeInterval(406_800), observedAt: clock,
        validUntil: clock.addingTimeInterval(406_800)),
    ]
    let snapshot = WorkspaceSnapshot.make(
      projects: [project], sessions: [selected], focused: selected.id, quotas: limits,
      system: system)
    window.updateWorkspace(snapshot)
    window.selectSession(selected.id)
    window.updateWindowVisibility()
    try #require(window.snapshotPNG() != nil)
    #expect(window.titleDetail == .minimal)
    #expect(fiveHourText(window.titleContent) == "77%")
    #expect(window.titleContent.nextExpiration == reset)
    let timer = try #require(panel(Timer.self, in: window))
    #expect(timer.fireDate == reset)
    clock = reset
    timer.fire()
    #expect(fiveHourText(window.titleContent) == nil)
    #expect(window.titleContent.pools.first?.limits.map(\.window) == [.sevenDays])
    #expect(window.snapshotValue == snapshot)
  }

  @Test func lastQuotaExpiryKeepsTheToolAndWidensTheMetrics() throws {
    _ = NSApplication.shared
    let frame = NSRect(x: 0, y: 0, width: 1080, height: 440)
    let native = VisibleWorkspaceWindow(
      contentRect: frame, styleMask: .borderless, backing: .buffered, defer: false)
    var clock = Date()
    let window = MainWindow(size: frame.size, nativeWindow: native, titleClock: { clock })
    defer { window.windowWillClose(Notification(name: NSWindow.willCloseNotification)) }

    let selected = populatedSession
    let reset = clock.addingTimeInterval(3600)
    let snapshot = WorkspaceSnapshot.make(
      projects: [project], sessions: [selected], focused: selected.id,
      quotas: [
        .init(
          agentKind: "claude", accountID: 7, window: "5h", usedPercent: 23, resetsAt: reset,
          observedAt: clock, validUntil: reset)
      ], system: system)
    window.updateWorkspace(snapshot)
    window.selectSession(selected.id)
    window.setSystemMetrics(true)
    window.updateWindowVisibility()
    try #require(window.snapshotPNG() != nil)
    try #require(window.titleContent.pools.count == 1)
    #expect(window.titleDetail == .compact)
    let timer = try #require(panel(Timer.self, in: window))
    #expect(timer.fireDate == reset)
    clock = reset
    timer.fire()
    // Let the same layout pass used for the initial reading report the wider metrics.
    try #require(window.snapshotPNG() != nil)
    #expect(window.titleContent.pools.isEmpty)
    #expect(window.titleContent.agent == "claude" && window.titleContent.outputSpeed != nil)
    #expect(window.titleDetail == .full)
    #expect(window.snapshotValue == snapshot)
  }

  @Test func weekOnlyAndUnavailableObservationsDoNotInventValues() throws {
    var codex = session("codex")
    codex.usage.quotaAccountID = 7
    codex.usage.quotaPartner = false
    let week = quota("7d", 51, agent: "codex")
    let content = Content(session: codex, quotas: [week], now: now)
    #expect(content.pools.first?.limits.map(\.window) == [.sevenDays])
    let expired = Content.Quota(
      window: .sevenDays, quota: week, now: now.addingTimeInterval(7 * 86400))
    #expect(expired.percent == nil && expired.resetsAt == nil && expired.expiresAt == nil)
  }

  @Test(arguments: [Double.nan, -.infinity, .infinity, -1, 101])
  func invalidQuotaPercentIsUnavailable(percent: Double) {
    let value = Content.Quota(window: .fiveHours, quota: quota("5h", percent), now: now)
    #expect(value.percent == nil && value.expiresAt == nil)
  }

  @Test func snapshotCutoffDoesNotInventAResetOrAssumeAWindowLength() {
    let cutoff = now.addingTimeInterval(17)
    let row = WorkspaceSnapshot.Quota(
      agentKind: "codex", accountID: 7, window: "5h", usedPercent: 64,
      resetsAt: nil, observedAt: now, validUntil: cutoff)
    let current = Content.Quota(window: .fiveHours, quota: row, now: now)
    #expect(current.expiresAt == cutoff && current.resetsAt == nil)
    #expect(Content.Quota(window: .fiveHours, quota: row, now: cutoff).displayText == "已过期")
  }

  @Test func quotaPanelSeparatesDirectoriesAndAgyPools() throws {
    var selected = session("agy")
    selected.usage.quotaAccountID = 11
    selected.usage.quotaPartner = false
    selected.usage.observedModel = "gemini-4-neon-high"
    let limits = [
      quota("5h", 1, agent: "agy", account: 7), quota("5h", 91, agent: "agy", account: 11),
      quota("3p-5h", 0, agent: "agy", account: 11),
      quota("3p-7d", 68, agent: "agy", account: 11, remaining: 1000),
      quota("7d", 24, agent: "codex", account: 11), quota("5h", 80, account: 0),
    ]
    let panel = WorkspaceQuotaContent(session: selected, quotas: limits, now: now)
    #expect(panel.accounts.map(\.name) == ["agy · 配置 2", "Codex", "agy · 配置 1"])
    let first = try #require(panel.accounts.first)
    #expect(first.current && panel.accounts.filter(\.current).count == 1)
    #expect(first.primary.map(\.remainingText) == ["9%"])
    #expect(first.partner.map(\.remainingText) == ["100%", "32%"])
    #expect(first.partner.first?.resetsAt == nil)
    #expect(panel.accounts[1].primaryGroup == "默认池")
    #expect(panel.accounts[1].primary.map(\.remainingText) == ["76%"])
    #expect(panel.accounts[2].primary.map(\.remainingText) == ["99%"])
    #expect(panel.nextExpiration == now.addingTimeInterval(1000))
    #expect(fiveHourText(Content(session: selected, quotas: limits, now: now)) == "9%")
    selected.usage.observedModel = "Gemini 4 Argon (Medium)"
    #expect(fiveHourText(Content(session: selected, quotas: limits, now: now)) == "9%")
    selected.usage.observedModel = "3p-other"
    selected.usage.quotaPartner = true
    #expect(fiveHourText(Content(session: selected, quotas: limits, now: now)) == "100%")
    selected.usage.observedModel = "unknown"
    selected.usage.quotaPartner = nil
    #expect(Content(session: selected, quotas: limits, now: now).pools.isEmpty)
    let shell = WorkspaceQuotaContent(session: session("shell"), quotas: limits, now: now)
    #expect(shell.accounts.count == 3 && !shell.accounts.contains(where: \.current))
    let empty = WorkspaceQuotaContent(session: nil, quotas: [], now: now)
    #expect(empty.accounts.map(\.agent) == ["codex", "agy"])
    #expect(empty.nextExpiration == nil && !empty.accounts.contains(where: \.current))
  }

  @Test func shellAgentChangesOnlyTheVisibleIdentityAndKeepsItsOwner() throws {
    var owner = session("shell")
    owner.shellAgent = .init(kind: "codex", status: AnyoneRunning.rawValue)
    let limits = [quota("5h", 92, agent: "codex", remaining: 300)]
    let initial = Content(session: owner, quotas: limits, now: now)
    #expect(initial.model == nil && initial.title == "Codex")
    #expect(initial.pools.map(\.agent) == ["codex"])
    owner.usage = .init(observedModel: "gpt-6.2-sol", observedEffort: "high")
    let active = Content(session: owner, quotas: limits, now: now)
    #expect(active.model == nil && active.pools == initial.pools)
    let source = WorkspaceSnapshot.make(
      projects: [project], sessions: [owner], runningCount: 1, focused: owner.id, appActive: true)
    let sidebar = WorkspaceSidebarContent(snapshot: source)
    let row = try #require(sidebar.groups.first?.sessions.first)
    #expect(row.id == owner.id && row.agent == "codex")
    #expect(row.title == "Codex" && row.status.running && row.inShell)
    #expect(row.model == "gpt-6.2-sol · high")
    #expect(owner.agentKind == "shell" && owner.lifecycle == AnyoneReady.rawValue)
    owner.shellAgent = nil
    let returned = Content(session: owner, quotas: limits, now: now)
    #expect(returned.model == nil && returned.pools == active.pools)
    #expect(WorkspacePresentation.title(owner) == "终端")
  }

  @Test func summaryTracksTheTightestActivePoolAcrossAccountsWithoutLeakingIntoAnAgent() throws {
    let records = [
      quota("7d", 80, agent: "codex", remaining: 360),
      quota("5h", 40, agent: "agy", remaining: 400),
      quota("3p-5h", 44, agent: "agy", remaining: 5),
      quota("3p-7d", 78, agent: "agy", remaining: -1),
    ]
    let title = Content(session: session("shell"), quotas: records, now: now)
    #expect(title.pools.map(\.agent) == ["codex", "agy"])
    #expect(title.pools.map(\.partner) == [false, true])
    #expect(title.pools.flatMap(\.limits).map(\.remainingText) == ["20%", "56%"])
    #expect(title.nextExpiration == now.addingTimeInterval(5))
    #expect(Content(quotas: records, now: now).pools == title.pools)
    let other = Content(session: session(), quotas: records, now: now)
    #expect(other.pools.isEmpty && other.nextExpiration == nil)
    var active = session("codex")
    active.usage.quotaAccountID = 7
    active.usage.quotaPartner = false
    let combined = Content(session: active, quotas: records, now: now)
    #expect(combined.pools.map(\.agent) == ["codex"])
    #expect(combined.nextExpiration == now.addingTimeInterval(360))
    let multiple = Content(
      session: session("shell"), quotas: records + [quota("5h", 96, agent: "codex", account: 8)],
      now: now.addingTimeInterval(5))
    #expect(multiple.pools.map(\.agent) == ["codex", "agy"])
    #expect(multiple.pools.map(\.partner) == [false, false])
    #expect(multiple.pools.flatMap(\.limits).map(\.remainingText) == ["4%", "60%"])
  }

  @Test func unselectedWorkspaceShowsRemainingWindowsAcrossPoolsAndAccounts() throws {
    let records = [
      quota("5h", 75, agent: "codex", account: 11, remaining: 80),
      quota("7d", 93, agent: "codex", account: 11, remaining: 40),
      quota("5h", 3, agent: "codex", account: 12, remaining: 60),
      quota("5h", 43, agent: "agy", account: 11, remaining: 70),
      quota("3p-7d", 12, agent: "agy", account: 11, remaining: 20),
      quota("5h", 0, remaining: 85),
      quota("7d", 21, remaining: 100),
      quota("5h", 88, agent: "codex", account: 0, remaining: 10),
    ]
    let title = Content(quotas: records, now: now)
    #expect(title.title == nil)
    #expect(title.pools.map(\.agent) == ["codex", "agy", "claude"])
    #expect(title.pools.flatMap(\.limits).map(\.remainingText) == ["7%", "57%", "79%"])
    #expect(title.pools[0].limits.last?.severity == .red)
    #expect(!title.pools.contains { $0.spoken.contains("账号") })
    // Hidden records expiring earlier cannot change the current minimum.
    #expect(title.nextExpiration == now.addingTimeInterval(40))
    let later = Content(quotas: records, now: now.addingTimeInterval(40))
    #expect(later.pools[0].limits.map(\.remainingText) == ["25%"])
    #expect(later.nextExpiration == now.addingTimeInterval(70))
  }

  @Test func unknownDoesNotBecomeFullAndRoundingKeepsVerySmallBalancesDistinct() {
    let inputs: [(Double, String)] = [(0, "100%"), (0.2, ">99%"), (99.8, "<1%"), (100, "0%")]
    for (used, expected) in inputs {
      let data = Content(quotas: [quota("5h", used)], now: now)
      #expect(data.pools.first?.limits.first?.remainingText == expected)
    }
    let invalid = [
      quota("5h", .nan), quota("7d", 120, agent: "codex"), quota("5h", -1, agent: "agy"),
      quota("3p-7d", 30, agent: "agy", remaining: 0),
    ]
    let unknown = Content(quotas: invalid, now: now)
    #expect(unknown.pools.isEmpty)
    #expect(unknown.nextExpiration == nil)
    #expect(Content.Quota(window: .fiveHours, quota: invalid[0], now: now).remainingText == "未提供")
  }

  @Test func quotaPanelCapsItsHeightAndKeepsSeparateReportTimes() throws {
    _ = NSApplication.shared
    let later = WorkspaceSnapshot.Quota(
      agentKind: "codex", accountID: 7, window: "7d", usedPercent: 40,
      resetsAt: nil, observedAt: now.addingTimeInterval(-60),
      validUntil: now.addingTimeInterval(604_740))
    let records = [quota("5h", 50, agent: "codex"), later]
    let content = WorkspaceQuotaContent(session: nil, quotas: records, now: now)
    #expect(content.accounts.first?.sharedObservation == nil)
    let many = (1...20).map { quota("5h", 25, agent: "agy", account: UInt32($0)) }
    let overflow = WorkspaceQuotaContent(session: nil, quotas: records + many, now: now)
    #expect(overflow.accounts.count == 21)
    let short = NSHostingView(rootView: WorkspaceQuotaView(content: content)).fittingSize
    let tall = NSHostingView(rootView: WorkspaceQuotaView(content: overflow)).fittingSize
    #expect(short.width == WorkspaceQuotaView.width && tall.width == short.width)
    #expect(short.height < tall.height && tall.height < 570)
  }

  private func fiveHourText(_ content: Content) -> String? {
    content.pools.first?.limits.first { $0.window == .fiveHours }?.remainingText
  }

}
