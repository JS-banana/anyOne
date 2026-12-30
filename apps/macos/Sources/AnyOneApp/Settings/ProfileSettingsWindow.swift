import AppKit
import SwiftUI

@MainActor
final class ProfileSettingsWindow: NSObject, NSWindowDelegate, NSTableViewDataSource,
  NSTableViewDelegate, NSComboBoxDelegate
{
  typealias Field = LaunchProfileForm.Field
  typealias Submit = (WorkspaceRuntime.Command, WorkspaceRuntime.Completion?) -> Void

  private struct EditKey: Hashable {
    let profile: Int64
    let field: Field
  }

  let window: WorkspaceWindow
  private let submit: Submit?
  private let table = NSTableView()
  private let name = NSTextField()
  private let model = NSComboBox()
  private let agentImage = NSImageView()
  private let agentName = NSTextField(labelWithString: "")
  private let effort = NSComboBox()
  private let args = NSTextField()
  private let env = ProfileEnvironmentTextView()
  private let alt = NSPopUpButton()
  private let preview = NSTextField(wrappingLabelWithString: "")
  private let previewTitle = NSTextField(labelWithString: "启动命令预览")
  private let defaultButton = NSButton(title: "设为默认", target: nil, action: nil)
  private let removeButton = HoverIconButton(
    symbol: "minus", accessibilityDescription: "删除预设", pointSize: 12, weight: .semibold)
  let state: SettingsState
  private let editor = NSView()
  var onSubcallsChanged: ((SubcallPreferences) -> Void)? {
    get { state.onSubcallsChanged }
    set { state.onSubcallsChanged = newValue }
  }
  var subcallPreferences: SubcallPreferences {
    get { state.subcalls }
    set { state.loadSubcalls(newValue) }
  }
  private let empty = NSTextField(labelWithString: "点击“+”新建启动预设。")
  private let commandError = NSTextField(wrappingLabelWithString: "")
  private let form = NSStackView()
  private var groups: [Field: NSStackView] = [:]
  private var errors: [Field: NSTextField] = [:]
  private var profiles: [WorkspaceSnapshot.Profile] = []
  private var selectingRow = false
  private var selection: WorkspaceSnapshot.Profile?
  private var pendingEdits: [EditKey: (token: UUID, value: String)] = [:]
  private var saveErrors: [EditKey: String] = [:]
  private var draftErrors: [Field: String] = [:]
  private var pendingCommands: [UUID: String] = [:]
  private var finishing = false
  private var drain: CheckedContinuation<[String], Never>?
  private var drainTimeout: Task<Void, Never>?
  private var adding = false

  init(
    instance: WorkspaceInstance = .standard, page: SettingsPage = .profiles,
    updates: UpdateMenu = UpdateMenu(), submit: Submit? = nil
  ) {
    state = SettingsState(page: page)
    self.submit = submit
    window = WorkspaceWindow(
      contentRect: NSRect(x: 0, y: 0, width: 900, height: 606),
      styleMask: [.titled, .closable, .resizable, .fullSizeContentView], backing: .buffered,
      defer: false)
    super.init()
    window.instance = instance
    window.title = instance.title("设置")
    window.isReleasedWhenClosed = false
    window.delegate = self
    window.autorecalculatesKeyViewLoop = true
    window.handleShortcut = { [weak window, weak state] action in
      guard let window, window.attachedSheet == nil, let state else { return false }
      switch action {
      case .close: window.performClose(nil)
      case .fontSize(let change) where state.page == .terminal:
        state.fontSize = state.fontSize.applying(change)
      default: return false
      }
      return true
    }
    buildPresetEditor()
    state.finishEditing = { [weak self] in
      // Leave keyboard focus on the category list when arrowing past presets.
      guard let self, Field.allCases.contains(where: isEditing) else { return }
      window.makeFirstResponder(nil)
    }
    let host = NSHostingView(
      rootView: WorkspaceSettings(
        state: state, instance: instance, editor: editor, updates: updates))
    host.sizingOptions = []
    host.safeAreaRegions = []
    window.contentView = host
    window.titleVisibility = .hidden
    window.titlebarAppearsTransparent = true
    window.contentMinSize = NSSize(width: 760, height: 568)
    window.setContentSize(NSSize(width: 900, height: 606))
    window.backgroundColor = Theme.settingsBody.native
    window.contentView?.layoutSubtreeIfNeeded()
    window.center()
  }

  func show() {
    if selection == nil { select(profiles.first?.id) }
    window.makeKeyAndOrderFront(nil)
  }

  func windowShouldClose(_ sender: NSWindow) -> Bool {
    sender.makeFirstResponder(nil)
    return true
  }

  func windowWillClose(_ notification: Notification) { select(nil) }

  func finishEditingForTermination(timeout: Duration = .seconds(1)) async -> [String] {
    // Resigning the field editor can synchronously submit the final edit.
    window.makeFirstResponder(nil)
    finishing = true
    guard !pendingCommands.isEmpty else { return [] }
    return await withCheckedContinuation { continuation in
      drain = continuation
      drainTimeout = Task { [weak self] in
        do { try await Task.sleep(for: timeout) } catch { return }
        guard let self else { return }
        self.finishDrain(with: Set(self.pendingCommands.values).sorted())
      }
    }
  }

  private func finishDrain(with fields: [String]) {
    guard let drain else { return }
    self.drain = nil
    drainTimeout?.cancel()
    drainTimeout = nil
    drain.resume(returning: fields)
  }

  private func submitPreset(
    _ command: WorkspaceRuntime.Command, title: String,
    completion: @escaping WorkspaceRuntime.Completion
  ) {
    guard let submit, !finishing else { return }
    let token = UUID()
    pendingCommands[token] = title
    submit(command) { [weak self] result in
      guard let self else { return }
      completion(result)
      self.pendingCommands.removeValue(forKey: token)
      if self.pendingCommands.isEmpty { self.finishDrain(with: []) }
    }
  }

  func receive(_ profiles: [WorkspaceSnapshot.Profile]) {
    let ordered = WorkspaceSnapshot.Profile.ordered(profiles)
    guard ordered != self.profiles else { return }
    self.profiles = ordered
    let ids = Set(ordered.map(\.id))
    saveErrors = saveErrors.filter { ids.contains($0.key.profile) }
    selectingRow = true
    table.reloadData()
    selectingRow = false
    select(ordered.first { $0.id == selection?.id }?.id ?? ordered.first?.id)
  }

  func select(_ id: Int64?, focusName: Bool = false) {
    let profile = profiles.first { $0.id == id }
    let changed = selection?.id != profile?.id
    if changed, state.page == .profiles, window.firstResponder !== table {
      window.makeFirstResponder(nil)
    }
    defer { selectingRow = false }
    selectingRow = true
    selection = profile
    if let index = profiles.firstIndex(where: { $0.id == id }) {
      table.selectRowIndexes(IndexSet(integer: index), byExtendingSelection: false)
      if changed { table.scrollRowToVisible(index) }
    } else {
      table.deselectAll(nil)
    }
    defaultButton.isHidden =
      profile?.isDefault != false || profile?.hasAlternatives(in: profiles) != true
    removeButton.isEnabled = profile != nil
    form.isHidden = profile == nil
    empty.isHidden = profile != nil
    if changed {
      draftErrors.removeAll()
      setCommandError(nil)
    }
    guard let profile else { return }
    if changed {
      let isShell = profile.agentKind == "shell"
      for field in Field.allCases {
        groups[field]?.isHidden = isShell && [.model, .effort, .extraArgs].contains(field)
      }
      agentImage.image = AgentAppearance.menuImage(profile.agentKind)
      agentName.stringValue = AgentAppearance.name(profile.agentKind)
    }
    if changed { window.recalculateKeyViewLoop() }
    // An immediate save must not reshuffle the menu under the pointer.
    let suggestions = LaunchSuggestions(
      kind: profile.agentKind, profiles: profiles.filter { $0.id != profile.id })
    let family = LaunchSuggestions.family(kind: profile.agentKind, model: profile.model ?? "")
    let level = family?.level(for: profile.model ?? "")
    effort.placeholderString = level.map { "随模型 · \(LaunchSuggestions.effortTitle($0))" } ?? "默认档位"
    for (box, values) in [
      (model, suggestions.models), (effort, family?.levels ?? suggestions.efforts),
    ] {
      guard changed || box.currentEditor() == nil, box.objectValues as? [String] != values else {
        continue
      }
      box.removeAllItems()
      box.addItems(withObjectValues: values)
    }
    refreshFields(profile, changedSelection: changed)
    if focusName {
      window.makeFirstResponder(name)
      name.selectText(nil)
    }
  }

  private func refreshFields(_ profile: WorkspaceSnapshot.Profile, changedSelection: Bool = false) {
    let saved = LaunchProfileForm(profile)
    let validation = saved.validate(kind: profile.agentKind)
    preview.stringValue = validation?.preview ?? "暂无有效命令"
    preview.toolTip = validation?.preview
    for field in Field.allCases {
      let key = EditKey(profile: profile.id, field: field)
      let pending = pendingEdits[key]
      if changedSelection || (!isEditing(field) && draftErrors[field] == nil) {
        setValue(pending?.value ?? saved[field], for: field)
      }
      setFieldError(
        draftErrors[field] ?? saveErrors[key] ?? (pending == nil ? validation?.errors[field] : nil),
        for: field)
    }
    updatePreviewStatus()
  }

  // The core's preview belongs to the last snapshot. Neither typing nor
  // submitting an edit makes the edited command effective.
  private func updatePreviewStatus() {
    guard let selection else { return }
    let saved = LaunchProfileForm(selection)
    let pending = pendingEdits.keys.contains { $0.profile == selection.id }
    let unsaved =
      !draftErrors.isEmpty
      || Field.allCases.contains { field in
        let key = EditKey(profile: selection.id, field: field)
        return !value(for: field).utf8.elementsEqual(
          (pendingEdits[key]?.value ?? saved[field]).utf8)
      }
    let status: String
    if preview.toolTip == nil {
      status = "无法预览 · 请检查预设"
    } else if unsaved {
      status = "上次有效命令 · 当前编辑未保存"
    } else if pending {
      status = "上次有效命令 · 正在保存"
    } else {
      status = "启动命令预览"
    }
    if previewTitle.stringValue != status { previewTitle.stringValue = status }
    previewTitle.textColor =
      unsaved || preview.toolTip == nil
      ? DesignTokens.Semantic.waiting.native : DesignTokens.Text.secondary.native
    preview.setAccessibilityLabel(status)
  }

  private func isEditing(_ field: Field) -> Bool {
    switch field {
    case .name: name.currentEditor() != nil
    case .model: model.currentEditor() != nil
    case .effort: effort.currentEditor() != nil
    case .extraArgs: args.currentEditor() != nil
    case .extraEnv: window.firstResponder === env
    case .optionAsAlt: false
    }
  }

  // All native control events and the offscreen error fixture use this path.
  func commit(_ field: Field, value: String) {
    guard let selection, !selectingRow, !finishing,
      profiles.contains(where: { $0.id == selection.id })
    else { return }
    defer { updatePreviewStatus() }
    let key = EditKey(profile: selection.id, field: field)
    let saved = LaunchProfileForm(selection)
    var candidate = saved
    candidate[field] = value
    guard let validation = candidate.validate(kind: selection.agentKind) else {
      let reason = "无法校验预设。"
      draftErrors[field] = reason
      setFieldError(reason, for: field)
      return
    }
    let reason = validation.errors[field] ?? validation.kindError
    draftErrors[field] = reason
    setFieldError(reason, for: field)
    guard reason == nil else { return }
    // Reverting to the stored value completes the edit without a save callback.
    saveErrors.removeValue(forKey: key)
    let normalized = validation.normalized[field]
    setValue(normalized, for: field)
    guard submit != nil, (pendingEdits[key]?.value ?? saved[field]) != normalized else { return }
    let token = UUID()
    pendingEdits[key] = (token, normalized)
    submitPreset(.updateProfile(selection.id, field, normalized), title: field.title) {
      [weak self] result in
      guard let self, self.pendingEdits[key]?.token == token else { return }
      self.pendingEdits.removeValue(forKey: key)
      defer { if self.selection?.id == key.profile { self.updatePreviewStatus() } }
      if case .failure(let error) = result {
        self.saveErrors[key] = error.message
        if self.selection?.id == key.profile, self.draftErrors[field] == nil {
          self.setFieldError(error.message, for: field)
        }
      } else if let current = self.selection, current.id == key.profile, current.agentKind == "agy",
        field == .effort || field == .model
      {
        // The core can fold the effort into a concrete model ID atomically.
        self.refreshFields(current)
      }
    }
  }

  func fieldError(_ field: Field) -> String? {
    guard let error = errors[field], !error.isHidden else { return nil }
    return error.stringValue
  }

  private func setFieldError(_ reason: String?, for field: Field) {
    errors[field]?.stringValue = reason ?? ""
    errors[field]?.isHidden = reason == nil
  }

  private func setCommandError(_ reason: String?) {
    commandError.stringValue = reason ?? ""
    commandError.isHidden = reason == nil
  }

  func setValue(_ value: String, for field: Field) {
    switch field {
    case .name: if name.stringValue != value { name.stringValue = value }
    case .model: if model.stringValue != value { model.stringValue = value }
    case .effort: if effort.stringValue != value { effort.stringValue = value }
    case .extraArgs: if args.stringValue != value { args.stringValue = value }
    case .extraEnv: if env.string != value { env.string = value }
    case .optionAsAlt:
      alt.selectItem(at: LaunchProfileForm.options.firstIndex { $0.1 == value } ?? 0)
    }
  }

  func value(for field: Field) -> String {
    switch field {
    case .name: name.stringValue
    case .model: model.stringValue
    case .effort: effort.stringValue
    case .extraArgs: args.stringValue
    case .extraEnv: env.string
    case .optionAsAlt:
      LaunchProfileForm.options.indices.contains(alt.indexOfSelectedItem)
        ? LaunchProfileForm.options[alt.indexOfSelectedItem].1 : ""
    }
  }

  private func buildPresetEditor() {
    let content = editor
    let listTitle = Self.label("我的预设", size: 11.5, weight: .semibold)
    listTitle.textColor = DesignTokens.Text.secondary.native
    let listBackground = ThemePane(
      DesignTokens.Surface.card, border: DesignTokens.Stroke.hairline, borderWidth: 0.5)
    listBackground.layer?.cornerRadius = DesignTokens.Radius.settingsCard
    let column = NSTableColumn(identifier: NSUserInterfaceItemIdentifier("preset"))
    column.resizingMask = .autoresizingMask
    table.addTableColumn(column)
    table.columnAutoresizingStyle = .uniformColumnAutoresizingStyle
    table.headerView = nil
    table.rowHeight = 34
    table.style = .plain
    table.intercellSpacing.height = 2
    table.backgroundColor = .clear
    table.dataSource = self
    table.delegate = self
    table.setAccessibilityLabel("启动预设列表")
    let listScroll = NSScrollView()
    listScroll.documentView = table
    listScroll.drawsBackground = false
    listScroll.hasVerticalScroller = true
    listScroll.autohidesScrollers = true

    let add = HoverIconButton(
      symbol: "plus", accessibilityDescription: "新建预设", pointSize: 12, weight: .semibold,
      target: self, action: #selector(showAddMenu(_:)))
    configureListButton(add, label: "新建预设")
    removeButton.target = self
    removeButton.action = #selector(confirmDelete)
    configureListButton(removeButton, label: "删除预设")
    removeButton.isEnabled = false
    let listActions = NSStackView(views: [add, removeButton])
    listActions.spacing = 4

    name.placeholderString = "预设名称"
    model.placeholderString = "选择或输入模型，留空沿用 CLI"
    effort.placeholderString = "默认档位"
    model.numberOfVisibleItems = 8
    effort.numberOfVisibleItems = 8
    args.placeholderString = "例如 --no-daemon"
    env.setAccessibilityLabel(Field.extraEnv.title)
    env.toolTip = "每行一个 KEY=VALUE，⌘↩ 提交"
    env.font = .monospacedSystemFont(ofSize: 12, weight: .regular)
    env.isRichText = false
    env.isAutomaticQuoteSubstitutionEnabled = false
    env.isAutomaticDashSubstitutionEnabled = false
    env.isAutomaticSpellingCorrectionEnabled = false
    env.isContinuousSpellCheckingEnabled = false
    env.drawsBackground = false
    env.textContainerInset = NSSize(width: 6, height: 7)
    env.textContainer?.widthTracksTextView = true
    env.isVerticallyResizable = true
    env.autoresizingMask = [.width]
    env.onEdit = { [weak self] in self?.updatePreviewStatus() }
    env.commit = { [weak self] in
      guard let self else { return }
      self.commit(.extraEnv, value: self.env.string)
    }
    let envScroll = NSScrollView()
    envScroll.documentView = env
    envScroll.drawsBackground = false
    envScroll.borderType = .noBorder
    envScroll.hasVerticalScroller = true
    envScroll.autohidesScrollers = true
    let envField = ThemePane(
      DesignTokens.Surface.field, border: DesignTokens.Stroke.control, borderWidth: 0.75)
    envField.layer?.cornerRadius = DesignTokens.Radius.compact
    envField.layer?.masksToBounds = true
    envScroll.translatesAutoresizingMaskIntoConstraints = false
    envField.addSubview(envScroll)
    NSLayoutConstraint.activate([
      envField.heightAnchor.constraint(equalToConstant: 70),
      envScroll.topAnchor.constraint(equalTo: envField.topAnchor),
      envScroll.bottomAnchor.constraint(equalTo: envField.bottomAnchor),
      envScroll.leadingAnchor.constraint(equalTo: envField.leadingAnchor),
      envScroll.trailingAnchor.constraint(equalTo: envField.trailingAnchor),
    ])

    for control in [name, model, effort, args] {
      control.font = .systemFont(ofSize: 13)
      control.delegate = self
      control.lineBreakMode = .byClipping
      control.usesSingleLineMode = true
      control.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
    }
    for field in [name, args] {
      field.bezelStyle = .roundedBezel
      field.isBezeled = true
    }
    args.font = .monospacedSystemFont(ofSize: 12, weight: .regular)
    alt.addItems(withTitles: LaunchProfileForm.options.map { $0.0 })
    alt.target = self
    alt.action = #selector(changeAlt)
    alt.setAccessibilityLabel(Field.optionAsAlt.title)
    defaultButton.target = self
    defaultButton.action = #selector(setDefault)
    agentImage.imageScaling = .scaleProportionallyUpOrDown
    agentImage.setAccessibilityElement(false)
    agentImage.widthAnchor.constraint(equalToConstant: 22).isActive = true
    agentImage.heightAnchor.constraint(equalToConstant: 22).isActive = true
    agentName.font = .systemFont(ofSize: 17, weight: .semibold)
    let header = NSStackView(views: [agentImage, agentName, NSView(), defaultButton])
    header.distribution = .fill
    header.spacing = 9
    header.heightAnchor.constraint(greaterThanOrEqualToConstant: 27).isActive = true

    let options = NSStackView(views: [alt, NSView()])
    options.distribution = .fill
    form.orientation = .vertical
    form.alignment = .leading
    form.spacing = 12
    form.addArrangedSubview(header)
    header.widthAnchor.constraint(equalTo: form.widthAnchor).isActive = true

    let basic = panel(inset: 14)
    let extra = panel(inset: 14)
    for (field, control) in [
      (Field.name, name), (.model, model), (.effort, effort), (.optionAsAlt, options),
      (.extraArgs, args), (.extraEnv, envField),
    ] as [(Field, NSView)] {
      let section = [.extraArgs, .extraEnv].contains(field) ? extra : basic
      let label = Self.label(field.title, size: 12, weight: .medium)
      let caption = vertical([label], spacing: 0)
      caption.edgeInsets = NSEdgeInsets(
        top: field == .extraEnv ? 7 : 3, left: 0, bottom: 3, right: 0)
      caption.widthAnchor.constraint(equalToConstant: 82).isActive = true
      let error = Self.errorLabel()
      if let textField = control as? NSTextField {
        textField.setAccessibilityLabel(field.title)
        textField.cell?.isScrollable = true
      }
      let column = vertical([control, error], spacing: 4)
      column.setContentHuggingPriority(.defaultLow, for: .horizontal)
      control.widthAnchor.constraint(equalTo: column.widthAnchor).isActive = true
      error.widthAnchor.constraint(equalTo: column.widthAnchor).isActive = true
      error.isHidden = true
      let group = NSStackView(views: [caption, column])
      group.alignment = .top
      group.distribution = .fill
      group.spacing = 8
      section.addArrangedSubview(group)
      let inset = section.edgeInsets
      group.widthAnchor.constraint(
        equalTo: section.widthAnchor, constant: -inset.left - inset.right
      ).isActive = true
      groups[field] = group
      errors[field] = error
    }
    preview.font = .monospacedSystemFont(ofSize: 11, weight: .regular)
    preview.textColor = .secondaryLabelColor
    preview.isSelectable = true
    preview.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
    preview.maximumNumberOfLines = 3
    preview.cell?.truncatesLastVisibleLine = true
    previewTitle.font = .systemFont(ofSize: 11.5, weight: .medium)
    previewTitle.textColor = DesignTokens.Text.secondary.native
    let previewGroup = vertical([previewTitle, preview], spacing: 7)
    form.addArrangedSubview(previewGroup)
    previewGroup.widthAnchor.constraint(equalTo: form.widthAnchor).isActive = true
    preview.widthAnchor.constraint(equalTo: previewGroup.widthAnchor).isActive = true
    form.isHidden = true
    empty.textColor = .secondaryLabelColor
    commandError.font = .systemFont(ofSize: 11)
    commandError.textColor = .systemRed
    commandError.isHidden = true
    let footer = Self.label(
      "预设仅影响新建会话。已有会话和历史记录保留原来的启动参数。", size: 11)
    footer.textColor = .secondaryLabelColor
    let bottom = vertical([commandError, footer], spacing: 6)
    let separator = NSBox()
    separator.boxType = .separator

    for view in [listBackground, form, empty, separator, bottom] {
      view.translatesAutoresizingMaskIntoConstraints = false
      content.addSubview(view)
    }
    for view in [listTitle, listScroll, listActions] {
      view.translatesAutoresizingMaskIntoConstraints = false
      listBackground.addSubview(view)
    }
    NSLayoutConstraint.activate([
      listBackground.leadingAnchor.constraint(equalTo: content.leadingAnchor),
      listBackground.topAnchor.constraint(equalTo: content.topAnchor),
      listBackground.bottomAnchor.constraint(equalTo: separator.topAnchor),
      listBackground.widthAnchor.constraint(equalToConstant: 168),
      listTitle.topAnchor.constraint(equalTo: listBackground.topAnchor, constant: 18),
      listTitle.leadingAnchor.constraint(equalTo: listBackground.leadingAnchor, constant: 15),
      listScroll.topAnchor.constraint(equalTo: listTitle.bottomAnchor, constant: 8),
      listScroll.leadingAnchor.constraint(equalTo: listBackground.leadingAnchor, constant: 8),
      listScroll.trailingAnchor.constraint(equalTo: listBackground.trailingAnchor, constant: -8),
      listScroll.bottomAnchor.constraint(equalTo: listActions.topAnchor, constant: -5),
      listActions.leadingAnchor.constraint(equalTo: listTitle.leadingAnchor, constant: -3),
      listActions.bottomAnchor.constraint(equalTo: listBackground.bottomAnchor, constant: -9),
      form.leadingAnchor.constraint(equalTo: listBackground.trailingAnchor, constant: 16),
      form.trailingAnchor.constraint(equalTo: content.trailingAnchor),
      form.topAnchor.constraint(equalTo: content.topAnchor, constant: 6),
      form.bottomAnchor.constraint(lessThanOrEqualTo: separator.topAnchor, constant: -10),
      empty.leadingAnchor.constraint(equalTo: form.leadingAnchor),
      empty.topAnchor.constraint(equalTo: form.topAnchor, constant: 2),
      separator.leadingAnchor.constraint(equalTo: content.leadingAnchor),
      separator.trailingAnchor.constraint(equalTo: content.trailingAnchor),
      separator.bottomAnchor.constraint(equalTo: bottom.topAnchor, constant: -9),
      bottom.leadingAnchor.constraint(equalTo: content.leadingAnchor, constant: 15),
      bottom.trailingAnchor.constraint(equalTo: content.trailingAnchor, constant: -15),
      bottom.bottomAnchor.constraint(equalTo: content.bottomAnchor, constant: -10),
      commandError.widthAnchor.constraint(equalTo: bottom.widthAnchor),
    ])

    // AppKit includes the SwiftUI category list in the window's key loop.
    if state.page == .profiles { window.initialFirstResponder = table }
  }

  private func configureListButton(_ button: HoverIconButton, label: String) {
    button.toolTip = label
    button.setAccessibilityLabel(label)
    button.widthAnchor.constraint(equalToConstant: 24).isActive = true
    button.heightAnchor.constraint(equalToConstant: 24).isActive = true
  }

  private static func label(
    _ text: String, size: CGFloat, weight: NSFont.Weight = .regular
  ) -> NSTextField {
    let label = NSTextField(labelWithString: text)
    label.font = .systemFont(ofSize: size, weight: weight)
    return label
  }

  private static func errorLabel() -> NSTextField {
    let error = NSTextField(wrappingLabelWithString: "")
    error.font = .systemFont(ofSize: 11)
    error.textColor = .systemRed
    return error
  }

  private func vertical(_ views: [NSView], spacing: CGFloat) -> NSStackView {
    let stack = NSStackView(views: views)
    stack.orientation = .vertical
    stack.alignment = .leading
    stack.spacing = spacing
    return stack
  }

  private func panel(inset: CGFloat) -> NSStackView {
    let panel = vertical([], spacing: 13)
    panel.edgeInsets = NSEdgeInsets(top: inset, left: inset, bottom: inset, right: inset)
    let surface = ThemePane(
      DesignTokens.Surface.card, border: DesignTokens.Stroke.hairline, borderWidth: 0.5)
    surface.frame = panel.bounds
    surface.autoresizingMask = [.width, .height]
    surface.layer?.cornerRadius = DesignTokens.Radius.settingsCard
    panel.addSubview(surface, positioned: .below, relativeTo: nil)
    form.addArrangedSubview(panel)
    panel.widthAnchor.constraint(equalTo: form.widthAnchor).isActive = true
    return panel
  }

  /// Every row in the visible area has its view. The table creates them on a
  /// later main-actor turn after reloadData; offscreen snapshots wait for this.
  var visibleRowsLoaded: Bool {
    let rows = table.rows(in: table.visibleRect)
    return rows.length > 0
      && (rows.location..<rows.location + rows.length).allSatisfy {
        table.view(atColumn: 0, row: $0, makeIfNecessary: false) != nil
      }
  }

  func numberOfRows(in tableView: NSTableView) -> Int { profiles.count }

  func tableView(_ tableView: NSTableView, rowViewForRow row: Int) -> NSTableRowView? {
    PresetTableRow()
  }

  func tableView(
    _ tableView: NSTableView, viewFor tableColumn: NSTableColumn?, row: Int
  ) -> NSView? {
    let profile = profiles[row]
    let icon = NSImageView()
    icon.image = AgentAppearance.menuImage(profile.agentKind)
    icon.imageScaling = .scaleProportionallyUpOrDown
    icon.widthAnchor.constraint(equalToConstant: 18).isActive = true
    icon.setAccessibilityLabel(AgentAppearance.name(profile.agentKind))
    let label = Self.label(profile.displayName, size: 13, weight: .medium)
    label.lineBreakMode = .byTruncatingTail
    label.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
    let line = NSStackView(views: [icon, label, NSView()])
    line.distribution = .fill
    line.spacing = 9
    line.edgeInsets = NSEdgeInsets(top: 0, left: 9, bottom: 0, right: 10)
    if profile.isDefault && profile.hasAlternatives(in: profiles) {
      let check = NSImageView()
      check.image = NSImage(systemSymbolName: "checkmark", accessibilityDescription: "默认预设")
      check.contentTintColor = .secondaryLabelColor
      line.addArrangedSubview(check)
    }
    line.toolTip = profile.name
    return line
  }

  func tableViewSelectionDidChange(_ notification: Notification) {
    guard !selectingRow, profiles.indices.contains(table.selectedRow) else { return }
    select(profiles[table.selectedRow].id)
  }

  func controlTextDidEndEditing(_ notification: Notification) {
    guard let control = notification.object as? NSTextField else { return }
    switch control {
    case name: commit(.name, value: control.stringValue)
    case model: commit(.model, value: control.stringValue)
    case effort: commit(.effort, value: control.stringValue)
    case args: commit(.extraArgs, value: control.stringValue)
    default: break
    }
  }

  func controlTextDidChange(_ notification: Notification) {
    updatePreviewStatus()
  }

  func controlTextDidBeginEditing(_ notification: Notification) {
    guard let control = notification.object as? NSTextField,
      let editor = control.currentEditor() as? NSTextView
    else { return }
    editor.isAutomaticQuoteSubstitutionEnabled = false
    editor.isAutomaticDashSubstitutionEnabled = false
    editor.isAutomaticSpellingCorrectionEnabled = false
  }

  func comboBoxSelectionDidChange(_ notification: Notification) {
    guard !selectingRow, let box = notification.object as? NSComboBox,
      let choice = box.objectValueOfSelectedItem as? String
    else { return }
    commit(box === model ? .model : .effort, value: choice)
  }

  @objc private func changeAlt() {
    guard LaunchProfileForm.options.indices.contains(alt.indexOfSelectedItem) else { return }
    commit(.optionAsAlt, value: LaunchProfileForm.options[alt.indexOfSelectedItem].1)
  }

  @objc private func showAddMenu(_ button: NSButton) {
    guard !adding else { return }
    let menu = NSMenu()
    for kind in AgentAppearance.kinds {
      let item = NSMenuItem(
        title: AgentAppearance.name(kind), action: #selector(addProfile(_:)), keyEquivalent: "")
      item.image = AgentAppearance.menuImage(kind)
      item.representedObject = kind
      item.target = self
      menu.addItem(item)
    }
    menu.popUp(
      positioning: nil, at: NSPoint(x: button.bounds.minX, y: button.bounds.maxY), in: button)
  }

  @objc private func addProfile(_ item: NSMenuItem) {
    guard submit != nil, let kind = item.representedObject as? String, !adding, !finishing else {
      return
    }
    window.makeFirstResponder(nil)
    setCommandError(nil)
    adding = true
    submitPreset(.addProfile(kind), title: "新建预设") { [weak self] result in
      guard let self else { return }
      self.adding = false
      guard self.window.isVisible, self.state.page == .profiles, !self.finishing else { return }
      switch result {
      case .success(.profile(let id)): self.select(id, focusName: true)
      case .failure(let error): self.setCommandError(error.message)
      default: break
      }
    }
  }

  @objc private func confirmDelete() {
    guard let selection, submit != nil, !finishing, window.attachedSheet == nil else { return }
    window.makeFirstResponder(nil)
    let alert = NSAlert()
    alert.alertStyle = .warning
    alert.messageText = window.instance.title("删除预设「\(selection.name)」？")
    alert.informativeText = "已有会话不受影响。"
    alert.addButton(withTitle: "取消")
    alert.addButton(withTitle: "删除").hasDestructiveAction = true
    alert.beginSheetModal(for: window) { [weak self] response in
      guard response == .alertSecondButtonReturn else { return }
      self?.setCommandError(nil)
      self?.submitPreset(.removeProfile(selection.id), title: "删除预设") { [weak self] result in
        if case .failure(let error) = result { self?.setCommandError(error.message) }
      }
    }
  }

  @objc private func setDefault() {
    guard let selection, submit != nil, !selection.isDefault, !finishing else { return }
    setCommandError(nil)
    submitPreset(.setDefaultProfile(selection.id), title: "默认预设") { [weak self] result in
      if case .failure(let error) = result { self?.setCommandError(error.message) }
    }
  }
}

@MainActor
private final class PresetTableRow: NSTableRowView {
  override func drawSelection(in dirtyRect: NSRect) {
    let rect = bounds.insetBy(dx: 1, dy: 1)
    let path = NSBezierPath(
      roundedRect: rect, xRadius: DesignTokens.Radius.compact, yRadius: DesignTokens.Radius.compact)
    DesignTokens.Fill.rowSelected.native.setFill()
    path.fill()
    DesignTokens.Stroke.selectedRim.native.setStroke()
    path.lineWidth = 0.5
    path.stroke()
    let bar = NSRect(
      x: rect.minX + 1.5, y: rect.midY - 8, width: 2.5, height: 16)
    DesignTokens.Semantic.accent.native.setFill()
    NSBezierPath(roundedRect: bar, xRadius: 1.25, yRadius: 1.25).fill()
  }
}

@MainActor
private final class ProfileEnvironmentTextView: NSTextView {
  var commit: (() -> Void)?
  var onEdit: (() -> Void)?

  override func didChangeText() {
    super.didChangeText()
    onEdit?()
  }

  override func resignFirstResponder() -> Bool {
    guard super.resignFirstResponder() else { return false }
    commit?()
    return true
  }

  override func insertTab(_ sender: Any?) { window?.selectNextKeyView(sender) }
  override func insertBacktab(_ sender: Any?) { window?.selectPreviousKeyView(sender) }

  override func performKeyEquivalent(with event: NSEvent) -> Bool {
    if event.modifierFlags.intersection([.command, .control, .shift, .option]) == .command,
      event.charactersIgnoringModifiers == "\r"
    {
      commit?()
      return true
    }
    return super.performKeyEquivalent(with: event)
  }
}
