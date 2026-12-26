import CAnyoneCore
import Foundation

struct WorkspaceHistoryRow: Equatable, Sendable, Identifiable {
  let id: UUID
  let projectID: Int64
  let projectName: String
  let agent: String
  let title: String?
  let model: String?
  let effort: String?
  let createdAt: Date
  let archivedAt: Date
  let startsNewConversation: Bool
  var adopted = false

  var displayTitle: String {
    WorkspacePresentation.title(title, agent: agent, createdAt: createdAt)
  }

  var reopenHint: String? {
    if adopted { return "原启动参数无法核实，需要重新选择预设" }
    if agent == "shell" { return "将在原目录启动新终端" }
    return startsNewConversation ? "没有可接续的记录，将新开对话" : nil
  }

  var modelAndEffort: String {
    [model, effort].compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: " · ")
  }
}

extension WorkspaceHistoryRow {
  // Copy each value while its bytes are still borrowed from the callback.
  init(_ row: AnyoneArchivedSession) {
    self.init(
      id: UUID(uuid: row.uuid.bytes), projectID: row.project_id,
      projectName: copy(row.project_name) ?? "", agent: copy(row.agent_kind) ?? "",
      title: copy(row.title), model: copy(row.model), effort: copy(row.effort),
      createdAt: Date(timeIntervalSince1970: Double(row.created_at) / 1000),
      archivedAt: Date(timeIntervalSince1970: Double(row.archived_at) / 1000),
      startsNewConversation: row.starts_new_conversation, adopted: row.adopted)
  }
}
