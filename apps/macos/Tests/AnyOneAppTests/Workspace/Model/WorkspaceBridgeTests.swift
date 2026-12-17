import CAnyoneCore
import Foundation
import Testing

@testable import AnyOneApp

/// Decodes the core's fixed sample through the real C callback. A stale
/// header, a Swift build that kept an old layout, or a wrong array stride reads
/// a different value. Mirrors `crates/anyone-core/src/ffi/workspace/sample.rs`.
@Suite struct WorkspaceBridgeTests {
  private final class Box: @unchecked Sendable {
    var snapshots: [WorkspaceSnapshot] = []
    var kinds: [UInt32] = []
  }

  private static func decodeSample() throws -> WorkspaceSnapshot {
    let box = Box()
    let status = anyone_workspace_sample(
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

  @Test func rejectsMissingCallback() {
    #expect(anyone_workspace_sample(nil, nil) == UInt32(AnyoneInvalidArgument.rawValue))
  }

  @Test func projectsAndProfilesKeepEveryRow() throws {
    let snapshot = try Self.decodeSample()
    let ready = AnyoneGitReady.rawValue
    // A size_t field arrives in Swift as Int, so usize::MAX reads as -1.
    #expect(
      snapshot.projects == [
        .init(
          id: 11, name: "one", root: "/projects/one",
          git: .init(state: ready, branch: "main", changedFiles: 12, added: 13, removed: 14)),
        .init(
          id: .max, name: Self.long("name"), root: Self.long("/root"),
          git: .init(
            state: ready, branch: Self.long("branch"), changedFiles: -1, added: .max,
            removed: .max - 1)),
        .init(
          id: .min, name: "", root: "", git: .init(state: AnyoneGitNotRepository.rawValue)),
      ])
    #expect(
      snapshot.profiles == [
        .init(
          id: 21, agentKind: "codex", name: "profile-0", model: "model-0", effort: "effort-0",
          optionAsAlt: AnyoneAltLeft.rawValue, isDefault: true, extraArgs: "args-0",
          extraEnv: "env-0", sortOrder: 23, revision: 22),
        .init(
          id: .max, agentKind: "claude", name: Self.long("profile"), model: Self.long("model"),
          effort: Self.long("effort"), optionAsAlt: AnyoneAltRight.rawValue, isDefault: false,
          extraArgs: Self.long("args"), extraEnv: Self.long("env"), sortOrder: .max,
          revision: .max),
        .init(
          id: .min, agentKind: "", name: "", model: nil, effort: nil,
          optionAsAlt: AnyoneAltNone.rawValue, isDefault: false, sortOrder: .min, revision: 0),
      ])
  }

