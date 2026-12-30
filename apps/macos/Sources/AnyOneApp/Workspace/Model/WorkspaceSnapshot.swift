import CAnyoneCore
import Foundation

struct WorkspaceSnapshot: Equatable, Sendable {
  struct Project: Equatable, Sendable, Identifiable {
    let id: Int64
    let name: String
    let root: String
    var git: WorkspaceGitSummary = .init()
  }

  struct Profile: Equatable, Sendable, Identifiable {
    let id: Int64
    let agentKind: String
    let name: String
    let model: String?
    let effort: String?
    let optionAsAlt: UInt32
    let isDefault: Bool
    var extraArgs = ""
    var extraEnv = ""
    var sortOrder: Int64 = 0
    var revision: UInt64 = 0
    var launchRisks: UInt32 = 0
  }

  struct FinishedRun: Hashable, Sendable {
    let id: UUID
    let startedUS: Int64
  }

  struct Reading: Equatable, Sendable {
    let id: UUID
    let coreID: UInt64?
    let runUS: Int64
    let version: UInt64
  }

  struct Session: Equatable, Sendable, Identifiable {
    let id: UUID
    let projectID: Int64
    let cwd: String
    let agentKind: String
    let profileID: Int64?
    let model: String?
    let effort: String?
    let optionAsAlt: UInt32
    let title: String?
    let lifecycle: UInt32
    let unread: Bool
    let coreID: UInt64?
    var replay: UInt32 = AnyoneNoReplay.rawValue
    let exitCode: Int32?
    let exitSignal: Int32?
    let lastError: String?
    var recoveryConfirmation: Bool = false
    var adopted = false
    var canExcerpt = false
    let visible: Bool
    let displaced: Bool
    let createdAt: Date
    let lastActiveAt: Date
    var runUS: Int64 = 0
    var readVersion: UInt64 = 0
    var finishedRunUS: Int64 = 0
    var exitScreenEmpty = false
    var remainingProcesses = false
    var verifyingExit = false
    var extraRunningSubcalls = 0
    var usage = SessionUsage()
    var shellAgent: ShellAgent?

    var finishedRun: FinishedRun? {
      guard finishedRunUS > 0 && !displaced else { return nil }
      return FinishedRun(id: id, startedUS: finishedRunUS)
    }

    var reading: Reading? {
      guard runUS > 0, readVersion != 0, !displaced, !verifyingExit else { return nil }
      return Reading(id: id, coreID: coreID, runUS: runUS, version: readVersion)
    }

    var displayedAgent: String { shellAgent?.kind ?? agentKind }
    var displayedStatus: UInt32 { shellAgent?.status ?? lifecycle }
  }

  struct ShellAgent: Equatable, Sendable {
    let kind: String
    let status: UInt32
  }

  private static func partner(_ pool: UInt32) -> Bool? {
    switch pool {
    case AnyoneQuotaPrimary.rawValue: false
    case AnyoneQuotaPartner.rawValue: true
    default: nil
    }
  }

  struct SessionUsage: Equatable, Sendable {
    var observedModel: String?
    var observedEffort: String?
    var tokens = TokenUsage()
    var outputTokensPerSecond = 0.0
    var quotaAccountID: UInt32 = 0
    var quotaPartner: Bool?
    var costUSD: Double?
  }

  struct TokenUsage: Sendable, Equatable {
    var input: UInt64 = 0
    var cacheRead: UInt64 = 0
    var cacheWrite: UInt64 = 0
    var output: UInt64 = 0
    var reasoning: UInt64 = 0
    var context: UInt64 = 0
  }

  struct Quota: Sendable, Equatable {
    let agentKind: String
    let accountID: UInt32
    let window: String
    let usedPercent: Double
    let resetsAt: Date?
    let observedAt: Date
    let validUntil: Date
  }

  struct SystemMetrics: Sendable, Equatable {
    struct Network: Sendable, Equatable {
      let down: UInt64
      let up: UInt64
    }

    var cpuPercent: Float?
    var cpuHistory: [Float] = []
    var memUsedBytes: UInt64 = 0
    var memTotalBytes: UInt64 = 0
    var network: Network?
  }

  struct Subcall: Sendable, Equatable, Identifiable {
    let id: UInt64
    let session: UUID
    let pid: Int32
    let agentKind: String
    let model: String?
    let effort: String?
    let cwd: String
    let startedAt: Date
    let endedAt: Date?
    let cpuNS: UInt64
    let stdinKind: UInt32
    let stdoutPath: String?
    let stderrPath: String?
    let resultPath: String?
    let warning: UInt32
    let warningLine: String?
    var warningKeyword: String?
    var pendingWarning: UInt64 = 0
    var parentID: UInt64? = nil
    var eventLog = false
    var timelineCandidate = false
    var automaticLog: WorkspaceSubcallStream?

