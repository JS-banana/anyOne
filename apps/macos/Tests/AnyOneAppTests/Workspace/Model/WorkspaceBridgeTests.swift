import CAnyoneCore
import Foundation
import Testing
import UserNotifications

@testable import AnyOneApp

/// Decodes the core's fixed samples through the real C callback. A stale
/// header, a Swift build that kept an old layout, a swapped field, or a wrong
/// array stride or count reads something else. Mirrors
/// `crates/anyone-core/src/ffi/workspace/sample.rs`; change both together.
@Suite struct WorkspaceBridgeTests {
  private final class Box: @unchecked Sendable {
    var snapshots: [WorkspaceSnapshot] = []
    var kinds: [UInt32] = []
  }

  private static func decode(variant: UInt32) throws -> WorkspaceSnapshot {
    let box = Box()
    let status = anyone_workspace_sample(
      variant,
      { ctx, event in
        guard let ctx, let event else { return }
        let box = Unmanaged<Box>.fromOpaque(ctx).takeUnretainedValue()
        box.kinds.append(event.pointee.kind)
        if let snapshot = event.pointee.snapshot {
          box.snapshots.append(WorkspaceSnapshot(snapshot.pointee))
        }
      }, Unmanaged.passUnretained(box).toOpaque())
    #expect(status == UInt32(AnyoneOk.rawValue))
    #expect(box.kinds == [UInt32(AnyoneWorkspaceUpdated.rawValue)])
    return try #require(box.snapshots.first)
  }

  private static func long(_ label: String) -> String {
    String(repeating: "\(label)/项目/👩‍💻/", count: 12)
  }

  private static func uuid(_ row: Int) -> UUID {
    UUID(uuidString: String(format: "%08x-0000-4000-8000-%012x", row, row))!
  }

  private static func date(_ ms: Int64) -> Date {
    Date(timeIntervalSince1970: Double(ms) / 1000)
  }

  // Same tables as the core sample, one row per field, one column per variant.
  private static let flags: [[Bool]] = [
    [true, false, false, false],  // daemonOutdated
    [false, true, false, false],  // daemonUpdating
    [true, true, false, false],  // daemonAliveSessionsValid
    [true, false, true, false],  // preventSleep
    [true, false, false, true],  // focused is set
    [false, false, true, false],  // appActive
    [true, true, true, false],  // environment refresh finished
    [false, true, true, false],  // environment refresh ok
    [true, true, false, true],  // hasArchivedSessions
    [true, false, true, true],  // network is set
  ]
  // Projects, profiles, sessions, subcalls, quotas, CPU history.
  private static let lengths: [[Int]] = [
    [3, 1, 0, 2], [3, 2, 1, 0], [3, 0, 2, 1], [3, 2, 0, 1], [3, 1, 2, 0], [3, 0, 1, 2],
  ]

  private static let projects: [WorkspaceSnapshot.Project] = {
    let ready = AnyoneGitReady.rawValue
    // A size_t field arrives in Swift as Int, so usize::MAX reads as -1.
    return [
      .init(
        id: 11, name: "one", root: "/projects/one",
        git: .init(
          state: ready, branch: "main", changedFiles: 12, added: 13, removed: 14,
          worktree: "/projects/one", revision: 1)),
      .init(
        id: .max, name: long("name"), root: long("/root"),
        git: .init(
          state: ready, branch: long("branch"), changedFiles: -1, added: .max,
          removed: .max - 1, cwd: long("/checkout/sub"), worktree: long("/checkout"),
          revision: .max, refreshing: true)),
      .init(
        id: .min, name: "", root: "",
        git: .init(
          state: AnyoneGitNotRepository.rawValue,
          revision: .max)),
    ]
  }()

