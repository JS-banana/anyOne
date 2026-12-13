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

  private func session(_ kind: String = "claude") -> WorkspaceSnapshot.Session {
    .init(
      id: UUID(), projectID: 1, cwd: "/project", agentKind: kind, profileID: nil,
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
    let title = try #require(Content(session: selected, quotas: quotas, now: now).session)
    #expect(title.segments.map(\.id) == [.quota(.fiveHours), .quota(.sevenDays)])
    guard case .quota(let expired) = title.segments[0],
      case .quota(let weekly) = title.segments[1]
    else {
      Issue.record("Expected quota segments")
      return
    }
    #expect(expired.percent == nil)
    #expect(expired.percentText == "—")
    #expect(expired.countdown == nil)
    #expect(expired.accessibilityLabel(showCountdown: true) == "5 小时用量未知")
    #expect(weekly.percentText == "21%")
    #expect(weekly.countdown == nil)
    #expect(weekly.resetsAt == nil)
    #expect(title.nextRefresh(for: .full, now: now) == now.addingTimeInterval(7 * 86400))

    selected.usage.quotaAccountID = 0
    #expect(Content(session: selected, quotas: quotas, now: now).session?.segments == [])
  }

  @Test func showsObservedIdentityAndOnlyAvailableSegments() throws {
    let ready = populated
    #expect(ready.branch == "main*")
    let title = try #require(ready.session)
    #expect(title.model == "claude-opus-4-8")
    #expect(title.effort == "xhigh")
    #expect(
      title.segments(for: .full).map(\.id) == [
        .quota(.fiveHours), .quota(.sevenDays), .tokens, .cost, .speed,
      ])
    #expect(
      title.segments(for: .compact).map(\.id) == [
        .quota(.fiveHours), .quota(.sevenDays), .tokens, .cost,
      ])
    #expect(title.segments(for: .minimal).map(\.id) == [.quota(.sevenDays)])

    var pending = project
    pending.git.state = AnyoneGitUnknown.rawValue
    #expect(Content(project: pending).branch == nil)
    pending.git.state = AnyoneGitNotRepository.rawValue
    #expect(Content(project: pending).branch == nil)

    var selected = session("codex")
    selected.usage.observedModel = ""
    let fallback = try #require(Content(session: selected, now: now).session)
    #expect(fallback.model == selected.model && fallback.effort == selected.effort)
    #expect(fallback.segments.isEmpty)
    selected.usage.costUSD = 0
    #expect(Content(session: selected, now: now).session?.segments == [.cost(0)])
    selected.usage.costUSD = -1
    #expect(Content(session: selected, now: now).session?.segments == [])
    let shell = try #require(Content(session: session("shell")).session)
    #expect(
      shell.agent == "shell" && shell.model == nil && shell.effort == nil && shell.segments.isEmpty)
    #expect(Content(project: project).session == nil)
  }

  @Test func formatsCountdownTokensCostAndSystemValuesAtBoundaries() {
    #expect(Content.countdown(59).short == "<1m")
    #expect(Content.countdown(59 * 60 + 59).short == "59m")
    #expect(Content.countdown(60 * 60).short == "1h0m")
    #expect(Content.countdown(24 * 3600 - 1).short == "23h59m")
    #expect(Content.countdown(24 * 3600).short == "1d0h")
    #expect(Content.countdown(4 * 86_400 + 17 * 3600).short == "4d17h")
    #expect(
      Content.nextCountdownRefresh(
        now: now.addingTimeInterval(13), nextReset: now.addingTimeInterval(95))
        == now.addingTimeInterval(60))
    #expect(
      Content.nextCountdownRefresh(
        now: now.addingTimeInterval(13), nextReset: now.addingTimeInterval(21))
        == now.addingTimeInterval(21))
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

  @Test func quotaColorsUseRawPercentAndAccessibilityIncludesVisibleCountdown() {
    for (value, severity): (Double, Content.Quota.Severity) in [
      (69.999, .normal), (70, .amber), (89.999, .amber), (90, .red), (100, .red),
    ] {
      #expect(
        Content.Quota(window: .fiveHours, quota: quota("5h", value), now: now).severity == severity)
    }
    let limit = Content.Quota(
      window: .fiveHours, quota: quota("5h", 0, remaining: 4 * 3600 + 53 * 60), now: now)
    #expect(limit.accessibilityLabel(showCountdown: true) == "5 小时用量 0%，4 小时 53 分后重置")
    #expect(limit.accessibilityLabel(showCountdown: false) == "5 小时用量 0%")
  }

  @Test func effortIsOnlyRemovedFromTheModelWhenTheSameBadgeIsVisible() throws {
    var source = session("agy")
    source.usage = .init(observedModel: "Gemini 4 Neon (High)", observedEffort: "high")
    let item = try #require(Content(session: source).session)
    #expect(item.displayedModel(showEffort: true) == "Gemini 4 Neon")
    #expect(item.effortBadge == "high")
    #expect(item.displayedModel(showEffort: false) == "Gemini 4 Neon (High)")
    source.usage.observedEffort = "xhigh"
    #expect(
      Content(session: source).session?.displayedModel(showEffort: true) == "Gemini 4 Neon (High)")
    source.usage.observedModel = "gemini-4-neon-xhigh"
    #expect(
      Content(session: source).session?.displayedModel(showEffort: true) == "gemini-4-neon-xhigh")
    #expect(Content(session: source).session?.effortBadge == nil)
    source.usage.observedEffort = "high"
    #expect(Content(session: source).session?.effortBadge == "high")
  }

  @Test func folderUsesTheSelectedWorkingDirectoryAndFallsBackToTheProject() {
    _ = NSApplication.shared
    let main = MainWindow(size: NSSize(width: 720, height: 440))
    defer { main.window.close() }
    #expect(main.workingDirectory == nil)
    let source = session("shell")
    let other = WorkspaceSnapshot.Project(id: 1, name: "one-rust", root: "/checkout")
    let content = WorkspaceSnapshot(
      projects: [other], profiles: [], sessions: [source],
      runningCount: 0, preventSleep: false, focused: nil, appActive: false, environmentRefresh: nil)
    main.updateWorkspace(content)
    #expect(main.workingDirectory == "/checkout")
    main.selectSession(source.id)
    #expect(main.workingDirectory == source.cwd)
    #expect(MainWindow.existingDirectory("file://something") == nil)
  }

  @Test func anExistingWorkspacePathCanContainALineBreak() throws {
    let folder = URL(filePath: "/tmp/anyone-\n\(UUID().uuidString)", directoryHint: .isDirectory)
    try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: false)
    defer { try? FileManager.default.removeItem(at: folder) }
    #expect(MainWindow.existingDirectory(folder.path)?.path == folder.path)
  }

  @Test func compactMetricsLeaveTheTrailingEdgeOfTheTitleInteractive() throws {
    _ = NSApplication.shared
    let main = MainWindow(size: NSSize(width: 900, height: 440))
    defer { main.window.close() }
    let selected = populatedSession
    var snapshot = WorkspaceSnapshot(
      projects: [project], profiles: [], sessions: [selected], runningCount: 0,
      preventSleep: false, focused: selected.id, appActive: false, environmentRefresh: nil,
      quotas: [quota("5h", 0), quota("7d", 21)])
    snapshot.system = system
    main.showSnapshot(snapshot, selected: selected.id, collapsed: [], now: now, preview: nil)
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
    for metric in metrics.subviews {
      let middle = NSPoint(x: metric.bounds.midX, y: metric.bounds.midY)
      #expect(bar.hitTest(metric.convert(middle, to: root)) === metric)
    }
  }

  @Test func toolbarKeepsTheTestIdentityAndProjectReadableAtMinimumWidth() {
    for width in [720.0, 900, 1080, 1440] {
      for leading in [116.0, 232] {
        for detail in [Content.Detail.minimal, .compact, .full] {
          let trailing = WorkspaceToolbarLayout.trailing(detail)
          let slots = WorkspaceTitleSlots(
            width: width, leading: leading, trailing: trailing,
            name: 56, branch: 123, capsule: 411, minimal: detail == .minimal)
          #expect(slots.nameWidth == 56)
          let end =
            leading + slots.nameWidth
            + (slots.branchWidth > 0 ? WorkspaceTitleSlots.gap + slots.branchWidth : 0)
          #expect(slots.center.minX >= end + 9)
          #expect(slots.center.maxX + trailing <= width)
          #expect(slots.branchWidth == 0 || slots.branchWidth >= 60)
        }
      }
    }
  }

  @Test func viewThatFitsUsesFullCompactAndMinimalLayouts() throws {
    _ = NSApplication.shared
    let window = NSWindow(
      contentRect: NSRect(x: 0, y: 0, width: 1440, height: 40), styleMask: .borderless,
      backing: .buffered, defer: false)
    var layout: Content.Detail?
    let hosting = NSHostingView(
      rootView: WorkspaceTitleBar(content: populated, onDetailChange: { layout = $0 }))
    window.contentView = hosting
    for (width, expected): (CGFloat, Content.Detail) in [
      (1440, .full), (900, .compact), (720, .minimal), (1440, .full),
    ] {
      window.setContentSize(NSSize(width: width, height: 40))
      hosting.layoutSubtreeIfNeeded()
      let image = try #require(hosting.bitmapImageRepForCachingDisplay(in: hosting.bounds))
      hosting.cacheDisplay(in: hosting.bounds, to: image)
      #expect(layout == expected)
    }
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

  @Test func wideningRefreshesCountdownWithoutANewSnapshot() throws {
    _ = NSApplication.shared
    var clock = now
    let window = MainWindow(size: NSSize(width: 900, height: 440), titleClock: { clock })
    let selected = populatedSession
    let snapshot = WorkspaceSnapshot(
      projects: [project], profiles: [], sessions: [selected], runningCount: 0,
      preventSleep: false, focused: selected.id, appActive: false, environmentRefresh: nil,
      quotas: [
        quota("5h", 23, remaining: 4 * 3600 + 53 * 60),
        quota("7d", 45, remaining: 406_800),
      ])
    window.updateWorkspace(snapshot)
    window.selectSession(selected.id)
    try #require(window.snapshotPNG() != nil)
    try #require(window.titleDetail == .compact)
    guard case .quota(let before) = window.titleContent.session?.segments.first else {
      Issue.record("Expected a 5h quota")
      return
    }
    #expect(before.countdown == "4h53m")

    clock = now.addingTimeInterval(30 * 60)
    window.window.setContentSize(NSSize(width: 1440, height: 440))
    try #require(window.snapshotPNG() != nil)
    #expect(window.titleDetail == .full)
    guard case .quota(let after) = window.titleContent.session?.segments.first else {
      Issue.record("Expected a 5h quota after widening")
      return
    }
    #expect(after.countdown == "4h23m")
    #expect(window.snapshotValue == snapshot)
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
    #expect(window.titleDetail == (width == 900 ? .compact : .minimal))
    #expect(fiveHourText(window.titleContent) == "23%")
    #expect(window.titleContent.session?.segments(for: .minimal).first?.id == .quota(.fiveHours))

    // Allow for CI delays before the main run loop can fire the countdown timer.
    let waitUntil = reset.addingTimeInterval(10)
    while fiveHourText(window.titleContent) == "23%", Date() < waitUntil {
      try await Task.sleep(for: .milliseconds(25))
    }
    #expect(fiveHourText(window.titleContent) == "—")
    #expect(window.titleContent.session?.segments(for: .minimal).first?.id == .quota(.sevenDays))
    #expect(window.snapshotValue == snapshot)
  }

  @Test func minimalLayoutSchedulesOnlyItsVisibleQuota() throws {
    let selected = populatedSession
    let title = try #require(
      Content(
        session: selected, quotas: [quota("7d", 91, remaining: 10), quota("5h", 4, remaining: 20)],
        now: now
      ).session)
    #expect(title.nextRefresh(for: .full, now: now) == now.addingTimeInterval(10))
    #expect(title.nextRefresh(for: .compact, now: now) == now.addingTimeInterval(10))
    #expect(title.nextRefresh(for: .minimal, now: now) == now.addingTimeInterval(10))
    let other = try #require(
      Content(
        session: selected, quotas: [quota("7d", 4, remaining: 10), quota("5h", 91, remaining: 20)],
        now: now
      ).session)
    #expect(other.nextRefresh(for: .minimal, now: now) == now.addingTimeInterval(20))
  }

  @Test func weekOnlyAndUnavailableObservationsDoNotInventValues() throws {
    var codex = session("codex")
    codex.usage.quotaAccountID = 7
    let week = quota("7d", 51, agent: "codex")
    let content = try #require(Content(session: codex, quotas: [week], now: now).session)
    #expect(content.segments(for: .minimal).map(\.id) == [.quota(.sevenDays)])
    for percent in [Double.nan, -.infinity, .infinity, -1, 101] {
      let value = Content.Quota(window: .fiveHours, quota: quota("5h", percent), now: now)
      #expect(value.percent == nil && value.expiresAt == nil)
    }
    for (value, expected): (Double, String) in [
      (0, "0%"), (0.2, "<1%"), (1, "1%"), (99, "99%"), (99.9, ">99%"), (100, "100%"),
    ] {
      let limit = Content.Quota(window: .fiveHours, quota: quota("5h", value), now: now)
      #expect(limit.percentText == expected)
    }
    let expired = Content.Quota(
      window: .sevenDays, quota: week, now: now.addingTimeInterval(7 * 86400))
    #expect(expired.percent == nil && expired.resetsAt == nil && expired.countdown == nil)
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
    #expect(first.primary.map(\.percentText) == ["91%"])
    #expect(first.partner.map(\.percentText) == ["0%", "68%"])
    #expect(first.partner.first?.resetsAt == nil)
    #expect(panel.accounts[1].primaryGroup == "默认池")
    #expect(panel.accounts[1].primary.map(\.percentText) == ["24%"])
    #expect(panel.accounts[2].primary.map(\.percentText) == ["1%"])
    #expect(panel.nextExpiration == now.addingTimeInterval(1000))
    #expect(fiveHourText(Content(session: selected, quotas: limits, now: now)) == "91%")
    selected.usage.observedModel = "Gemini 4 Argon (Medium)"
    #expect(fiveHourText(Content(session: selected, quotas: limits, now: now)) == "91%")
    selected.usage.observedModel = "unknown"
    #expect(Content(session: selected, quotas: limits, now: now).session?.segments == [])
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
    #expect(initial.session?.agent == "codex")
    #expect(initial.session?.model == nil && initial.session?.effort == nil)
    #expect(initial.overview.isEmpty && initial.session?.segments.isEmpty == true)
    owner.usage = .init(observedModel: "gpt-6.2-sol", observedEffort: "high")
    let active = Content(session: owner, quotas: limits, now: now)
    #expect(active.session?.model == "gpt-6.2-sol" && active.session?.effort == "high")
    let source = WorkspaceSnapshot(
      projects: [project], profiles: [], sessions: [owner], runningCount: 1,
      preventSleep: false, focused: owner.id, appActive: true, environmentRefresh: nil)
    let sidebar = WorkspaceSidebarContent(snapshot: source)
    let row = try #require(sidebar.groups.first?.sessions.first)
    #expect(row.id == owner.id && row.agent == "codex")
    #expect(row.title == "Codex" && row.status.running && row.inShell)
    #expect(owner.agentKind == "shell" && owner.lifecycle == AnyoneReady.rawValue)
    owner.shellAgent = nil
    let returned = Content(session: owner, quotas: limits, now: now)
    #expect(returned.session?.agent == "shell" && returned.session?.model == nil)
    #expect(WorkspacePresentation.title(owner) == "终端")
  }

  @Test func shellOverviewShowsOnlyUnambiguousActiveAccountsUntilTheirNextReset() throws {
    let records = [
      quota("7d", 80, agent: "codex", remaining: 360),
      quota("5h", 40, agent: "agy", remaining: 400),
      quota("3p-5h", 44, agent: "agy", remaining: 5),
      quota("3p-7d", 78, agent: "agy", remaining: -1),
    ]
    let title = Content(session: session("shell"), quotas: records, now: now)
    #expect(title.overview.map(\.agent) == ["codex", "agy"])
    #expect(title.overview.map(\.partner) == [false, true])
    #expect(title.overview.map(\.limit.percentText) == ["80%", "44%"])
    #expect(title.nextRefresh(for: .full, now: now) == now.addingTimeInterval(5))
    #expect(title.nextRefresh(for: .compact, now: now) == nil)
    #expect(Content(quotas: records, now: now).overview.isEmpty)
    #expect(title.remaining.isEmpty)
    let other = Content(session: session(), quotas: records, now: now)
    #expect(other.overview == title.overview && other.session?.segments.isEmpty == true)
    var active = session("codex")
    active.usage.quotaAccountID = 7
    let combined = Content(session: active, quotas: records, now: now)
    #expect(combined.overview.map(\.agent) == ["agy"])
    #expect(combined.session?.segments.map(\.id) == [.quota(.sevenDays)])
    #expect(combined.nextRefresh(for: .full, now: now) == now.addingTimeInterval(5))
    let sooner = Content(
      session: active, quotas: records + [quota("5h", 22, agent: "codex", remaining: 2)], now: now)
    #expect(sooner.nextRefresh(for: .full, now: now) == now.addingTimeInterval(2))
    let ambiguous = Content(
      session: session("shell"), quotas: records + [quota("5h", 76, agent: "codex", account: 8)],
      now: now.addingTimeInterval(5))
    #expect(ambiguous.overview.map(\.agent) == ["agy"])
    #expect(ambiguous.overview.first?.partner == false)
    #expect(ambiguous.overview.first?.limit.percentText == "40%")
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
    #expect(title.session == nil && title.overview.isEmpty)
    #expect(title.remaining.map(\.agent) == ["codex", "agy", "claude", "codex", "agy"])
    #expect(Set(title.remaining.map(\.id)).count == 5)
    #expect(title.remaining.map(\.number) == [1, nil, nil, 2, nil])
    #expect(title.remaining[0].limits.map(\.remainingText) == ["25%", "7%"])
    #expect(title.remaining[0].limits.last?.severity == .red)
    #expect(title.remaining[1].limits.first?.remainingText == "57%")
    #expect(title.remaining[2].limits.map(\.remainingText) == ["100%", "79%"])
    #expect(title.remaining[3].limits.first?.remainingText == "97%")
    #expect(title.remaining[4].partner && title.remaining[4].spoken.contains("7 天剩余 88%"))
    for detail in [Content.Detail.full, .compact, .minimal] {
      #expect(title.nextRefresh(for: detail, now: now) == now.addingTimeInterval(20))
    }
    let later = Content(quotas: records, now: now.addingTimeInterval(20))
    #expect(later.remaining.count == 4 && !later.remaining.contains(where: \.partner))
    #expect(
      later.nextRefresh(for: .minimal, now: now.addingTimeInterval(20))
        == now.addingTimeInterval(40))
    #expect(WorkspaceQuotaContent(session: nil, quotas: records, now: now).showsRemaining)
    #expect(!WorkspaceQuotaContent(session: session(), quotas: records, now: now).showsRemaining)
  }

  @Test func unknownDoesNotBecomeFullAndRoundingKeepsVerySmallBalancesDistinct() {
    let inputs: [(Double, String)] = [(0, "100%"), (0.2, ">99%"), (99.8, "<1%"), (100, "0%")]
    for (used, expected) in inputs {
      let data = Content(quotas: [quota("5h", used)], now: now)
      #expect(data.remaining.first?.limits.first?.remainingText == expected)
    }
    let invalid = [
      quota("5h", .nan), quota("7d", 120, agent: "codex"), quota("5h", -1, agent: "agy"),
      quota("3p-7d", 30, agent: "agy", remaining: 0),
    ]
    let unknown = Content(quotas: invalid, now: now)
    #expect(unknown.remaining.isEmpty)
    #expect(unknown.nextRefresh(for: .full, now: now) == nil)
    #expect(Content.Quota(window: .fiveHours, quota: invalid[0], now: now).remainingText == "—")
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
    guard let first = content.session?.segments.first, case .quota(let quota) = first,
      quota.window == .fiveHours
    else { return nil }
    return quota.percentText
  }

  private final class VisibleWindow: WorkspaceWindow {
    override var isVisible: Bool { true }
    override var occlusionState: NSWindow.OcclusionState { .visible }
  }
}