    var hasAutomaticDetails: Bool {
      timelineCandidate || automaticLog?.path(in: self)?.isEmpty == false
    }

    func parentLabel(in calls: [Subcall]) -> String? {
      guard let parentID,
        let parent = calls.first(where: { $0.id == parentID && $0.session == session })
      else { return nil }
      return "来自 \(AgentAppearance.name(parent.agentKind)) · PID \(parent.pid)"
    }

    var hasTimeline: Bool { agentKind == "codex" || (agentKind == "agy" && eventLog) }
    var isRunning: Bool { endedAt == nil }
  }

  struct EnvironmentRefresh: Equatable, Sendable {
    let ok: Bool
    let ms: UInt64
  }

  let projects: [Project]
  let profiles: [Profile]
  let sessions: [Session]
  let runningCount: Int
  let preventSleep: Bool
  let focused: UUID?
  let appActive: Bool
  let environmentRefresh: EnvironmentRefresh?
  var subcallsBySession: [UUID: [Subcall]] = [:]
  var daemonOutdated = false
  var daemonUpdating = false
  var daemonAliveSessions = 0
  var daemonGeneration: UInt64 = 0
  var daemonAliveSessionsValid = false
  var quotas: [Quota] = []
  var completedToday: UInt32 = 0
  var completedYesterday: UInt32 = 0
  var companionEvent: CompanionEvent?
  var system = SystemMetrics()
  var hasArchivedSessions = false
  var historyRevision: UInt64 = 0
  /// Core-chosen preset for an agent kind without a default.
  var fallbackProfileID: Int64?
}