  private static let profiles: [WorkspaceSnapshot.Profile] = [
    .init(
      id: 21, agentKind: "codex", name: "profile-0", model: "model-0", effort: "effort-0",
      optionAsAlt: AnyoneAltLeft.rawValue, isDefault: true, extraArgs: "args-0",
      extraEnv: "env-0", sortOrder: 23, revision: 22, launchRisks: 3),
    .init(
      id: .max, agentKind: "claude", name: long("profile"), model: long("model"),
      effort: long("effort"), optionAsAlt: AnyoneAltRight.rawValue, isDefault: false,
      extraArgs: long("args"), extraEnv: long("env"), sortOrder: .max, revision: .max,
      launchRisks: 1),
    .init(
      id: .min, agentKind: "", name: "", model: nil, effort: nil,
      optionAsAlt: AnyoneAltNone.rawValue, isDefault: false, sortOrder: .min, revision: 0),
  ]

  private static let sessions: [WorkspaceSnapshot.Session] = {
    let ordinary = WorkspaceSnapshot.Session(
      id: uuid(1), projectID: 31, cwd: "cwd-0", agentKind: "shell", profileID: 32,
      model: "model-0", effort: "effort-0", optionAsAlt: AnyoneAltRight.rawValue,
      title: "title-0", lifecycle: AnyoneRunning.rawValue, unread: true, coreID: 33,
      replay: AnyoneReplayComplete.rawValue,
      exitCode: 35, exitSignal: nil, lastError: "error-0", recoveryConfirmation: false,
      adopted: true,
      visible: false, displaced: true, createdAt: date(1_700_000_000_036),
      lastActiveAt: date(1_700_000_000_037), runUS: 34, readVersion: 42,
      finishedRunUS: 34, exitScreenEmpty: true,
      remainingProcesses: false, verifyingExit: true, extraRunningSubcalls: 38,
      usage: .init(
        observedModel: "observed-model-0", observedEffort: "observed-effort-0",
        tokens: .init(
          input: 39, cacheRead: 40, cacheWrite: 41, output: 42, reasoning: 43, context: 44),
        outputTokensPerSecond: 45.5, quotaAccountID: 46, costUSD: 47.25),
      shellAgent: .init(kind: "claude", status: AnyoneReady.rawValue))
    let extremeTokens = WorkspaceSnapshot.TokenUsage(
      input: UInt64.max, cacheRead: UInt64.max - 1, cacheWrite: UInt64.max - 2,
      output: UInt64.max - 3, reasoning: UInt64.max - 4, context: UInt64.max - 5)
    let extremeUsage = WorkspaceSnapshot.SessionUsage(
      observedModel: long("observed-model"), observedEffort: long("observed-effort"),
      tokens: extremeTokens, outputTokensPerSecond: Double.greatestFiniteMagnitude,
      quotaAccountID: UInt32.max, costUSD: 0)
    let extreme = WorkspaceSnapshot.Session(
      id: uuid(2), projectID: Int64.max, cwd: long("cwd"), agentKind: "agy",
      profileID: Int64.max, model: long("model"), effort: long("effort"),
      optionAsAlt: AnyoneAltLeft.rawValue, title: long("title"),
      lifecycle: AnyoneWaitingAuth.rawValue, unread: false, coreID: UInt64.max,
      replay: AnyoneReplayTruncated.rawValue, exitCode: nil,
      exitSignal: Int32.max, lastError: long("error"), recoveryConfirmation: true,
      visible: false, displaced: true, createdAt: date(Int64.max),
      lastActiveAt: date(Int64.max - 1), runUS: .max, readVersion: .max,
      finishedRunUS: Int64.max, exitScreenEmpty: false,
      remainingProcesses: true, verifyingExit: true, extraRunningSubcalls: -1,
      usage: extremeUsage, shellAgent: nil)
    // An empty title stays apart from an absent model.
    let absent = WorkspaceSnapshot.Session(
      id: uuid(3), projectID: .min, cwd: "", agentKind: "", profileID: nil, model: nil,
      effort: nil, optionAsAlt: AnyoneAltBoth.rawValue, title: "",
      lifecycle: AnyoneClosing.rawValue, unread: false, coreID: nil, exitCode: nil,
      exitSignal: nil, lastError: nil, recoveryConfirmation: false, visible: true,
      displaced: false, createdAt: date(.min), lastActiveAt: date(0), runUS: 1,
      exitScreenEmpty: true,
      remainingProcesses: true, verifyingExit: true)
    return [ordinary, extreme, absent]
  }()

