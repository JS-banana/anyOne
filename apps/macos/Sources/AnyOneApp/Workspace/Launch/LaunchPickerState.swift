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
  private(set) var directory: String?
  var targetName: String?
  var locations: [String] = []
  @ObservationIgnored weak var locationAnchor: NSView?
  @ObservationIgnored let rowAnchors = NSMapTable<NSNumber, NSView>.strongToWeakObjects()
  var onChooseDirectory: (() -> Void)?
  var onValidate: ((String, UInt64) -> Void)?
  private var directoryRevision: UInt64 = 0
  private var queued: Int64?
  var checkingDirectory = false
  var verified: WorkspaceLaunchDirectory?
  var directoryError: String?
  let fromSubcall: Bool
  var tools: WelcomeState
  // A mouse preview never changes the keyboard's launch target. Only an
  // explicit edit or keyboard navigation moves ownership to a different row.
  private(set) var selected: Profile?
  private(set) var preview: Profile?
  var active: Profile? { preview ?? selected }
  var expanded: Bool { preview != nil && preview?.agentKind != "shell" }
  var layout = LaunchPickerLayout()
  private(set) var filter = ""
  var filtering = false
  // Retain original input events only until AppKit installs the field editor.
  // They must never be interpreted as a preset title or forwarded to a PTY.
  @ObservationIgnored var editingKeys: [NSEvent] = []
  @ObservationIgnored weak var filterField: NSTextField?
  @ObservationIgnored var composing: () -> Bool = { false }
  var keyboardNavigation = false
  var issue: String?
  enum Focus: Equatable {
    case tools
    case model(Int)
    case level(Int)
    case launch, custom, reset, presets, directory
  }
  var focus: Focus = .tools
  @ObservationIgnored var moved: (CGPoint) -> Void = { _ in }
  @ObservationIgnored var onLayout: () -> Void = {}
  @ObservationIgnored var onFocus: () -> Void = {}
  @ObservationIgnored var pointer: () -> CGPoint? = { nil }
  @ObservationIgnored private var hover = LaunchHover()
  @ObservationIgnored private var timer: Task<Void, Never>?

  var visible: [Profile] {
    let needle = filter.trimmingCharacters(in: .whitespacesAndNewlines)
    guard !needle.isEmpty else { return profiles }
    return profiles.filter {
      [$0.spokenName, $0.agentKind, toolName($0), draft(for: $0).model].contains {
        $0.localizedCaseInsensitiveContains(needle)
      }
    }
  }

  func separatesShell(_ profile: Profile) -> Bool {
    guard profile.agentKind == "shell" else { return false }
    let items = visible
    return items.first?.id != profile.id
      && items.first(where: { $0.agentKind == "shell" })?.id == profile.id
  }

  func filterTools(_ value: String) {
    guard !finished, value != filter else { return }
    queued = nil
    filter = value
    collapse()
    selected = visible.first
    issue = nil
  }

  func openLocations() {
    guard let anchor = locationAnchor, anchor.window != nil, onChooseDirectory != nil else {
      return
    }
    pausePointer()
    let menu = NSMenu()
    for path in locations {
      let item = menu.addItem(
        withTitle: WorkspaceDirectory.display(path),
        action: #selector(pickLocation(_:)), keyEquivalent: "")
      item.target = self
      item.representedObject = path
      item.state = directory?.utf8.elementsEqual(path.utf8) == true ? .on : .off
    }
    if !locations.isEmpty { menu.addItem(.separator()) }
    let other = menu.addItem(withTitle: "选择其他目录…", action: nil, keyEquivalent: "")
    other.target = self
    other.action = #selector(pickLocation(_:))
    menu.popUp(
      positioning: nil, at: NSPoint(x: 0, y: anchor.isFlipped ? anchor.bounds.maxY : 0), in: anchor)
  }

  @objc private func pickLocation(_ sender: NSMenuItem) {
    if let path = sender.representedObject as? String {
      chooseDirectory(path)
    } else {
      onChooseDirectory?()
    }
  }

  func chooseDirectory(_ path: String) {
    guard !finished, !composing(), let onValidate else { return }
    directory = path
    directoryRevision &+= 1
    directoryError = nil
    verified = nil
    queued = nil
    issue = nil
    checkingDirectory = true
    onValidate(path, directoryRevision)
  }

  func receiveDirectory(_ result: Result<WorkspaceOutcome, WorkspaceError>, revision: UInt64) {
    guard !finished, revision == directoryRevision, checkingDirectory else { return }
    checkingDirectory = false
    switch result {
    case .success(.directory(let value)): verified = value
    case .failure(let error): directoryError = error.message
    default: directoryError = "未能确认工作目录"
    }
    if let queued {
      self.queued = nil
      launch(queued)
    }
  }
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
    get { active.map { draft(for: $0).model } ?? "" }
    set {
      guard let selected = active, !finished, newValue != model else { return }
      queued = nil
      issue = nil
      var value = draft(for: selected)
      value.model = newValue
      if family(for: newValue) != nil { value.effort = "" }
      drafts[selected.id] = value
    }
  }

  private(set) var effort: String {
    get { active.map { draft(for: $0).effort } ?? "" }
    set {
      guard let selected = active, !finished else { return }
      queued = nil
      issue = nil
      drafts[selected.id, default: Draft(selected)].effort = newValue
    }
  }

  var modified: Bool {
    guard let selected = active else { return false }
    return draft(for: selected) != Draft(selected)
  }

  func reset() {
    guard let selected = active, !finished else { return }
    queued = nil
    issue = nil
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
  var animateOptions = false
  private var finished = false
  @ObservationIgnored var canUse: (Profile) -> Bool = { _ in true }
  @ObservationIgnored var onLaunch: (Choice) -> Void = { _ in }
  @ObservationIgnored var onEdit: () -> Void = {}
  @ObservationIgnored var onCancel: () -> Void = {}

  init(
    profiles: [Profile], preferred: String?, fallback: Int64?, directory: String?,
    fromSubcall: Bool, tools: WelcomeState = WelcomeState()
  ) {
    let byTool = Profile.ordered(profiles)
    let ordered =
      byTool.filter { $0.agentKind == "codex" } + byTool.filter { $0.agentKind != "codex" }
    // A long list of custom presets for one agent must not push the other
    // tools or the ordinary shell off the first screen. Preserve the order
    // within each group and use the same order for arrow-key navigation.
    self.profiles =
      ordered.count > Self.visibleRows
      ? ordered.filter(\.isDefault) + ordered.filter { !$0.isDefault } : ordered
    layout = LaunchPickerLayout(rows: profiles.count)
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
    return active?.agentKind == "shell" ? "使用登录 Shell" : "仅本次生效，不改预设"
  }

  func select(_ id: Int64) {
    guard !finished, let profile = profiles.first(where: { $0.id == id }) else { return }
    if selected?.id != id { queued = nil }
    collapse()
    issue = nil
    selected = profile
    modelIndex = 0
  }

  func move(_ offset: Int) {
    let rows = visible
    guard let index = rows.firstIndex(where: { $0.id == selected?.id }) else { return }
    select(rows[min(rows.count - 1, max(0, index + offset))].id)
  }

  func pausePointer() {
    timer?.cancel()
    timer = nil
    hover.pause(at: pointer())
  }

  func enter() {
    if hover.pending?.action == .collapse {
      track(.gap, at: pointer() ?? .zero)
    }
  }

  func track(_ target: LaunchHover.Target, at point: CGPoint) {
    guard presented, !finished, !composing(), modelQuery == nil, queued == nil, editingKeys.isEmpty
    else { return }
    let previous = hover.pending
    hover.move(
      target, at: point, expanded: preview?.id, layout: layout,
      keyboardInOptions: focus != .tools, now: .now)
    guard hover.pending != previous else { return }
    if case .row = target, hover.pending != nil { keyboardNavigation = false }

    timer?.cancel()
    guard let next = hover.pending else {
      timer = nil
      return
    }
    timer = Task { [weak self] in
      do { try await Task.sleep(until: next.deadline, clock: .continuous) } catch { return }
      guard let self, !self.finished, self.presented, self.hover.pending == next,
        let action = self.hover.take(at: .now)
      else { return }
      switch action {
      case .preview(let id): self.expand(id, keyboard: false)
      case .collapse: self.collapse()
      }
    }
  }

  func expand(_ id: Int64, keyboard: Bool) {
    guard !finished, !composing(), let row = visible.first(where: { $0.id == id }) else { return }
    if queued != id { queued = nil }
    if hover.pending != nil { pausePointer() }
    if !keyboard { keyboardNavigation = false }
    if keyboard {
      keyboardNavigation = true
      pausePointer()
      selected = row
    }
    if preview?.id != id {
      editingKeys.removeAll()
      modelQuery = nil
      issue = nil
      preview = row
    }
    if keyboard && expanded {
      focus = .model(options.firstIndex(where: { $0.matches(model) }) ?? 0)
    } else {
      focus = .tools
    }
    onLayout()
  }

  func collapse() {
    let hadPreview = preview != nil
    pausePointer()
    editingKeys.removeAll()
    modelQuery = nil
    preview = nil
    focus = .tools
    if hadPreview { onLayout() }
  }

  func beginCustom() {
    guard expanded, let active, !finished else { return }
    pausePointer()
    selected = active
    focus = .custom
    modelQuery = ""
    onLayout()
  }

  var options: [Model] {
    let values = models
    var result = Array(values.dropFirst())
    if !model.isEmpty && !result.contains(where: { $0.matches(model) }) {
      result.insert(Model(id: model, name: model, family: nil), at: 0)
    }
    if let cli = values.first { result.append(cli) }
    return result
  }

  var choices: [String] { levels.filter { !$0.isEmpty } }

  static func levelName(_ value: String) -> String {
    switch value {
    case "": "默认"
    case "low": "低"
    case "medium": "中"
    case "high": "高"
    case "xhigh": "超高"
    case "minimal": "最低"
    case "none", "off": "关闭"
    default: LaunchSuggestions.effortTitle(value)
    }
  }

  func toolName(_ profile: Profile) -> String {
    guard profile.name == profile.agentKind else { return profile.displayName }
    if profile.agentKind == "claude" { return "Claude Code" }
    if profile.agentKind == "agy", draft(for: profile).model.hasPrefix("gemini-") {
      return "Gemini"
    }
    return profile.displayName
  }

  func summary(for profile: Profile) -> String {
    let value = draft(for: profile)
    let compact =
      profile.agentKind == "pi" && value.model.hasPrefix("openai-codex/gpt-")
      ? String(value.model.dropFirst("openai-codex/".count)) : value.model
    let label =
      compact.isEmpty
      ? "CLI 默认" : AgentAppearance.modelName(compact, agent: profile.agentKind)
    guard value != Draft(profile) else { return label }
    let level =
      LaunchSuggestions.family(kind: profile.agentKind, model: value.model)?.level(for: value.model)
      ?? value.effort
    return level.isEmpty ? label : "\(label) · \(Self.levelName(level))"
  }

  func cancelEditing() {
    editingKeys.removeAll()
    if modelQuery != nil {
      modelQuery = nil
      focus = .model(options.firstIndex(where: { $0.matches(model) }) ?? 0)
    } else {
      filterTools("")
      filtering = false
    }
    onFocus()
  }

  func pick(_ row: Model) {
    guard let active, !finished else { return }
    selected = active
    choose(row)
    focus =
      keyboardNavigation ? .model(options.firstIndex(where: { $0.matches(model) }) ?? 0) : .tools
    onFocus()
  }

  func selectLevel(_ level: String) {
    guard let active, levels.contains(level), !finished else { return }
    selected = active
    setEffort(level)
    focus = keyboardNavigation ? .level(choices.firstIndex(of: level) ?? -1) : .tools
    onFocus()
  }

  private var suggestions: LaunchSuggestions {
    LaunchSuggestions(kind: active?.agentKind ?? "", profiles: profiles)
  }

  private func family(for id: String) -> LaunchSuggestions.Family? {
    LaunchSuggestions.family(kind: active?.agentKind ?? "", model: id)
  }

  var models: [Model] {
    var rows = [Model(id: "", name: "CLI 默认", family: nil)]
    for id in suggestions.models where !rows.contains(where: { $0.matches(id) }) {
      if let family = family(for: id) {
        let initial =
          active?.model.flatMap { family.level(for: $0) }
          ?? (family.levels.contains("high") ? "high" : family.levels[0])
        rows.append(Model(id: family.model(initial), name: family.name, family: family))
      } else {
        // Claude's built-in aliases read as names; full model IDs stay verbatim.
        let name =
          active?.agentKind == "claude"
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
    pick(results[modelIndex])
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
    guard let selected = active else { return "请先创建启动预设" }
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
    timer?.cancel()
    timer = nil
    queued = nil
    preview = nil
    filter = ""
    editingKeys.removeAll()
    filtering = false
    drafts.removeAll()
    modelQuery = nil
    presented = false
  }

  func start() {
    guard let selected else { return }
    launch(selected.id)
  }

  /// Capture the button's identity synchronously. A pending directory check
  /// can only finish this explicit choice, never a subsequent hover.
  func launch(_ id: Int64) {
    guard !finished, modelQuery == nil, queued == nil, editingKeys.isEmpty, !composing(),
      let profile = visible.first(where: { $0.id == id })
    else { return }
    pausePointer()
    selected = profile
    if preview?.id != id {
      preview = nil
      onLayout()
    }
    guard canUse(profile) else {
      isCurrent = false
      return
    }
    if checkingDirectory {
      queued = id
      return
    }
    guard problem == nil else {
      issue = problem
      if profile.agentKind != "shell" { expand(id, keyboard: false) }
      return
    }
    let chosen = draft(for: profile)
    finished = true
    onLaunch(
      Choice(
        profile: profile, model: chosen.model, effort: chosen.effort,
        directoryRequest: verified?.request ?? 0))
  }
}
