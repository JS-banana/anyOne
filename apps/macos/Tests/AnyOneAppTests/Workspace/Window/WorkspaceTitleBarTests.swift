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
    .init(
      id: UUID(), projectID: 1, cwd: cwd, agentKind: kind, profileID: nil,
      model: "claude-opus-default", effort: "high", optionAsAlt: AnyoneAltBoth.rawValue,
      title: nil, lifecycle: AnyoneReady.rawValue, unread: false, coreID: nil,
      exitCode: nil, exitSignal: nil, lastError: nil, visible: false, displaced: false,
      createdAt: now, lastActiveAt: now)
  }

  private func quota(
    _ window: String, _ percent: Double, agent: String = "claude", account: UInt32 = 7,
    remaining: TimeInterval? = nil
  ) -> WorkspaceSnapshot.Quota {
    .init(
      agentKind: agent, accountID: account, window: window, usedPercent: percent,
      resetsAt: remaining.map { now.addingTimeInterval($0) }, observedAt: now)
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
      outputTokensPerSecond: 94.4, quotaAccountID: 7, costUSD: 0.53)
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
            session.cost_usd = 0.53
            var quota = AnyoneQuotaSnapshot(
              agent_kind: kind, account_id: 7, window: window, used_percent: 77.5,
              resets_at_ms: 1234, observed_at_ms: 1000)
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
    #expect(usage.quotaAccountID == 7)
    #expect(usage.costUSD == 0.53)
    #expect(
      copied.quotas == [
        .init(
          agentKind: "claude", accountID: 7, window: "5h", usedPercent: 77.5,
          resetsAt: Date(timeIntervalSince1970: 1.234), observedAt: Date(timeIntervalSince1970: 1))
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
    #expect(expired.remainingText == "暂无数据")
    #expect(expired.accessibilityLabel.contains("暂无数据"))

    selected.usage.quotaAccountID = 0
    #expect(Content(session: selected, quotas: quotas, now: now).pools.isEmpty)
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
    #expect(ready.metricsValue?.contains("输出速度每秒 94.4 token") == true)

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
      snapshot: .init(
        projects: [project], profiles: [], sessions: [client, archive], runningCount: 0,
        preventSleep: false, focused: client.id, appActive: true, environmentRefresh: nil))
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
    #expect(WorkspaceSystemMetricsView.memoryUnits(system.memUsedBytes, multiplier: 10) == 509)
    #expect(WorkspaceSystemMetricsView.memoryUnits(system.memTotalBytes, multiplier: 1) == 64)
  }

  @Test func quotaChoicesFilterOnlyTheSelectedAccountAndKeepRiskBasedOnRemaining() throws {
    var active = session("codex")
    active.usage.quotaAccountID = 7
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

  @Test func quotaColorsUseRawPercentAndAccessibilityDescribesRemaining() {
    for (value, severity): (Double, Content.Quota.Severity) in [
      (69.999, .normal), (70, .amber), (89.999, .amber), (90, .red), (100, .red),
    ] {
      #expect(
        Content.Quota(window: .fiveHours, quota: quota("5h", value), now: now).severity == severity)
    }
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
    let window = VisibleWindow(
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
    let snapshot = WorkspaceSnapshot(
      projects: [project], profiles: [], sessions: [pi], runningCount: 0,
      preventSleep: false, focused: pi.id, appActive: false, environmentRefresh: nil,
      quotas: [quota("5h", 15, agent: "codex")])
    main.showSnapshot(snapshot, selected: pi.id, collapsed: [], now: now, preview: nil)
    #expect(main.titleContent.pools.isEmpty)
    #expect(main.validateMenuItem(item))
    #expect(
      WorkspaceQuotaContent(session: pi, quotas: snapshot.quotas, now: now)
        .accounts.first?.primary.first?.remainingText == "85%")
  }

  @Test func onlyTheProjectRootCanShowItsGitBranchAndDirtyMarker() {
    let root = Content(project: project)
    #expect(root.branch == "main*" && root.directory?.label == nil)
    let nested = Content(project: project, session: session(cwd: "/project/apps/界面"))
    #expect(nested.directory?.label == "apps/界面")
    #expect(nested.path.hasPrefix("one-rust › apps/界面 › Claude"))
    #expect(nested.branch == nil)
    let external = Content(project: project, session: session("shell", cwd: "/project-wt/fix"))
    #expect(external.directory?.label == "project-wt/fix")
    #expect(external.branch == nil && !external.path.contains("main"))
    for cwd in ["", "relative", "/project/\0bad"] {
      let invalid = Content(project: project, session: session(cwd: cwd))
      #expect(invalid.directory == nil && invalid.branch == nil)
    }
  }

  @Test func aDelayedAliasCheckCannotRelabelAReopenedSession() {
    let source = session(cwd: "/alias")
    func snapshot(_ sessions: [WorkspaceSnapshot.Session]) -> WorkspaceSnapshot {
      WorkspaceSnapshot(
        projects: [project], profiles: [], sessions: sessions, runningCount: 0,
        preventSleep: false, focused: nil, appActive: false, environmentRefresh: nil)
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

  @Test func sidebarAndPathMenuUseTheSameDirectoryWithoutRenamingSessions() throws {
    _ = NSApplication.shared
    let main = MainWindow(size: NSSize(width: 900, height: 600))
    defer { main.window.close() }
    let first = session("shell", cwd: "/other/a/app")
    let second = session("shell", cwd: "/other/b/app")
    let third = session("shell", cwd: "/project/one\nline")
    let snapshot = WorkspaceSnapshot(
      projects: [project], profiles: [], sessions: [first, second, third, session("shell")],
      runningCount: 0, preventSleep: false, focused: nil, appActive: false, environmentRefresh: nil)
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
    #expect(menu.item(withTitle: "查看项目根目录改动")?.toolTip == project.root)
    main.selectSession(first.id)
    #expect(main.titleContent.directory?.label == "a/app")
    main.selectSession(try #require(snapshot.sessions.last?.id))
    #expect(main.titleContent.branch == "main*")
    #expect(main.pathMenu()?.items.first?.title == "项目根目录  /project")
    var plain = project
    plain.git.state = AnyoneGitNotRepository.rawValue
    main.updateWorkspace(
      WorkspaceSnapshot(
        projects: [plain], profiles: [], sessions: snapshot.sessions, runningCount: 0,
        preventSleep: false, focused: nil, appActive: false, environmentRefresh: nil))
    #expect(main.pathMenu()?.item(withTitle: "查看项目根目录改动") == nil)
  }

  @Test func folderUsesTheSelectedWorkingDirectoryAndFallsBackToTheProject() {
    _ = NSApplication.shared
    let main = MainWindow(size: NSSize(width: 720, height: 440))
    defer { main.window.close() }
    #expect(main.titleContent.directory?.path == nil)
    let source = session("shell")
    let other = WorkspaceSnapshot.Project(id: 1, name: "one-rust", root: "/checkout")
    let content = WorkspaceSnapshot(
      projects: [other], profiles: [], sessions: [source],
      runningCount: 0, preventSleep: false, focused: nil, appActive: false, environmentRefresh: nil)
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
    let native = VisibleWindow(
      contentRect: frame, styleMask: .borderless, backing: .buffered, defer: false)
    let main = MainWindow(
      size: frame.size, instance: .isolated(124), nativeWindow: native)
    defer { native.close() }
    let target = WorkspaceSnapshot.Session(
      id: UUID(), projectID: 1, cwd: "/private/directory", agentKind: "claude", profileID: nil,
      model: nil, effort: nil, optionAsAlt: 0, title: "private prompt",
      lifecycle: AnyoneWaitingPermission.rawValue,
      unread: true, coreID: 71, exitCode: nil, exitSignal: nil, lastError: nil, visible: false,
      displaced: false, createdAt: now, lastActiveAt: now)
    var snapshot = WorkspaceSnapshot(
      projects: [project], profiles: [], sessions: [target],
      runningCount: 0, preventSleep: false, focused: nil, appActive: true, environmentRefresh: nil)
    main.showSnapshot(snapshot, selected: nil, collapsed: [1], now: now, preview: nil)
    main.setCompanionMotion(false)
    try #require(main.snapshotPNG() != nil)
    let root = try #require(native.contentView)
    let bar = try #require(
      root.subviews.flatMap(\.subviews).compactMap { $0 as? NSHostingView<WorkspaceTitleBar> }.first
    )
    snapshot.companionEvent = .waiting(target.id)
    try #require(main.hasVisibleCompanion && native.isKeyWindow)
    main.updateWorkspace(snapshot)
    let deadline = ContinuousClock.now + .seconds(10)
    while bar.rootView.notice == nil && ContinuousClock.now < deadline {
      try await Task.sleep(for: .milliseconds(10))
    }
    try #require(bar.rootView.notice?.message == "Claude 等你确认权限")
    #expect(main.selection == nil)
    bar.rootView.openNotice()
    #expect(main.selection == target.id && main.visibleSessionIDs == [target.id])
    #expect(bar.rootView.notice == nil)
    main.updateWorkspace(snapshot)
    native.noteWorkspaceInteraction()
    await Task.yield()
    #expect(bar.rootView.notice == nil)
    main.updateWorkspace(snapshot)
    main.setCompanionVisible(false)
    main.updateWorkspace(snapshot)
    await Task.yield()
    #expect(bar.rootView.notice == nil)
  }

  @Test func recapWaitsForTheWorkspaceToBecomeKeyAndDoesNotRepeat() async throws {
    _ = NSApplication.shared
    let frame = NSRect(x: 0, y: 0, width: 800, height: 480)
    let native = VisibleWindow(
      contentRect: frame, styleMask: .borderless, backing: .buffered, defer: false)
    let main = MainWindow(size: frame.size, instance: .isolated(311), nativeWindow: native)
    defer { native.close() }
    var source = WorkspaceSnapshot(
      projects: [project], profiles: [], sessions: [], runningCount: 0,
      preventSleep: false, focused: nil, appActive: true, environmentRefresh: nil)
    main.showSnapshot(source, selected: nil, collapsed: [], now: now, preview: nil)
    try #require(main.snapshotPNG() != nil)
    let bar = try #require(
      native.contentView?.subviews.flatMap(\.subviews)
        .compactMap { $0 as? NSHostingView<WorkspaceTitleBar> }.first)
    native.key = false
    main.setCompanionReminders(.init(recap: true))
    source.completedYesterday = 8
    source.companionEvent = .recap(20_261_215)
    main.updateWorkspace(source)
    await Task.yield()
    #expect(bar.rootView.notice == nil)
    native.key = true
    main.windowDidBecomeKey(Notification(name: NSWindow.didBecomeKeyNotification))
    let deadline = ContinuousClock.now + .seconds(10)
    while bar.rootView.notice == nil && ContinuousClock.now < deadline {
      try await Task.sleep(for: .milliseconds(10))
    }
    try #require(bar.rootView.notice?.message == "昨日完成 8 轮")
    main.windowDidResignKey(Notification(name: NSWindow.didResignKeyNotification))
    main.updateWorkspace(source)
    main.windowDidBecomeKey(Notification(name: NSWindow.didBecomeKeyNotification))
    try await Task.sleep(for: .milliseconds(20))
    #expect(bar.rootView.notice == nil)
  }

  @Test func compactMetricsLeaveTheTrailingEdgeOfTheTitleInteractive() throws {
    _ = NSApplication.shared
    let main = MainWindow(size: NSSize(width: 720, height: 440))
    defer { main.window.close() }
    let selected = populatedSession
    var snapshot = WorkspaceSnapshot(
      projects: [project], profiles: [], sessions: [selected], runningCount: 0,
      preventSleep: false, focused: selected.id, appActive: false, environmentRefresh: nil,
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

  @Test func toolbarReservesTheMarkerProjectAndHistoryBeforeAddingMetrics() {
    for width in [720.0, 900, 1080, 1440] {
      for marked in [false, true] {
        for metrics in [false, true] {
          let slots = WorkspaceToolbarLayout(
            width: width, marked: marked, quotas: true, metrics: metrics)
          #expect(slots.leading == (marked ? 232 : 116))
          #expect(slots.pathWidth >= 76)
          let half = WorkspaceToolbarLayout.quotaWidth / 2
          #expect(slots.quotaX - half >= slots.leading + slots.pathWidth + 11)
          #expect(slots.quotaX + half + WorkspaceToolbarLayout.trailing(slots.detail) <= width)
          if !metrics { #expect(slots.detail == .minimal) }
        }
      }
    }
  }

  @Test func activityEntryReservesRoomForProjectQuotasAndInstanceMarker() {
    for width in [720.0, 800, 900, 1080, 1440] {
      for marked in [false, true] {
        for metrics in [false, true] {
          let slots = WorkspaceToolbarLayout(
            width: width, marked: marked, quotas: true, metrics: metrics, activity: true)
          #expect(slots.activityWidth == (marked && width == 720 ? 36 : 92))
          #expect(slots.leading == (marked ? 232 : 116) + slots.activityWidth)
          #expect(slots.pathWidth >= 76)
          let right = slots.quotaX + WorkspaceToolbarLayout.quotaWidth / 2
          #expect(right + WorkspaceToolbarLayout.trailing(slots.detail) <= width)
        }
      }
    }
  }

  @Test func togglingMetricsAndResizingAVisibleTitleDoesNotChangeTheQuotas() throws {
    _ = NSApplication.shared
    let main = MainWindow(size: NSSize(width: 1080, height: 440), instance: .isolated(12345))
    defer { main.window.close() }
    let selected = populatedSession
    let snapshot = WorkspaceSnapshot(
      projects: [project], profiles: [], sessions: [selected], runningCount: 0,
      preventSleep: false, focused: selected.id, appActive: false, environmentRefresh: nil,
      quotas: [quota("5h", 2), quota("7d", 21)], system: system)
    main.showSnapshot(snapshot, selected: selected.id, collapsed: [], now: now, preview: nil)
    #expect(!main.showsSystemMetrics)
    #expect(main.titleDetail == .minimal)
    let content = main.titleContent
    main.setSystemMetrics(true)
    for (width, expected): (CGFloat, Content.Detail) in [
      (1080, .full), (900, .compact), (720, .minimal), (1080, .full),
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

  @Test func systemOnlySnapshotUpdatesOnlyTheSystemView() async {
    _ = NSApplication.shared
    let selected = populatedSession
    let snapshot = WorkspaceSnapshot(
      projects: [project], profiles: [], sessions: [selected], runningCount: 0,
      preventSleep: false, focused: selected.id, appActive: false, environmentRefresh: nil)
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
  func quotaExpiresWithoutANewSnapshot(width: Double) async throws {
    _ = NSApplication.shared
    let frame = NSRect(x: 0, y: 0, width: width, height: 440)
    let native = VisibleWindow(
      contentRect: frame, styleMask: .borderless, backing: .buffered, defer: false)
    let window = MainWindow(size: frame.size, nativeWindow: native)
    defer { window.windowWillClose(Notification(name: NSWindow.willCloseNotification)) }

    let selected = populatedSession
    let clock = Date()
    let reset = clock.addingTimeInterval(2)
    let limits: [WorkspaceSnapshot.Quota] = [
      .init(
        agentKind: "claude", accountID: 7, window: "5h", usedPercent: 23, resetsAt: reset,
        observedAt: clock),
      .init(
        agentKind: "claude", accountID: 7, window: "7d", usedPercent: 17,
        resetsAt: clock.addingTimeInterval(406_800), observedAt: clock),
    ]
    let snapshot = WorkspaceSnapshot(
      projects: [project], profiles: [], sessions: [selected], runningCount: 0,
      preventSleep: false, focused: selected.id, appActive: false, environmentRefresh: nil,
      quotas: limits, system: system)
    window.updateWorkspace(snapshot)
    window.selectSession(selected.id)
    window.updateWindowVisibility()
    try #require(window.snapshotPNG() != nil)
    #expect(window.titleDetail == .minimal)
    #expect(fiveHourText(window.titleContent) == "77%")
    #expect(window.titleContent.nextExpiration == reset)
    // An expiration deadline is enough. No periodic countdown is displayed.
    let waitUntil = reset.addingTimeInterval(10)
    while fiveHourText(window.titleContent) == "77%", Date() < waitUntil {
      try await Task.sleep(for: .milliseconds(25))
    }
    #expect(fiveHourText(window.titleContent) == nil)
    #expect(window.titleContent.pools.first?.limits.map(\.window) == [.sevenDays])
    #expect(window.snapshotValue == snapshot)
  }

  @Test func weekOnlyAndUnavailableObservationsDoNotInventValues() throws {
    var codex = session("codex")
    codex.usage.quotaAccountID = 7
    let week = quota("7d", 51, agent: "codex")
    let content = Content(session: codex, quotas: [week], now: now)
    #expect(content.pools.first?.limits.map(\.window) == [.sevenDays])
    for percent in [Double.nan, -.infinity, .infinity, -1, 101] {
      let value = Content.Quota(window: .fiveHours, quota: quota("5h", percent), now: now)
      #expect(value.percent == nil && value.expiresAt == nil)
    }
    let expired = Content.Quota(
      window: .sevenDays, quota: week, now: now.addingTimeInterval(7 * 86400))
    #expect(expired.percent == nil && expired.resetsAt == nil && expired.expiresAt == nil)
  }

  @Test func quotaPanelSeparatesDirectoriesAndAgyPools() throws {
    var selected = session("agy")
    selected.usage.quotaAccountID = 11
    selected.usage.observedModel = "gemini-4-neon-high"
    let limits = [
      quota("5h", 1, agent: "agy", account: 7), quota("5h", 91, agent: "agy", account: 11),
      quota("3p-5h", 0, agent: "agy", account: 11),
      quota("3p-7d", 68, agent: "agy", account: 11, remaining: 1000),
      quota("7d", 24, agent: "codex", account: 11), quota("5h", 80, account: 0),
    ]
    let panel = WorkspaceQuotaContent(session: selected, quotas: limits, now: now)
    #expect(panel.accounts.map(\.name) == ["agy · 账号 2", "Codex", "agy · 账号 1"])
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
    #expect(fiveHourText(Content(session: selected, quotas: limits, now: now)) == "100%")
    selected.usage.observedModel = "unknown"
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
    let source = WorkspaceSnapshot(
      projects: [project], profiles: [], sessions: [owner], runningCount: 1,
      preventSleep: false, focused: owner.id, appActive: true, environmentRefresh: nil)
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
    #expect(Content.Quota(window: .fiveHours, quota: invalid[0], now: now).remainingText == "暂无数据")
  }

  @Test func quotaPanelCapsItsHeightAndKeepsSeparateReportTimes() throws {
    _ = NSApplication.shared
    let later = WorkspaceSnapshot.Quota(
      agentKind: "codex", accountID: 7, window: "7d", usedPercent: 40,
      resetsAt: nil, observedAt: now.addingTimeInterval(-60))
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

  private final class VisibleWindow: WorkspaceWindow {
    override var isVisible: Bool { true }
    var key = true
    override var isKeyWindow: Bool { key }
    override var occlusionState: NSWindow.OcclusionState { .visible }
  }
}