  private static let subcalls: [WorkspaceSnapshot.Subcall] = [
    .init(
      id: 51, session: uuid(1), pid: 53, agentKind: "codex", model: "model-0",
      effort: "effort-0", cwd: "cwd-0", startedAt: date(1_700_000_000_054),
      endedAt: date(1_700_000_000_055), cpuNS: 56,
      stdinKind: AnyoneSubcallStdinPipeClosed.rawValue, stdoutPath: "stdout-0",
      stderrPath: "stderr-0", resultPath: "result-0",
      warning: AnyoneSubcallWarningLog.rawValue, warningLine: "warning-0",
      warningKeyword: "usage limit", pendingWarning: 57,
      parentID: 52,
      eventLog: true, timelineCandidate: false, automaticLog: .result),
    .init(
      id: .max, session: uuid(2), pid: .max, agentKind: "agy", model: long("model"),
      effort: long("effort"), cwd: long("cwd"), startedAt: date(.max), endedAt: date(.max - 1),
      cpuNS: .max, stdinKind: AnyoneSubcallStdinDevNull.rawValue, stdoutPath: long("stdout"),
      stderrPath: long("stderr"), resultPath: long("result"),
      warning: AnyoneSubcallWarningNoFinalOutput.rawValue, warningLine: nil,
      pendingWarning: .max, parentID: .max - 1, eventLog: false, timelineCandidate: true,
      automaticLog: .stderr),
    .init(
      id: 1, session: uuid(3), pid: .min, agentKind: "pi", model: nil, effort: nil, cwd: "",
      startedAt: date(.min), endedAt: nil, cpuNS: 0,
      stdinKind: AnyoneSubcallStdinOther.rawValue, stdoutPath: nil, stderrPath: nil,
      resultPath: nil, warning: AnyoneSubcallNoWarning.rawValue, warningLine: nil),
  ]

  private static let quotas: [WorkspaceSnapshot.Quota] = [
    .init(
      agentKind: "claude", accountID: 61, window: "5h", usedPercent: 62.5,
      resetsAt: date(1_700_000_000_063), observedAt: date(1_700_000_000_064),
      validUntil: date(1_700_000_000_063)),
    .init(
      agentKind: "agy", accountID: .max, window: "3p-7d", usedPercent: .greatestFiniteMagnitude,
      resetsAt: date(.max), observedAt: date(.max - 1), validUntil: date(.max)),
    .init(
      agentKind: "", accountID: 0, window: "", usedPercent: 0, resetsAt: nil,
      observedAt: date(.min), validUntil: date(0)),
  ]

  @Test func rejectsAMissingCallbackOrAnUnknownVariant() {
    let invalid = UInt32(AnyoneInvalidArgument.rawValue)
    #expect(anyone_workspace_sample(0, nil, nil) == invalid)
    #expect(anyone_workspace_sample(11, { _, _ in Issue.record("called back") }, nil) == invalid)
  }

