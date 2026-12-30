import AppKit
import SwiftUI

@MainActor
final class ProfileSettingsWindow: NSObject, NSWindowDelegate, NSComboBoxDelegate {
  typealias Field = LaunchProfileForm.Field
  typealias Submit = (WorkspaceRuntime.Command, WorkspaceRuntime.Completion?) -> Void

  private struct EditKey: Hashable {
    let profile: Int64
    let field: Field
  }

  let window: WorkspaceWindow
  private let submit: Submit?
  private let picker = NSPopUpButton()
  private let advanced = NSButton(title: "高级选项", target: nil, action: nil)
  private let additional = NSStackView()
  private var expanded = false
  private let name = NSTextField()
  private let model = NSComboBox()
  private let defaultIndicator = NSTextField(labelWithString: "默认")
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
  private let fields = NSScrollView()
  private let previewArea = NSStackView()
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
  private var selectingProfile = false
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
      contentRect: NSRect(x: 0, y: 0, width: 866, height: 598),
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
    window.handlePopoverKey = { [weak window, weak state] event in
      guard let window, event.keyCode == 53,
        event.modifierFlags.intersection([.command, .control, .option, .shift]).isEmpty,
        !(window.firstResponder is NSTextView), window.attachedSheet == nil
      else { return false }
      if !event.isARepeat {
        state?.main?.window.holdPopoverKey(event.keyCode)
        window.performClose(nil)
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
    window.setContentSize(NSSize(width: 866, height: 598))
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
    picker.removeAllItems()
    let names = Dictionary(grouping: ordered, by: \.displayName)
    for (index, profile) in ordered.enumerated() {
      let suffix = names[profile.displayName]?.count == 1 ? "" : " · \(index + 1)"
      let item = NSMenuItem(title: profile.displayName + suffix, action: nil, keyEquivalent: "")
      item.image = AgentAppearance.menuImage(profile.agentKind)
      item.representedObject = profile.id
      item.toolTip = profile.spokenName
      item.setAccessibilityLabel(profile.spokenName + suffix)
      picker.menu?.addItem(item)
    }
    select(ordered.first { $0.id == selection?.id }?.id ?? ordered.first?.id)
  }

  func select(_ id: Int64?, focusName: Bool = false) {
    let profile = profiles.first { $0.id == id }
    let changed = selection?.id != profile?.id
    if changed, state.page == .profiles, window.firstResponder !== picker {
      window.makeFirstResponder(nil)
    }
    defer { selectingProfile = false }
    selectingProfile = true
    selection = profile
    picker.selectItem(at: profiles.firstIndex { $0.id == id } ?? -1)
    picker.isEnabled = profile != nil
    picker.toolTip = profile?.spokenName
    defaultIndicator.isHidden = profile?.isDefault != true
    defaultButton.isHidden = profile == nil
    defaultButton.title = profile?.isDefault == true ? "用预设新建" : "设为默认"
    defaultButton.toolTip = profile?.isDefault == true ? "回到工作台，选择目录并确认启动" : "设为此工具的默认预设"
    removeButton.isEnabled = profile != nil
    form.isHidden = profile == nil
    previewArea.isHidden = profile == nil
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
      updateAdvanced(false)
      fields.contentView.scroll(to: .zero)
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
    defaultButton.isEnabled =
      !pending && !unsaved && preview.toolTip != nil
      && !Field.allCases.contains(where: { fieldError($0) != nil })
    defaultButton.contentTintColor =
      defaultButton.isEnabled
      ? DesignTokens.Text.accent.native : DesignTokens.Text.tertiary.native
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
    guard let selection, !selectingProfile, !finishing,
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
    errors[field]?.setAccessibilityLabel(reason.map { "\(field.title)，\($0)" })
    if reason != nil, [.extraArgs, .extraEnv, .optionAsAlt].contains(field) {
      if !expanded { updateAdvanced(true) }
      if let group = groups[field], state.page == .profiles,
        !Field.allCases.contains(where: { $0 != field && isEditing($0) })
      {
        editor.layoutSubtreeIfNeeded()
        group.scrollToVisible(group.bounds)
      }
    }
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
    picker.isEnabled = false
    picker.target = self
    picker.action = #selector(chooseProfile)
    picker.setAccessibilityLabel("启动预设列表")
    picker.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
    picker.widthAnchor.constraint(lessThanOrEqualToConstant: 240).isActive = true
    defaultIndicator.font = .systemFont(ofSize: 11.5, weight: .medium)
    defaultIndicator.textColor = DesignTokens.Text.secondary.native
    defaultIndicator.setAccessibilityLabel("此工具的默认预设")
    defaultIndicator.isHidden = true
    let add = HoverIconButton(
      symbol: "plus", accessibilityDescription: "新建预设", pointSize: 12, weight: .semibold,
      target: self, action: #selector(showAddMenu(_:)))
    configureListButton(add, label: "新建预设")
    removeButton.target = self
    removeButton.action = #selector(confirmDelete)
    configureListButton(removeButton, label: "删除预设")
    removeButton.isEnabled = false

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
      control.textColor = DesignTokens.Text.primary.native
      control.backgroundColor = DesignTokens.Surface.field.native
      control.lineBreakMode = .byClipping
      control.usesSingleLineMode = true
      control.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
    }
    args.bezelStyle = .roundedBezel
    name.isBezeled = false
    name.isBordered = false
    name.drawsBackground = false
    name.alignment = .right
    args.font = .monospacedSystemFont(ofSize: 12, weight: .regular)
    alt.addItems(withTitles: LaunchProfileForm.options.map { $0.0 })
    alt.target = self
    alt.action = #selector(changeAlt)
    alt.setAccessibilityLabel(Field.optionAsAlt.title)
    defaultButton.target = self
    defaultButton.action = #selector(presetAction)
    defaultButton.isBordered = false
    defaultButton.contentTintColor = DesignTokens.Text.accent.native
    defaultButton.font = .systemFont(ofSize: 12, weight: .semibold)
    defaultButton.heightAnchor.constraint(greaterThanOrEqualToConstant: 26).isActive = true
    defaultButton.isHidden = true
    let header = NSStackView(views: [
      picker, defaultIndicator, NSView(), add, removeButton, defaultButton,
    ])
    header.spacing = 8
    header.setCustomSpacing(16, after: removeButton)
    header.heightAnchor.constraint(equalToConstant: 30).isActive = true

    form.orientation = .vertical
    form.alignment = .leading
    form.spacing = 14
    let basic = NSStackView()
    configureSection(basic)
    advanced.target = self
    advanced.action = #selector(toggleAdvanced)
    advanced.isBordered = false
    advanced.setAccessibilityLabel("高级选项")
    advanced.imagePosition = .imageLeading
    advanced.alignment = .left
    advanced.widthAnchor.constraint(equalToConstant: 90).isActive = true
    advanced.font = .systemFont(ofSize: 12, weight: .medium)
    advanced.heightAnchor.constraint(greaterThanOrEqualToConstant: 25).isActive = true
    form.addArrangedSubview(advanced)
    configureSection(additional)
    updateAdvanced(false)

    for (field, control) in [
      (Field.name, name), (.model, model), (.effort, effort), (.optionAsAlt, alt),
      (.extraArgs, args), (.extraEnv, envField),
    ] as [(Field, NSView)] {
      let compact = field == .model || field == .effort || field == .optionAsAlt
      let section = [.optionAsAlt, .extraArgs, .extraEnv].contains(field) ? additional : basic
      let label = Self.label(field.title, size: 13)
      label.textColor = DesignTokens.Text.primary.native
      let error = Self.errorLabel()
      if let textField = control as? NSTextField {
        textField.setAccessibilityLabel(field.title)
        textField.cell?.isScrollable = true
      }
      let column = vertical([control, error], spacing: 4)
      column.edgeInsets = .init(top: 8, left: 0, bottom: 8, right: 0)
      control.widthAnchor.constraint(equalTo: column.widthAnchor).isActive = true
      error.widthAnchor.constraint(equalTo: column.widthAnchor).isActive = true
      error.isHidden = true
      let group = NSStackView(views: [label, NSView(), column])
      group.alignment = .centerY
      group.spacing = 8
      section.addArrangedSubview(group)
      group.heightAnchor.constraint(greaterThanOrEqualToConstant: 50).isActive = true
      group.widthAnchor.constraint(equalTo: section.widthAnchor, constant: -30).isActive = true
      if compact {
        column.widthAnchor.constraint(equalToConstant: 229).isActive = true
      } else {
        column.widthAnchor.constraint(equalTo: group.widthAnchor, constant: -118).isActive = true
      }
      if field != .name && field != .optionAsAlt {
        let rule = ThemePane(DesignTokens.Stroke.hairline)
        rule.translatesAutoresizingMaskIntoConstraints = false
        group.addSubview(rule, positioned: .below, relativeTo: nil)
        NSLayoutConstraint.activate([
          rule.heightAnchor.constraint(equalToConstant: 1),
          rule.topAnchor.constraint(equalTo: group.topAnchor),
          rule.leadingAnchor.constraint(equalTo: group.leadingAnchor),
          rule.trailingAnchor.constraint(equalTo: group.trailingAnchor),
        ])
      }
      groups[field] = group
      errors[field] = error
    }
    preview.font = .monospacedSystemFont(ofSize: 12, weight: .regular)
    preview.textColor = DesignTokens.Text.primary.native
    preview.isSelectable = true
    preview.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
    preview.maximumNumberOfLines = 3
    preview.cell?.truncatesLastVisibleLine = true
    previewTitle.font = .systemFont(ofSize: 11.5, weight: .medium)
    previewTitle.textColor = DesignTokens.Text.secondary.native
    let command = vertical([preview], spacing: 0)
    command.edgeInsets = .init(top: 11, left: 11, bottom: 11, right: 11)
    addSurface(to: command, radius: 8)
    let footer = NSTextField(wrappingLabelWithString: "仅影响新建会话。已有会话和历史记录保留原来的启动参数。")
    footer.font = .systemFont(ofSize: 11.5)
    footer.textColor = DesignTokens.Text.secondary.native
    previewArea.orientation = .vertical
    previewArea.spacing = 9
    previewArea.alignment = .leading
    for view in [previewTitle, command, footer] { previewArea.addArrangedSubview(view) }
    command.widthAnchor.constraint(equalTo: previewArea.widthAnchor).isActive = true
    preview.widthAnchor.constraint(equalTo: command.widthAnchor, constant: -22).isActive = true
    footer.widthAnchor.constraint(equalTo: previewArea.widthAnchor).isActive = true
    previewArea.isHidden = true
    form.isHidden = true
    empty.textColor = DesignTokens.Text.secondary.native
    commandError.font = .systemFont(ofSize: 11.5)
    commandError.textColor = DesignTokens.Semantic.error.native
    commandError.isHidden = true

    fields.drawsBackground = false
    fields.hasVerticalScroller = true
    fields.autohidesScrollers = true
    let controls = vertical([header, commandError], spacing: 8)
    let content = vertical([form, empty], spacing: 0)
    let document = PresetDocument()
    fields.documentView = document
    document.translatesAutoresizingMaskIntoConstraints = false
    content.translatesAutoresizingMaskIntoConstraints = false
    document.addSubview(content)
    for view in [controls, fields, previewArea] {
      view.translatesAutoresizingMaskIntoConstraints = false
      editor.addSubview(view)
    }
    // Keep the last valid command in view even with several errors. Only
    // the form scrolls; a short form leaves the preview just below it.
    let clip = fields.contentView
    let natural = fields.heightAnchor.constraint(equalTo: document.heightAnchor)
    natural.priority = .init(240)
    NSLayoutConstraint.activate([
      fields.leadingAnchor.constraint(equalTo: editor.leadingAnchor),
      fields.trailingAnchor.constraint(equalTo: editor.trailingAnchor),
      controls.leadingAnchor.constraint(equalTo: editor.leadingAnchor),
      controls.trailingAnchor.constraint(equalTo: editor.trailingAnchor),
      controls.topAnchor.constraint(equalTo: editor.topAnchor),
      fields.topAnchor.constraint(equalTo: controls.bottomAnchor, constant: 16),
      natural,
      previewArea.leadingAnchor.constraint(equalTo: editor.leadingAnchor),
      previewArea.trailingAnchor.constraint(equalTo: editor.trailingAnchor),
      previewArea.topAnchor.constraint(equalTo: fields.bottomAnchor, constant: 14),
      previewArea.bottomAnchor.constraint(lessThanOrEqualTo: editor.bottomAnchor),
      document.widthAnchor.constraint(equalTo: clip.widthAnchor),
      document.topAnchor.constraint(equalTo: clip.topAnchor),
      document.leadingAnchor.constraint(equalTo: clip.leadingAnchor),
      content.leadingAnchor.constraint(equalTo: document.leadingAnchor),
      content.trailingAnchor.constraint(equalTo: document.trailingAnchor),
      content.topAnchor.constraint(equalTo: document.topAnchor),
      content.bottomAnchor.constraint(equalTo: document.bottomAnchor, constant: -8),
      header.widthAnchor.constraint(equalTo: controls.widthAnchor),
      form.widthAnchor.constraint(equalTo: content.widthAnchor),
      commandError.widthAnchor.constraint(equalTo: controls.widthAnchor),
    ])
    if state.page == .profiles { window.initialFirstResponder = picker }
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
    error.textColor = DesignTokens.Semantic.error.native
    return error
  }

  private func vertical(_ views: [NSView], spacing: CGFloat) -> NSStackView {
    let stack = NSStackView(views: views)
    stack.orientation = .vertical
    stack.alignment = .leading
    stack.spacing = spacing
    return stack
  }

  private func addSurface(to stack: NSStackView, radius: CGFloat) {
    let surface = ThemePane(DesignTokens.Surface.settingsGroup)
    surface.frame = stack.bounds
    surface.autoresizingMask = [.width, .height]
    surface.layer?.cornerRadius = radius
    stack.addSubview(surface, positioned: .below, relativeTo: nil)
  }

  private func configureSection(_ section: NSStackView) {
    section.orientation = .vertical
    section.alignment = .leading
    section.spacing = 0
    section.edgeInsets = .init(top: 0, left: 15, bottom: 0, right: 15)
    addSurface(to: section, radius: DesignTokens.Radius.settingsCard)
    form.addArrangedSubview(section)
    section.widthAnchor.constraint(equalTo: form.widthAnchor).isActive = true
  }

  private func updateAdvanced(_ visible: Bool) {
    expanded = visible
    additional.isHidden = !visible
    advanced.image = NSImage(
      systemSymbolName: visible ? "chevron.down" : "chevron.right", accessibilityDescription: nil)
    advanced.setAccessibilityValue(visible ? "已展开" : "已收起")
    window.recalculateKeyViewLoop()
  }

  @objc private func toggleAdvanced() {
    if expanded {
      guard window.makeFirstResponder(advanced) else { return }
      if [.extraArgs, .extraEnv, .optionAsAlt].contains(where: { fieldError($0) != nil }) {
        return
      }
    }
    updateAdvanced(!expanded)
  }

  @objc private func chooseProfile() {
    guard !selectingProfile, let id = picker.selectedItem?.representedObject as? Int64,
      profiles.contains(where: { $0.id == id })
    else { return }
    select(id)
  }

  @objc private func presetAction() {
    guard !finishing, window.attachedSheet == nil, let profile = selection,
      window.makeFirstResponder(nil), selection == profile, defaultButton.isEnabled
    else { return }
    if !profile.isDefault {
      setDefault()
      return
    }
    // Switch to the existing launcher. Only an explicit confirmation there
    // can submit a session, after checking the project and launch permissions.
    guard let main = state.main, main.canOpenDirectoryPanel,
      main.snapshotValue?.profiles.contains(profile) == true
    else {
      setCommandError("预设或工作区已变化，请重新选择。")
      return
    }
    window.performClose(nil)
    if !main.window.isKeyWindow { main.window.makeKeyAndOrderFront(nil) }
    main.showProfiles(for: main.currentProject?.id, preferred: profile)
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
    guard !selectingProfile, let box = notification.object as? NSComboBox,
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
private final class PresetDocument: NSView {
  override var isFlipped: Bool { true }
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