extension WorkspaceSnapshot {
  // Copy inside the callback; no borrowed addresses in the Swift model.
  init(_ snapshot: AnyoneWorkspaceSnapshot) {
    hasArchivedSessions = snapshot.has_archived_sessions
    historyRevision = snapshot.history_revision
    fallbackProfileID = snapshot.fallback_profile_id == 0 ? nil : snapshot.fallback_profile_id
    projects = UnsafeBufferPointer(start: snapshot.projects, count: snapshot.project_count).map {
      Project(
        id: $0.id, name: copy($0.name) ?? "", root: copy($0.root) ?? "",
        git: WorkspaceGitSummary($0))
    }
    profiles = UnsafeBufferPointer(start: snapshot.profiles, count: snapshot.profile_count).map {
      Profile(
        id: $0.id, agentKind: copy($0.agent_kind) ?? "", name: copy($0.name) ?? "",
        model: copy($0.model), effort: copy($0.effort), optionAsAlt: $0.option_as_alt,
        isDefault: $0.is_default, extraArgs: copy($0.extra_args) ?? "",
        extraEnv: copy($0.extra_env) ?? "", sortOrder: $0.sort_order, revision: $0.revision,
        launchRisks: $0.launch_risks)
    }
    sessions = UnsafeBufferPointer(start: snapshot.sessions, count: snapshot.session_count).map {
      let status = $0.shell_status
      return Session(
        id: UUID(uuid: $0.uuid.bytes), projectID: $0.project_id, cwd: copy($0.cwd) ?? "",
        agentKind: copy($0.agent_kind) ?? "", profileID: $0.profile_id == 0 ? nil : $0.profile_id,
        model: copy($0.model), effort: copy($0.effort), optionAsAlt: $0.option_as_alt,
        title: copy($0.title), lifecycle: $0.lifecycle, unread: $0.unread,
        coreID: $0.core_id == 0 ? nil : $0.core_id,
        replay: $0.replay,
        exitCode: $0.exit_kind == UInt32(AnyoneExitCode.rawValue) ? $0.exit_value : nil,
        exitSignal: $0.exit_kind == UInt32(AnyoneExitSignal.rawValue) ? $0.exit_value : nil,
        lastError: copy($0.last_error), recoveryConfirmation: $0.recovery_confirmation,
        adopted: $0.adopted, canExcerpt: $0.can_excerpt,
        visible: $0.visible, displaced: $0.displaced,
        createdAt: Date(timeIntervalSince1970: Double($0.created_at) / 1000),
        lastActiveAt: Date(timeIntervalSince1970: Double($0.last_active_at) / 1000),
        runUS: $0.run_us, readVersion: $0.read_version,
        finishedRunUS: $0.finished_run_us, exitScreenEmpty: $0.exit_screen_empty,
        remainingProcesses: $0.remaining_processes, verifyingExit: $0.verifying_exit,
        extraRunningSubcalls: $0.extra_running_subcalls,
        usage: SessionUsage(
          observedModel: copy($0.observed_model), observedEffort: copy($0.observed_effort),
          tokens: TokenUsage(
            input: $0.tokens_input, cacheRead: $0.tokens_cache_read,
            cacheWrite: $0.tokens_cache_write,
            output: $0.tokens_output, reasoning: $0.tokens_reasoning, context: $0.context_tokens),
          outputTokensPerSecond: $0.output_tokens_per_second, quotaAccountID: $0.quota_account_id,
          quotaPartner: Self.partner($0.quota_pool),
          costUSD: $0.cost_usd >= 0 ? $0.cost_usd : nil),
        shellAgent: copy($0.shell_agent).map { kind in ShellAgent(kind: kind, status: status) })
    }
    let subcalls = UnsafeBufferPointer(start: snapshot.subcalls, count: snapshot.subcall_count).map
    {
      Subcall(
        id: $0.id, session: UUID(uuid: $0.session.bytes), pid: $0.pid,
        agentKind: copy($0.agent_kind) ?? "", model: copy($0.model), effort: copy($0.effort),
        cwd: copy($0.cwd) ?? "",
        startedAt: Date(timeIntervalSince1970: Double($0.started_at_ms) / 1000),
        endedAt: $0.ended_at_ms == 0
          ? nil : Date(timeIntervalSince1970: Double($0.ended_at_ms) / 1000),
        cpuNS: $0.cpu_ns, stdinKind: $0.stdin_kind, stdoutPath: copy($0.stdout_path),
        stderrPath: copy($0.stderr_path), resultPath: copy($0.result_path),
        warning: $0.warning, warningLine: copy($0.warning_line),
        warningKeyword: copy($0.warning_keyword), pendingWarning: $0.pending_warning,
        parentID: $0.parent_id == 0 ? nil : $0.parent_id, eventLog: $0.event_log,
        timelineCandidate: $0.timeline_candidate,
        automaticLog: WorkspaceSubcallStream(code: $0.automatic_log))
    }
    subcallsBySession = Dictionary(grouping: subcalls, by: \.session)
    quotas = UnsafeBufferPointer(start: snapshot.quotas, count: snapshot.quota_count).map {
      Quota(
        agentKind: copy($0.agent_kind) ?? "", accountID: $0.account_id,
        window: copy($0.window) ?? "", usedPercent: $0.used_percent,
        resetsAt: $0.resets_at_ms == 0
          ? nil : Date(timeIntervalSince1970: Double($0.resets_at_ms) / 1000),
        observedAt: Date(timeIntervalSince1970: Double($0.observed_at_ms) / 1000),
        validUntil: Date(timeIntervalSince1970: Double($0.expires_at_ms) / 1000))
    }
    completedToday = snapshot.companion.today
    completedYesterday = snapshot.companion.yesterday
    companionEvent = CompanionEvent(snapshot.companion, quotas: quotas)
    system = SystemMetrics(
      cpuPercent: snapshot.system_cpu_percent >= 0 ? snapshot.system_cpu_percent : nil,
      cpuHistory: Array(
        UnsafeBufferPointer(
          start: snapshot.system_cpu_history, count: snapshot.system_cpu_history_count)),
      memUsedBytes: snapshot.system_mem_used_bytes, memTotalBytes: snapshot.system_mem_total_bytes,
      network: snapshot.system_network_valid
        ? .init(down: snapshot.system_network.0, up: snapshot.system_network.1) : nil)
    runningCount = snapshot.running_count
    daemonOutdated = snapshot.daemon_outdated
    daemonUpdating = snapshot.daemon_updating
    daemonAliveSessions = snapshot.daemon_alive_sessions
    daemonGeneration = snapshot.daemon_generation
    daemonAliveSessionsValid = snapshot.daemon_alive_sessions_valid
    preventSleep = snapshot.prevent_sleep
    focused = snapshot.has_focused ? UUID(uuid: snapshot.focused.bytes) : nil
    appActive = snapshot.app_active
    environmentRefresh =
      snapshot.environment_refresh_finished
      ? EnvironmentRefresh(ok: snapshot.environment_refresh_ok, ms: snapshot.environment_refresh_ms)
      : nil
  }
}

func copy(_ text: AnyoneText) -> String? {
  guard let bytes = text.ptr else { return nil }
  return String(decoding: UnsafeBufferPointer(start: bytes, count: text.len), as: UTF8.self)
}