  @Test @MainActor func excerptCopiesBorrowedTextAndDeliversRevocationSeparately() async throws {
    var packets = [(UInt64, WorkspaceExcerpt)]()
    let callbacks = WorkspaceCallbacks(io: TerminalEvents(), commands: .main) { update in
      if case .excerpt(let token, let body) = update { packets.append((token, body)) }
    }
    let context = Unmanaged.passUnretained(callbacks).toOpaque()
    for variant: UInt32 in [8, 9, 10] {
      #expect(anyone_workspace_sample(variant, onWorkspaceEvent, context) == AnyoneOk.rawValue)
    }
    withExtendedLifetime(callbacks) {}
    await withCheckedContinuation { done in DispatchQueue.main.async { done.resume() } }
    try #require(packets.count == 3)
    #expect(packets.map(\.0) == [.max - 9, .max - 9, 82])
    #expect(
      packets[0].1
        == .ready([
          .init(date: nil, prompt: "  原文\n第二行  ", reply: nil),
          .init(date: Date(timeIntervalSince1970: 1_800_000_001), prompt: "test", reply: "答复"),
        ]))
    #expect(packets[1].1 == .changed && packets[2].1 == .ready([]))
    #expect(WorkspaceExcerpt(AnyoneExcerpt(status: 0, turns: nil, count: 4)) == .invalid)
  }

  @Test @MainActor func previewIsCopiedBeforeTheBorrowedCallbackReturns() async throws {
    var received: [UInt64: Result<WorkspaceFileDocument, WorkspaceFileIssue>] = [:]
    let commands = DispatchQueue(label: "preview.samples")
    let callbacks = WorkspaceCallbacks(io: TerminalEvents(), commands: commands) { update in
      if case .result(let token, .success(.filePreview(let result))) = update {
        received[token] = result
      }
    }
    let ctx = Unmanaged.passUnretained(callbacks).toOpaque()
    for variant: UInt32 in [6, 7] {
      #expect(anyone_workspace_sample(variant, onWorkspaceEvent, ctx) == AnyoneOk.rawValue)
    }
    withExtendedLifetime(callbacks) {}
    // Both callbacks enqueue through this serial queue first. Fence both hops
    // without treating a busy AppKit run loop as a failed decode.
    await withCheckedContinuation { done in
      commands.async { DispatchQueue.main.async { done.resume() } }
    }
    #expect(received.count == 2)
    let doc = try #require(received[UInt64.max - 7]).get()
    #expect(doc.token == UInt64.max - 7 && doc.mode == .diff)
    #expect(doc.head == "1a2b3c4" && doc.allowsDiff && !doc.truncated)
    #expect(doc.previousPath == Array("src/old".utf8) + [0xff])
    #expect(doc.lines.map(\.kind) == [.hunk, .context, .removed, .added, .note])
    #expect(doc.lines[1] == .init(kind: .context, old: 3, new: 8, text: "中文 🧭"))
    #expect(doc.lines[2] == .init(kind: .removed, old: 4, new: 0, text: ""))
    #expect(doc.lines[3] == .init(kind: .added, old: 0, new: 9, text: "新增"))
    #expect(received[81] == .failure(.changed))
  }

  @Test @MainActor func notificationsKeepTheEmittingRunThroughTheNativeCallbackAndContent()
    async throws
  {
    var received: [WorkspaceNotification] = []
    let callbacks = WorkspaceCallbacks(io: TerminalEvents(), commands: .main) { update in
      if case .notification(let note) = update { received.append(note) }
    }
    let context = Unmanaged.passUnretained(callbacks).toOpaque()
    let invalid = anyone_workspace_sample(
      4,
      { context, event in
        guard var damaged = event?.pointee else { return }
        damaged.notification_run_us = 0
        onWorkspaceEvent(context, &damaged)
      }, context)
    #expect(invalid == AnyoneOk.rawValue)
    // All borrowed events are gone before the main queue sees the first one.
    // No snapshot is available to supply or overwrite their run identities.
    for variant: UInt32 in [4, 5] {
      let status = anyone_workspace_sample(variant, onWorkspaceEvent, context)
      #expect(status == AnyoneOk.rawValue)
    }
    withExtendedLifetime(callbacks) {}
    await withCheckedContinuation { done in DispatchQueue.main.async { done.resume() } }
    try #require(received.count == 2)
    let launch = UUID()
    let id = Self.uuid(1)
    let session = received[0].content(launch: launch)
    let subcall = received[1].content(launch: launch)
    #expect(session.title == "会话提醒" && session.body == "claude · 等你确认权限")
    #expect(subcall.title == "子调用提醒" && subcall.body == "codex · 日志中有告警")
    #expect(
      session.userInfo as? [String: String] == [
        "session": id.uuidString, "runUS": "9007199254740993",
      ])
    #expect(
      subcall.userInfo as? [String: String] == [
        "session": id.uuidString, "runUS": String(Int64.max),
        "subcall": String(UInt64.max), "launch": launch.uuidString,
      ])
    #expect(
      WorkspaceNotificationTarget(userInfo: session.userInfo, launch: UUID()) == received[0].target)
    #expect(
      WorkspaceNotificationTarget(userInfo: subcall.userInfo, launch: launch) == received[1].target)
    #expect(WorkspaceNotificationTarget(userInfo: subcall.userInfo, launch: UUID()) == nil)
  }

  @Test func directoryTrustIsDistinctFromSkippingAllToolApprovals() {
    let trust = UInt32(ANYONE_LAUNCH_TRUST_PROJECT)
    #expect(LaunchReview.effects(trust, for: "claude") == "跳过工作区信任确认")
    #expect(LaunchReview.effects(trust, for: "pi") == "信任项目本地文件")
    #expect(LaunchReview.effects(UInt32(ANYONE_LAUNCH_BYPASS), for: "claude") == "跳过工具权限确认")
  }

  @Test(arguments: 0..<4) func rowsSurviveTheBridge(variant: Int) throws {
    let snapshot = try Self.decode(variant: UInt32(variant))
    let count = { (array: Int) in Self.lengths[array][variant] }
    #expect(snapshot.projects == Array(Self.projects.prefix(count(0))))
    #expect(snapshot.profiles == Array(Self.profiles.prefix(count(1))))
    var sessions = Array(Self.sessions.prefix(count(2)))
    // The core flips this otherwise constant flag on one row of variant 2.
    if variant == 2 {
      sessions[1].verifyingExit = false
      sessions[1].canExcerpt = true
      sessions[1].usage.observedModel = "3p-sample"
      sessions[1].usage.quotaPartner = true
    }
    #expect(snapshot.sessions.count == sessions.count)
    for (decoded, expected) in zip(snapshot.sessions, sessions) {
      #expect(decoded == expected)
    }
    let subcalls = Array(Self.subcalls.prefix(count(3)))
    #expect(snapshot.subcallsBySession == Dictionary(grouping: subcalls, by: \.session))
    let quotas = Array(Self.quotas.prefix(count(4)))
    #expect(snapshot.quotas == quotas)
    #expect(
      snapshot.system.cpuHistory
        == Array([75, 0, Float.greatestFiniteMagnitude].prefix(count(5))))
    // The low-quota hint indexes the quotas of this same snapshot.
    let companion: [CompanionEvent?] = [
      .low(Self.quotas[2]), .low(Self.quotas[0]), .finished(Self.uuid(2), 9), nil,
    ]
    #expect(snapshot.companionEvent == companion[variant])
  }

  @Test(arguments: 0..<4) func scalarsSurviveTheBridge(variant: Int) throws {
    let snapshot = try Self.decode(variant: UInt32(variant))
    let flag = { (field: Int) in Self.flags[field][variant] }
    #expect(snapshot.daemonOutdated == flag(0))
    #expect(snapshot.daemonUpdating == flag(1))
    #expect(snapshot.daemonAliveSessionsValid == flag(2))
    #expect(snapshot.preventSleep == flag(3))
    #expect(snapshot.focused == (flag(4) ? Self.uuid(2) : nil))
    #expect(snapshot.appActive == flag(5))
    #expect(snapshot.environmentRefresh == (flag(6) ? .init(ok: flag(7), ms: 73) : nil))
    #expect(snapshot.hasArchivedSessions == flag(8))
    #expect(snapshot.system.network == (flag(9) ? .init(down: 77, up: .max) : nil))
    #expect(snapshot.runningCount == 71)
    #expect(snapshot.daemonAliveSessions == 72)
    #expect(snapshot.daemonGeneration == .max)
    #expect(snapshot.completedToday == 79)
    #expect(snapshot.completedYesterday == .max)
    #expect(snapshot.system.cpuPercent == 74.5)
    #expect(snapshot.system.memUsedBytes == 76)
    #expect(snapshot.system.memTotalBytes == .max)
    #expect(snapshot.historyRevision == 78)
    #expect(snapshot.fallbackProfileID == [80, nil, .max, 81][variant])
  }
}