  @Test func sessionsKeepEveryRow() throws {
    let sessions = try Self.decodeSample().sessions
    try #require(sessions.count == 3)
    #expect(
      sessions[0]
        == .init(
          id: Self.uuid(1), projectID: 31, cwd: "cwd-0", agentKind: "shell", profileID: 32,
          model: "model-0", effort: "effort-0", optionAsAlt: AnyoneAltRight.rawValue,
          title: "title-0", lifecycle: AnyoneRunning.rawValue, unread: true, coreID: 33,
          exitCode: 35, exitSignal: nil, lastError: "error-0", recoveryConfirmation: false,
          visible: true, displaced: false, createdAt: Self.date(1_700_000_000_036),
          lastActiveAt: Self.date(1_700_000_000_037), finishedRunUS: 34,
          exitScreenEmpty: false, remainingProcesses: true, verifyingExit: false,
          extraRunningSubcalls: 38,
          usage: .init(
            observedModel: "observed-model-0", observedEffort: "observed-effort-0",
            tokens: .init(
              input: 39, cacheRead: 40, cacheWrite: 41, output: 42, reasoning: 43, context: 44),
            outputTokensPerSecond: 45.5, quotaAccountID: 46, costUSD: 47.25),
          shellAgent: .init(kind: "claude", status: AnyoneReady.rawValue)))
    let extremeTokens = WorkspaceSnapshot.TokenUsage(
      input: UInt64.max, cacheRead: UInt64.max - 1, cacheWrite: UInt64.max - 2,
      output: UInt64.max - 3, reasoning: UInt64.max - 4, context: UInt64.max - 5)
    let extremeUsage = WorkspaceSnapshot.SessionUsage(
      observedModel: Self.long("observed-model"), observedEffort: Self.long("observed-effort"),
      tokens: extremeTokens, outputTokensPerSecond: Double.greatestFiniteMagnitude,
      quotaAccountID: UInt32.max, costUSD: 0)
    let extreme = WorkspaceSnapshot.Session(
      id: Self.uuid(2), projectID: Int64.max, cwd: Self.long("cwd"), agentKind: "codex",
      profileID: Int64.max, model: Self.long("model"), effort: Self.long("effort"),
      optionAsAlt: AnyoneAltLeft.rawValue, title: Self.long("title"),
      lifecycle: AnyoneWaitingAuth.rawValue, unread: false, coreID: UInt64.max, exitCode: nil,
      exitSignal: Int32.max, lastError: Self.long("error"), recoveryConfirmation: true,
      visible: false, displaced: true, createdAt: Self.date(Int64.max),
      lastActiveAt: Self.date(Int64.max - 1), finishedRunUS: Int64.max, exitScreenEmpty: true,
      remainingProcesses: false, verifyingExit: true, extraRunningSubcalls: -1,
      usage: extremeUsage, shellAgent: nil)
    #expect(sessions[1] == extreme)
    #expect(
      sessions[2]
        == .init(
          id: Self.uuid(3), projectID: .min, cwd: "", agentKind: "", profileID: nil, model: nil,
          effort: nil, optionAsAlt: AnyoneAltBoth.rawValue, title: nil,
          lifecycle: AnyoneClosing.rawValue, unread: false, coreID: nil, exitCode: nil,
          exitSignal: nil, lastError: nil, visible: false, displaced: false,
          createdAt: Self.date(.min), lastActiveAt: Self.date(0)))
  }

  @Test func subcallsAndQuotasKeepEveryRow() throws {
    let snapshot = try Self.decodeSample()
    #expect(
      snapshot.subcallsBySession[Self.uuid(1)] == [
        .init(
          id: 51, session: Self.uuid(1), pid: 53, agentKind: "codex", model: "model-0",
          effort: "effort-0", cwd: "cwd-0", startedAt: Self.date(1_700_000_000_054),
          endedAt: Self.date(1_700_000_000_055), cpuNS: 56,
          stdinKind: AnyoneSubcallStdinPipeClosed.rawValue, stdoutPath: "stdout-0",
          stderrPath: "stderr-0", resultPath: "result-0",
          warning: AnyoneSubcallWarningLog.rawValue, warningLine: "warning-0", parentID: 52,
          eventLog: true, timelineCandidate: false, automaticLog: .result)
      ])
    #expect(
      snapshot.subcallsBySession[Self.uuid(2)] == [
        .init(
          id: .max, session: Self.uuid(2), pid: .max, agentKind: "agy",
          model: Self.long("model"), effort: Self.long("effort"), cwd: Self.long("cwd"),
          startedAt: Self.date(.max), endedAt: Self.date(.max - 1), cpuNS: .max,
          stdinKind: AnyoneSubcallStdinDevNull.rawValue, stdoutPath: Self.long("stdout"),
          stderrPath: Self.long("stderr"), resultPath: Self.long("result"),
          warning: AnyoneSubcallWarningNoFinalOutput.rawValue, warningLine: nil,
          parentID: .max - 1, eventLog: false, timelineCandidate: true, automaticLog: .stderr)
      ])
    #expect(
      snapshot.subcallsBySession[Self.uuid(3)] == [
        .init(
          id: 1, session: Self.uuid(3), pid: .min, agentKind: "pi", model: nil, effort: nil,
          cwd: "", startedAt: Self.date(.min), endedAt: nil, cpuNS: 0,
          stdinKind: AnyoneSubcallStdinOther.rawValue, stdoutPath: nil, stderrPath: nil,
          resultPath: nil, warning: AnyoneSubcallNoWarning.rawValue, warningLine: nil)
      ])
    #expect(snapshot.subcallsBySession.count == 3)
    let quotas: [WorkspaceSnapshot.Quota] = [
      .init(
        agentKind: "claude", accountID: 61, window: "5h", usedPercent: 62.5,
        resetsAt: Self.date(1_700_000_000_063), observedAt: Self.date(1_700_000_000_064)),
      .init(
        agentKind: "agy", accountID: .max, window: "3p-7d", usedPercent: .greatestFiniteMagnitude,
        resetsAt: Self.date(.max), observedAt: Self.date(.max - 1)),
      .init(
        agentKind: "", accountID: 0, window: "", usedPercent: 0, resetsAt: nil,
        observedAt: Self.date(.min)),
    ]
    #expect(snapshot.quotas == quotas)
    // The low-quota hint indexes the quotas of this same snapshot.
    #expect(snapshot.companionEvent == .low(quotas[2]))
  }

  @Test func scalarsSurviveTheBridge() throws {
    let snapshot = try Self.decodeSample()
    #expect(snapshot.runningCount == 71)
    #expect(snapshot.preventSleep)
    #expect(snapshot.focused == Self.uuid(2))
    #expect(!snapshot.appActive)
    #expect(snapshot.environmentRefresh == .init(ok: false, ms: 73))
    #expect(snapshot.daemonOutdated && !snapshot.daemonUpdating)
    #expect(snapshot.daemonAliveSessions == 72)
    #expect(snapshot.daemonGeneration == .max)
    #expect(snapshot.daemonAliveSessionsValid)
    #expect(snapshot.completedToday == 79)
    #expect(snapshot.completedYesterday == .max)
    #expect(
      snapshot.system
        == .init(
          cpuPercent: 74.5, cpuHistory: [75, 0, .greatestFiniteMagnitude], memUsedBytes: 76,
          memTotalBytes: .max, network: .init(down: 77, up: .max)))
    #expect(snapshot.hasArchivedSessions)
    #expect(snapshot.historyRevision == 78)
  }
}
