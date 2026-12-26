import CAnyoneCore
import Foundation

enum WorkspaceRecoveryPlan: Equatable, Sendable {
  case checking, resume, fresh, shell, choosePreset
  case unavailable(String)

  init(_ value: UInt32) {
    switch value {
    case AnyoneRecoveryResume.rawValue: self = .resume
    case AnyoneRecoveryFresh.rawValue: self = .fresh
    case AnyoneRecoveryShell.rawValue: self = .shell
    case AnyoneRecoveryChoosePreset.rawValue: self = .choosePreset
    case AnyoneRecoveryMissingDirectory.rawValue:
      self = .unavailable("原工作目录不可用，请先恢复目录或访问权限。")
    case AnyoneRecoveryDataDirectoryChanged.rawValue:
      self = .unavailable("当前工具的数据目录与原会话不同。")
    case AnyoneRecoveryPermissionDenied.rawValue:
      self = .unavailable("没有读取原转录的权限，请恢复权限后重试。")
    default:
      self = .unavailable("无法核实原对话。转录可能已移动、压缩或更换。")
    }
  }

  var action: String {
    switch self {
    case .checking: "正在检查…"
    case .resume: "继续原对话"
    case .fresh: "按原预设新建"
    case .shell: "在原目录打开新终端"
    case .choosePreset: "选择预设…"
    case .unavailable: "检查原因…"
    }
  }

  var detail: String {
    switch self {
    case .choosePreset: "原启动参数无法核实，需要重新选择预设"
    case .unavailable(let reason): reason
    default: action
    }
  }

  var needsReview: Bool {
    switch self {
    case .choosePreset, .unavailable: true
    default: false
    }
  }
}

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
  let cwd: String
  let recovery: WorkspaceRecoveryPlan

  var displayTitle: String {
    WorkspacePresentation.title(title, agent: agent, createdAt: createdAt)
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
      cwd: copy(row.cwd) ?? "", recovery: WorkspaceRecoveryPlan(row.recovery))
  }
}
