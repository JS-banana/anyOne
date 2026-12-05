import CAnyoneCore
import Foundation
import Testing

@testable import AnyOneApp

struct WorkspaceSubcallTests {
  private let now = Date(timeIntervalSince1970: 1_800_000_000)

  @Test func summaryShowsRunningCallsFirstAndLimitsDetails() {
    let codex = call(agent: "codex", model: "sol", age: 240)
    let pi = call(agent: "pi", model: "sol", age: 60)
    let ended = call(agent: "claude", age: 900, endedAgo: 180)
    #expect(summary([codex, pi]) == "↳ 2 个子调用运行中（codex · sol 4m，pi · sol 1m）")
    #expect(summary([ended]) == "↳ 子调用已结束（claude 12m）")
    #expect(summary([ended, codex, pi]) == "↳ 2 个子调用运行中（codex · sol 4m，pi · sol 1m，…）")
    #expect(summary([codex, pi], extra: 3) == "↳ 5 个子调用运行中（codex · sol 4m，pi · sol 1m，等 3 个）")
    #expect(summary([], extra: 1) == "↳ 1 个子调用运行中（等 1 个）")
    #expect(summary([]) == nil)
  }

  @Test func logWarningTakesPriorityOverYellowWarnings() {
    let noOutput = call(endedAgo: 0, warning: AnyoneSubcallWarningNoFinalOutput.rawValue)
    let waiting = call(warning: AnyoneSubcallWarningWaitingStdin.rawValue)
    let log = call(warning: AnyoneSubcallWarningLog.rawValue)
    let yellow = WorkspacePresentation.subcallSummary(
      [noOutput, waiting], extraRunning: 0, now: now)
    #expect(yellow?.warning == .waitingStdin)
    #expect(yellow?.warning?.rgb == 0xf2cd77)
    #expect(WorkspacePresentation.subcallWarning(noOutput)?.rgb == 0xf2cd77)
    #expect(yellow?.text.hasPrefix("↳") == true)
    let red = WorkspacePresentation.subcallSummary(
      [noOutput, waiting, log], extraRunning: 0, now: now)
    #expect(red?.warning == .log)
    #expect(red?.warning?.rgb == 0xf38b89)
    #expect(red?.text.hasPrefix("⚠") == true)
    #expect(red?.warning?.message(line: "usage limit") == "usage limit")
    #expect(yellow?.warning?.message(line: nil) == "疑似在等 stdin：管道没关，45 秒没有输出")
  }

  @Test func durationClampsFutureStartsAndStopsAtEnd() {
    for (age, expected) in [
      (-1.0, "0s"), (59, "59s"), (60, "1m"), (3_660, "1h 1m"), (90_000, "1d 1h"),
    ] {
      #expect(WorkspacePresentation.subcallDuration(call(age: age), now: now) == expected)
    }
    let ended = call(age: 140, endedAgo: 100)
    #expect(WorkspacePresentation.subcallDuration(ended, now: now.addingTimeInterval(500)) == "40s")
  }

  @Test func copiesSubcallsBeforeBorrowEndsAndGroupsBySession() throws {
    let first = UUID()
    let second = UUID()
    let snapshot: WorkspaceSnapshot = withTerminalText("codex") { agent in
      withTerminalText("sol") { model in
        withTerminalText("high") { effort in
          withTerminalText("/work/tree") { cwd in
            withTerminalText("usage limit") { warning in
              copySnapshot(
                first: first, second: second, agent: agent, model: model, effort: effort,
                cwd: cwd, warning: warning)
            }
          }
        }
      }
    }

    #expect(snapshot.sessions.map(\.extraRunningSubcalls) == [3, 0])
    #expect(snapshot.subcallsBySession[first]?.map(\.id) == [11, 13])
    #expect(snapshot.subcallsBySession[second]?.map(\.id) == [12])
    let copied = try #require(snapshot.subcallsBySession[first]?.first)
    #expect(
      copied
        == .init(
          id: 11, session: first, pid: 42, agentKind: "codex", model: "sol", effort: "high",
          cwd: "/work/tree", startedAt: Date(timeIntervalSince1970: 123.5), endedAt: nil,
          cpuNS: 715_000_000, stdinKind: AnyoneSubcallStdinPipeOpen.rawValue,
          stdoutPath: "/work/tree", stderrPath: "usage limit", resultPath: "sol",
          warning: AnyoneSubcallWarningLog.rawValue, warningLine: "usage limit"))
    #expect(snapshot.subcallsBySession[second]?.first?.endedAt == Date(timeIntervalSince1970: 125))
    #expect(snapshot.subcallsBySession[second]?.first?.resultPath == nil)
  }

  private func summary(_ calls: [WorkspaceSnapshot.Subcall], extra: Int = 0) -> String? {
    WorkspacePresentation.subcallSummary(calls, extraRunning: extra, now: now)?.text
  }

  private func call(
    agent: String = "codex", model: String? = nil, age: TimeInterval = 60,
    endedAgo: TimeInterval? = nil, warning: UInt32 = AnyoneSubcallNoWarning.rawValue
  ) -> WorkspaceSnapshot.Subcall {
    .init(
      id: 1, session: UUID(), pid: 1, agentKind: agent, model: model, effort: "high", cwd: "/tmp",
      startedAt: now.addingTimeInterval(-age),
      endedAt: endedAgo.map { now.addingTimeInterval(-$0) },
      cpuNS: 0, stdinKind: AnyoneSubcallStdinOther.rawValue,
      stdoutPath: nil, stderrPath: nil, resultPath: nil, warning: warning, warningLine: nil)
  }

  private func copySnapshot(
    first: UUID, second: UUID, agent: AnyoneText, model: AnyoneText, effort: AnyoneText,
    cwd: AnyoneText, warning: AnyoneText
  ) -> WorkspaceSnapshot {
    var session = AnyoneWorkspaceSession()
    session.uuid = AnyoneUuid(bytes: first.uuid)
    session.extra_running_subcalls = 3
    var secondSession = AnyoneWorkspaceSession()
    secondSession.uuid = AnyoneUuid(bytes: second.uuid)
    let call = AnyoneSubcallSnapshot(
      id: 11, session: session.uuid, pid: 42, agent_kind: agent, model: model, effort: effort,
      cwd: cwd,
      started_at_ms: 123_500, ended_at_ms: 0, cpu_ns: 715_000_000,
      stdin_kind: AnyoneSubcallStdinPipeOpen.rawValue,
      stdout_path: cwd, stderr_path: warning, result_path: model,
      warning: AnyoneSubcallWarningLog.rawValue, warning_line: warning)
    var ended = call
    ended.id = 12
    ended.session = secondSession.uuid
    ended.ended_at_ms = 125_000
    ended.result_path = AnyoneText()
    var third = call
    third.id = 13
    var subcalls = [call, ended, third]
    let copied = [session, secondSession].withUnsafeBufferPointer { sessions in
      subcalls.withUnsafeMutableBufferPointer { calls in
        var raw = AnyoneWorkspaceSnapshot()
        raw.sessions = sessions.baseAddress
        raw.session_count = sessions.count
        raw.subcalls = UnsafeBufferPointer(calls).baseAddress
        raw.subcall_count = calls.count
        let snapshot = WorkspaceSnapshot(raw)
        calls[0] = AnyoneSubcallSnapshot()
        return snapshot
      }
    }
    return copied
  }
}
