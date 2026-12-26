import AppKit
import Observation

@MainActor @Observable
final class LaunchPickerState {
  typealias Profile = WorkspaceSnapshot.Profile

  struct Choice {
    let profile: Profile
    let model: String
    let effort: String
    var directoryRequest: UInt64 = 0

    func command(project: Int64, cwd: String?) -> WorkspaceRuntime.Command {
      .createPickedSession(
        projectID: project, cwd: cwd, profileID: profile.id, revision: profile.revision,
        model: model, effort: effort, directoryRequest: directoryRequest)
    }
  }

  struct Model: Identifiable {
    let id: String
    let name: String
    let family: LaunchSuggestions.Family?

    func matches(_ value: String) -> Bool {
      value == id || family?.level(for: value) != nil
    }
  }

  let profiles: [Profile]
  let directory: String?
  var checkingDirectory = false
  var verified: WorkspaceLaunchDirectory?
  var directoryError: String?
  let fromSubcall: Bool
  var tools: WelcomeState
  private(set) var selected: Profile?
  var model = "" {
    didSet {
      if model != oldValue, family(for: model) != nil { effort = "" }
    }
  }
  private(set) var effort = ""
  var isCurrent = true
  var presented = false
  private var finished = false
  var canUse: (Profile) -> Bool = { _ in true }
  var onLaunch: (Choice) -> Void = { _ in }
  var onEdit: () -> Void = {}
  var onCancel: () -> Void = {}

  init(
    profiles: [Profile], preferred: String?, fallback: Int64?, directory: String?,
    fromSubcall: Bool, tools: WelcomeState = WelcomeState()
  ) {
    self.profiles = Profile.ordered(profiles)
    self.directory = directory
    self.fromSubcall = fromSubcall
    self.tools = tools
    if let profile = WorkspacePresentation.defaultProfile(
      for: preferred, profiles: self.profiles, fallback: fallback)
      ?? self.profiles.first
    {
      select(profile.id)
    }
  }

  func select(_ id: Int64) {
    guard selected?.id != id, let profile = profiles.first(where: { $0.id == id }) else { return }
    selected = profile
    model = profile.model ?? ""
    effort = profile.effort ?? ""
  }

  func move(_ offset: Int) {
    guard let index = profiles.firstIndex(where: { $0.id == selected?.id }) else { return }
    select(profiles[min(profiles.count - 1, max(0, index + offset))].id)
  }

  private var suggestions: LaunchSuggestions {
    LaunchSuggestions(kind: selected?.agentKind ?? "", profiles: profiles)
  }

  private func family(for id: String) -> LaunchSuggestions.Family? {
    LaunchSuggestions.family(kind: selected?.agentKind ?? "", model: id)
  }

  var models: [Model] {
    var rows = [Model(id: "", name: "CLI 默认", family: nil)]
    for id in suggestions.models where !rows.contains(where: { $0.matches(id) }) {
      if let family = family(for: id) {
        let initial = selected?.model.flatMap { family.level(for: $0) } ?? "high"
        rows.append(Model(id: family.model(initial), name: family.name, family: family))
      } else {
        // Claude's built-in aliases read as names; full model IDs stay verbatim.
        let name =
          selected?.agentKind == "claude"
            && LaunchSuggestions.builtins(kind: "claude", efforts: false).contains(id)
          ? id.capitalized : id
        rows.append(Model(id: id, name: name, family: nil))
      }
    }
    return rows
  }

  var selectedEffort: String {
    effort.isEmpty ? (family(for: model)?.level(for: model) ?? "") : effort
  }

  var levels: [String] {
    var values = family(for: model)?.levels ?? [""] + suggestions.efforts
    if !values.contains(selectedEffort) { values.append(selectedEffort) }
    return values
  }

  func choose(_ row: Model) {
    guard !row.matches(model) else { return }
    let previous = selectedEffort
    if let family = row.family {
      model = family.levels.contains(previous) ? family.model(previous) : row.id
      effort = ""
    } else {
      model = row.id
    }
  }

  func setEffort(_ value: String) {
    if let family = family(for: model), family.levels.contains(value) {
      // Select the actual agy variant without layering a second --effort on it.
      model = family.model(value)
      effort = ""
    } else {
      effort = value
    }
  }

  var problem: String? {
    guard let selected else { return "请先创建启动预设" }
    guard isCurrent else { return "预设或目录已变更，请重新打开" }
    if let reason = tools.unavailableReason(for: selected.agentKind) { return reason }
    if checkingDirectory { return "正在核对工作目录…" }
    if let directoryError { return directoryError }
    let saved = LaunchProfileForm(selected)
    // Preserve an existing preset verbatim when the user makes no changes.
    if saved.model == model && saved.effort == effort { return nil }
    guard let result = saved.validate(kind: selected.agentKind, pick: (model, effort)) else {
      return "无法检查启动选项"
    }
    return result.kindError ?? result.errors[.model] ?? result.errors[.effort]
      ?? result.errors[.extraArgs]
  }

  func dismiss() { finished = true }

  func start() {
    guard !finished, let selected, problem == nil else { return }
    guard canUse(selected) else {
      isCurrent = false
      return
    }
    finished = true
    onLaunch(
      Choice(
        profile: selected, model: model, effort: effort, directoryRequest: verified?.request ?? 0))
  }
}
