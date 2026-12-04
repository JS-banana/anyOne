import CAnyoneCore
import Foundation

struct WorkspaceSnapshot: Sendable {
  struct Project: Sendable, Identifiable {
    let id: Int64
    let name: String
    let root: String
  }

  struct Profile: Sendable, Identifiable {
    let id: Int64
    let agentKind: String
    let name: String
    let model: String?
    let effort: String?
    let optionAsAlt: UInt32
    let isDefault: Bool
  }

  struct Session: Sendable, Identifiable {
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
    let exitCode: Int32?
    let exitSignal: Int32?
    let lastError: String?
    var recoveryConfirmation: Bool = false
    let visible: Bool
    let displaced: Bool
    let createdAt: Date
    let lastActiveAt: Date
  }

  let projects: [Project]
  let profiles: [Profile]
  let sessions: [Session]
  let runningCount: Int
  let preventSleep: Bool
  let focused: UUID?
  let appActive: Bool
  let environmentRefresh: (ok: Bool, ms: UInt64)?

}

extension WorkspaceSnapshot {
  // Copy inside the callback; no borrowed addresses in the Swift model.
  init(_ snapshot: AnyoneWorkspaceSnapshot) {
    projects = UnsafeBufferPointer(start: snapshot.projects, count: snapshot.project_count).map {
      Project(id: $0.id, name: copy($0.name) ?? "", root: copy($0.root) ?? "")
    }
    profiles = UnsafeBufferPointer(start: snapshot.profiles, count: snapshot.profile_count).map {
      Profile(
        id: $0.id, agentKind: copy($0.agent_kind) ?? "", name: copy($0.name) ?? "",
        model: copy($0.model), effort: copy($0.effort), optionAsAlt: $0.option_as_alt,
        isDefault: $0.is_default)
    }
    sessions = UnsafeBufferPointer(start: snapshot.sessions, count: snapshot.session_count).map {
      Session(
        id: UUID(uuid: $0.uuid.bytes), projectID: $0.project_id, cwd: copy($0.cwd) ?? "",
        agentKind: copy($0.agent_kind) ?? "", profileID: $0.profile_id == 0 ? nil : $0.profile_id,
        model: copy($0.model), effort: copy($0.effort), optionAsAlt: $0.option_as_alt,
        title: copy($0.title), lifecycle: $0.lifecycle, unread: $0.unread,
        coreID: $0.core_id == 0 ? nil : $0.core_id,
        exitCode: $0.exit_kind == UInt32(AnyoneExitCode.rawValue) ? $0.exit_value : nil,
        exitSignal: $0.exit_kind == UInt32(AnyoneExitSignal.rawValue) ? $0.exit_value : nil,
        lastError: copy($0.last_error), recoveryConfirmation: $0.recovery_confirmation,
        visible: $0.visible, displaced: $0.displaced,
        createdAt: Date(timeIntervalSince1970: Double($0.created_at) / 1000),
        lastActiveAt: Date(timeIntervalSince1970: Double($0.last_active_at) / 1000))
    }
    runningCount = snapshot.running_count
    preventSleep = snapshot.prevent_sleep
    focused = snapshot.has_focused ? UUID(uuid: snapshot.focused.bytes) : nil
    appActive = snapshot.app_active
    environmentRefresh =
      snapshot.environment_refresh_finished
      ? (snapshot.environment_refresh_ok, snapshot.environment_refresh_ms) : nil
  }
}

func copy(_ text: AnyoneText) -> String? {
  guard let bytes = text.ptr else { return nil }
  return String(decoding: UnsafeBufferPointer(start: bytes, count: text.len), as: UTF8.self)
}
