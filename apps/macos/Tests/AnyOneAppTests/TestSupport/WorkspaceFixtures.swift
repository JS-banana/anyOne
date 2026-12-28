import CAnyoneCore
import Foundation

@testable import AnyOneApp

extension WorkspaceSnapshot.Session {
  static func make(
    id: UUID = UUID(), projectID: Int64 = 1, cwd: String = "/tmp", agentKind: String = "claude",
    model: String? = nil, effort: String? = nil, optionAsAlt: UInt32 = 0, title: String? = nil,
    lifecycle: UInt32 = AnyoneReady.rawValue, unread: Bool = false, coreID: UInt64? = nil,
    exitCode: Int32? = nil, exitSignal: Int32? = nil, lastError: String? = nil,
    recoveryConfirmation: Bool = false, visible: Bool = false, displaced: Bool = false,
    now: Date = .distantPast
  ) -> Self {
    .init(
      id: id, projectID: projectID, cwd: cwd, agentKind: agentKind, profileID: nil,
      model: model, effort: effort, optionAsAlt: optionAsAlt, title: title, lifecycle: lifecycle,
      unread: unread, coreID: coreID, exitCode: exitCode, exitSignal: exitSignal,
      lastError: lastError,
      recoveryConfirmation: recoveryConfirmation, visible: visible, displaced: displaced,
      createdAt: now, lastActiveAt: now)
  }
}

extension WorkspaceSnapshot {
  static func make(
    projects: [Project] = [], profiles: [Profile] = [], sessions: [Session] = [],
    runningCount: Int = 0, focused: UUID? = nil, appActive: Bool = false,
    subcallsBySession: [UUID: [Subcall]] = [:], quotas: [Quota] = [],
    system: SystemMetrics = .init()
  ) -> Self {
    .init(
      projects: projects, profiles: profiles, sessions: sessions, runningCount: runningCount,
      preventSleep: false, focused: focused, appActive: appActive, environmentRefresh: nil,
      subcallsBySession: subcallsBySession, quotas: quotas, system: system)
  }
}

extension WorkspaceSnapshot.Subcall {
  static func make(
    id: UInt64 = 1, session: UUID = UUID(), pid: Int32 = 42, agentKind: String = "claude",
    model: String? = nil, effort: String? = nil, cwd: String = "/tmp",
    startedAt: Date = .distantPast,
    endedAt: Date? = nil, stdinKind: UInt32 = 0, stdoutPath: String? = nil,
    stderrPath: String? = nil, resultPath: String? = nil, warning: UInt32 = 0,
    warningLine: String? = nil, parentID: UInt64? = nil, eventLog: Bool = false,
    automaticLog: WorkspaceSubcallStream? = nil
  ) -> Self {
    .init(
      id: id, session: session, pid: pid, agentKind: agentKind, model: model, effort: effort,
      cwd: cwd, startedAt: startedAt, endedAt: endedAt, cpuNS: 0, stdinKind: stdinKind,
      stdoutPath: stdoutPath, stderrPath: stderrPath, resultPath: resultPath, warning: warning,
      warningLine: warningLine, pendingWarning: warning == 0 ? 0 : 1,
      parentID: parentID, eventLog: eventLog, automaticLog: automaticLog)
  }
}
