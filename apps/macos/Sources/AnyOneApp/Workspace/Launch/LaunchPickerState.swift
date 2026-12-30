import AppKit
import Observation

@MainActor @Observable
final class LaunchPickerState {
  typealias Profile = WorkspaceSnapshot.Profile
  static let visibleRows = 6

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
  struct Draft: Equatable {
    var model: String
    var effort: String

    init(_ profile: Profile) {
      model = profile.model ?? ""
      effort = profile.effort ?? ""
    }
  }

  // This dictionary belongs to one presentation. Reading a row, previewing
  // it or choosing a different tool never mutates its saved profile.
  private var drafts: [Int64: Draft] = [:]
  func draft(for profile: Profile) -> Draft { drafts[profile.id] ?? Draft(profile) }

  var model: String {
    get { selected.map { draft(for: $0).model } ?? "" }
    set {
      guard let selected, !finished, newValue != model else { return }
      var value = draft(for: selected)
      value.model = newValue
      if family(for: newValue) != nil { value.effort = "" }
      drafts[selected.id] = value
    }
  }

  private(set) var effort: String {
    get { selected.map { draft(for: $0).effort } ?? "" }
    set {
      guard let selected, !finished else { return }
      drafts[selected.id, default: Draft(selected)].effort = newValue
    }
  }

  var modified: Bool {
    guard let selected else { return false }
    return draft(for: selected) != Draft(selected)
  }

  func reset() {
    guard let selected, !finished else { return }
    modelQuery = nil
    drafts[selected.id] = nil
  }

  // A filter is never a launch argument. Selecting the explicit custom
  // result commits the typed ID, just like picking a suggested model.
  var modelQuery: String? {
    didSet {
      guard modelQuery != oldValue else { return }
      if let text = modelQuery, text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
        modelIndex = modelResults.firstIndex { $0.matches(model) } ?? 0
      } else {
        modelIndex = 0
      }
    }
  }
  private(set) var modelIndex = 0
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
    let ordered = Profile.ordered(profiles)
    // A long list of custom presets for one agent must not push the other
    // tools or the ordinary shell off the first screen. Preserve the order
    // within each group and use the same order for arrow-key navigation.
    self.profiles =
      ordered.count > Self.visibleRows
      ? ordered.filter(\.isDefault) + ordered.filter { !$0.isDefault } : ordered
    self.directory = directory
    self.fromSubcall = fromSubcall
    self.tools = tools
    if let profile = WorkspacePresentation.defaultProfile(
      for: preferred, profiles: ordered, fallback: fallback)
      ?? ordered.first
    {
      select(profile.id)
    }
  }

  var launchNote: String {
    if fromSubcall { return "仅沿用目录，不带入任务" }
    return selected?.agentKind == "shell" ? "使用登录 Shell" : "仅本次生效，不改预设"
  }

  func select(_ id: Int64) {
    guard !finished, selected?.id != id, let profile = profiles.first(where: { $0.id == id }) else {
      return
    }
    selected = profile
    modelQuery = nil
    modelIndex = 0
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
        let initial =
          selected?.model.flatMap { family.level(for: $0) }
          ?? (family.levels.contains("high") ? "high" : family.levels[0])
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

  var modelResults: [Model] {
    guard let query = modelQuery?.trimmingCharacters(in: .whitespacesAndNewlines) else { return [] }
    if query.isEmpty {
      var all = models
      if !all.contains(where: { $0.matches(model) }) {
        all.insert(Model(id: model, name: model, family: nil), at: 1)
      }
      return all
    }
    // A complete agy variant is already a choice of both model and effort.
    if family(for: query) != nil { return [Model(id: query, name: query, family: nil)] }
    var results = models.filter {
      $0.id.localizedCaseInsensitiveContains(query)
        || $0.name.localizedCaseInsensitiveContains(query)
    }
    if !results.contains(where: { $0.id == query }) {
      results.append(Model(id: query, name: "使用 ID「\(query)」", family: nil))
    }
    return results
  }

  func moveModel(_ offset: Int) {
    modelIndex = max(0, min(modelIndex + offset, modelResults.count - 1))
  }

  func confirmModel() {
    let results = modelResults
    guard results.indices.contains(modelIndex) else { return }
    choose(results[modelIndex])
  }

  var levels: [String] {
    var values = family(for: model)?.levels ?? [""] + suggestions.efforts
    if !values.contains(selectedEffort) { values.append(selectedEffort) }
    return values
  }

  func choose(_ row: Model) {
    modelQuery = nil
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

  func dismiss() {
    finished = true
    drafts.removeAll()
    modelQuery = nil
    presented = false
  }

  func start() {
    guard !finished, modelQuery == nil, let selected, problem == nil else { return }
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
