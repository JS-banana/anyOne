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
    let agy = call(agent: "agy", age: 20)
    #expect(summary([ended, codex, pi, agy]) == "↳ 3 个子调用运行中（codex · sol 4m，pi · sol 1m，…）")
    #expect(summary([codex, pi], extra: 3) == "↳ 5 个子调用运行中（codex · sol 4m，pi · sol 1m，等 3 个）")
    #expect(summary([]) == nil)
  }

  @Test func subcallEffortAppearsOnlyOnceWhenTheModelAlreadyNamesIt() {
    let item = call(agent: "agy", model: "gemini-4-neon-high")
    #expect(WorkspacePresentation.subcallName(item) == "agy · gemini-4-neon-high")
    #expect(
      WorkspacePresentation.subcallName(item, observedModel: "Gemini 4 Neon (High)")
        == "agy · Gemini 4 Neon · high")
    #expect(
      WorkspacePresentation.subcallName(item, observedEffort: "max")
        == "agy · gemini-4-neon-high · max")
    #expect(
      WorkspacePresentation.subcallName(
        item, includeEffort: false, observedModel: "Gemini 4 Neon (High)")
        == "agy · Gemini 4 Neon (High)")
  }

  @Test func mixedSummaryOnlyListsRunningCalls() {
    let running = call(agent: "codex", model: "sol", age: 240)
    let ended = call(agent: "pi", model: "sol", age: 90, endedAgo: 30)
    let mixed = WorkspacePresentation.subcallSummary([ended, running], extraRunning: 0, now: now)
    #expect(mixed?.text == "↳ 1 个子调用运行中（codex · sol 4m）")
    #expect(mixed?.canExpand == true)
    #expect(summary([ended, running, ended], extra: 2) == "↳ 3 个子调用运行中（codex · sol 4m，等 2 个）")
  }

  @Test func hiddenOnlySummaryHasNoExpansion() {
    let hidden = WorkspacePresentation.subcallSummary([], extraRunning: 3, now: now)
    #expect(hidden?.text == "↳ 3 个子调用运行中")
    #expect(hidden?.canExpand == false)
  }

  @Test func endedRowsCanBeExpandedWhenAllRunningCallsAreUnlisted() {
    let ended = call(agent: "pi", age: 120, endedAgo: 30)
    let hidden = WorkspacePresentation.subcallSummary([ended], extraRunning: 1, now: now)
    #expect(hidden?.text == "↳ 1 个子调用运行中（未列出）")
    #expect(hidden?.canExpand == true)
  }

  @Test func summaryIdentifiesAnEndedWarningSourceAlongsideAHealthyRunningCall() {
    let running = call(agent: "codex", model: "sol", age: 240)
    let ended = call(
      id: 2, agent: "pi", age: 90, endedAgo: 30, warning: AnyoneSubcallWarningLog.rawValue,
      warningLine: "usage limit")
    let mixed = WorkspacePresentation.subcallSummary([running, ended], extraRunning: 0, now: now)
    #expect(mixed?.text == "⚠ ↳ 1 个子调用运行中（codex · sol 4m）；已结束的 pi 有告警")
    #expect(mixed?.accessibilityWarning == "告警：日志含告警关键词；已结束的 pi 有告警")
  }

  @Test func summaryCountsUnlistedRunningWarningsOfTheHighestSeverity() {
    let codex = call(agent: "codex", model: "sol", age: 240)
    let pi = call(id: 2, agent: "pi", model: "sol", age: 60)
    let log = call(id: 3, agent: "agy", warning: AnyoneSubcallWarningLog.rawValue)
    let waiting = call(id: 4, warning: AnyoneSubcallWarningWaitingStdin.rawValue)
    let many = WorkspacePresentation.subcallSummary(
      [codex, pi, log, waiting], extraRunning: 1, now: now)
    #expect(many?.text == "⚠ ↳ 5 个子调用运行中（codex · sol 4m，pi · sol 1m，…，等 1 个）；另有 1 个调用有告警")
    #expect(many?.accessibilityWarning == "告警：日志含告警关键词；另有 1 个调用有告警")
  }

  @Test func logWarningTakesPriorityOverYellowWarnings() {
    let noOutput = call(endedAgo: 0, warning: AnyoneSubcallWarningNoFinalOutput.rawValue)
    let waiting = call(warning: AnyoneSubcallWarningWaitingStdin.rawValue)
    let rawLine = #"{"error":"usage limit","trace":""# + String(repeating: "x", count: 160) + #""}"#
    let log = call(warning: AnyoneSubcallWarningLog.rawValue, warningLine: rawLine)
    let yellow = WorkspacePresentation.subcallSummary(
      [noOutput, waiting], extraRunning: 0, now: now)
    #expect(yellow?.warning == .waitingStdin)
    #expect(yellow?.accessibilityWarning == "告警：可能在等待标准输入")
    #expect(yellow?.warning?.tone.dark == 0xf2cd77)
    #expect(WorkspacePresentation.subcallWarning(noOutput)?.tone.dark == 0xf2cd77)
    #expect(yellow?.text.hasPrefix("↳") == true)
    let red = WorkspacePresentation.subcallSummary(
      [noOutput, waiting, log], extraRunning: 0, now: now)
    #expect(red?.warning == .log)
    #expect(red?.accessibilityWarning == "告警：日志含告警关键词")
    #expect(red?.warning?.tone.dark == 0xff858d)
    #expect(red?.text.hasPrefix("⚠") == true)
    #expect(red?.warning?.message(line: log.warningLine) == rawLine)
    #expect(red?.warning?.message(line: nil) == "日志含告警关键词")
    let excerpt = String(repeating: "x", count: 200)
    let combined = WorkspacePresentation.SubcallWarning.noFinalOutput.message(
      line: excerpt, keyword: "not logged in")
    #expect(combined.hasPrefix("结束但没有最终输出 · 日志命中「not logged in」\n"))
    #expect(combined.hasSuffix(excerpt))
    #expect(yellow?.warning?.shortReason == "可能在等输入")
    #expect(yellow?.warning?.message(line: nil) == "管道未关闭，45 秒无输出，可能在等输入")
  }

  @Test(arguments: [
    (-1.0, "0s"), (59, "59s"), (60, "1m"), (3_660, "1h 1m"), (90_000, "1d 1h"),
  ])
  func durationClampsFutureStarts(age: TimeInterval, expected: String) {
    #expect(WorkspacePresentation.subcallDuration(call(age: age), now: now) == expected)
  }

  @Test func durationStopsAtEnd() {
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
          warning: AnyoneSubcallWarningLog.rawValue, warningLine: "usage limit",
          warningKeyword: "usage limit", pendingWarning: 37, automaticLog: .stderr))
    #expect(snapshot.subcallsBySession[second]?.first?.endedAt == Date(timeIntervalSince1970: 125))
    #expect(snapshot.subcallsBySession[second]?.first?.resultPath == nil)
    #expect(snapshot.subcallsBySession[second]?.first?.automaticLog == nil)
    #expect(snapshot.subcallsBySession[first]?.first?.parentID == nil)
    #expect(snapshot.subcallsBySession[first]?.last?.parentID == 11)
    #expect(snapshot.subcallsBySession[second]?.first?.eventLog == true)
  }

  private func summary(_ calls: [WorkspaceSnapshot.Subcall], extra: Int = 0) -> String? {
    WorkspacePresentation.subcallSummary(calls, extraRunning: extra, now: now)?.text
  }

  private func call(
    id: UInt64 = 1, agent: String = "codex", model: String? = nil, age: TimeInterval = 60,
    endedAgo: TimeInterval? = nil, warning: UInt32 = AnyoneSubcallNoWarning.rawValue,
    warningLine: String? = nil
  ) -> WorkspaceSnapshot.Subcall {
    .make(
      id: id, pid: 1, agentKind: agent, model: model, effort: "high",
      startedAt: now.addingTimeInterval(-age),
      endedAt: endedAgo.map { now.addingTimeInterval(-$0) },
      stdinKind: AnyoneSubcallStdinOther.rawValue, warning: warning, warningLine: warningLine)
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
      id: 11, parent_id: 0, session: session.uuid, pid: 42, agent_kind: agent, model: model,
      effort: effort,
      cwd: cwd,
      started_at_ms: 123_500, ended_at_ms: 0, cpu_ns: 715_000_000,
      stdin_kind: AnyoneSubcallStdinPipeOpen.rawValue,
      stdout_path: cwd, stderr_path: warning, result_path: model,
      warning: AnyoneSubcallWarningLog.rawValue, warning_line: warning, warning_keyword: warning,
      pending_warning: 37,
      event_log: false,
      timeline_candidate: false, automatic_log: AnyoneSubcallStderr.rawValue)
    var ended = call
    ended.id = 12
    ended.session = secondSession.uuid
    ended.ended_at_ms = 125_000
    ended.result_path = AnyoneText()
    ended.automatic_log = AnyoneSubcallNoStream.rawValue
    ended.event_log = true
    var third = call
    third.id = 13
    third.parent_id = 11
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
