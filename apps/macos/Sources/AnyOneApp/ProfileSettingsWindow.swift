import AppKit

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
  private let defaultButton = NSButton(title: "设为默认", target: nil, action: nil)
  private let removeButton = NSButton()
  private let autoOpen = NSSwitch()
  private let alertSwitch = NSSwitch()
  var onSubcallsChanged: ((SubcallPreferences) -> Void)?
  var subcallPreferences = SubcallPreferences() {
    didSet {
      autoOpen.state = subcallPreferences.autoOpen ? .on : .off
      alertSwitch.state = subcallPreferences.alerts ? .on : .off
    }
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

  init(instance: WorkspaceInstance = .standard, submit: Submit? = nil) {
    self.submit = submit
    window = WorkspaceWindow(
      contentRect: NSRect(x: 0, y: 0, width: 720, height: 532),
      styleMask: [.titled, .closable], backing: .buffered, defer: false)
    super.init()
    window.instance = instance
    window.title = instance.title("设置")
    window.appearance = NSAppearance(named: .darkAqua)
    window.isReleasedWhenClosed = false
    window.delegate = self
    window.handleShortcut = { [weak window] action in
      guard action == .close, let window, window.attachedSheet == nil else { return false }
      window.performClose(nil)
      return true
    }
    buildContent()
    // Resolve the reduced list height before scrolling to the first preset.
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
    if changed, window.firstResponder !== table { window.makeFirstResponder(nil) }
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
    configureTabOrder()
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
    preview.stringValue = validation?.preview ?? "—"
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

  private func buildContent() {
    guard let content = window.contentView else { return }
    content.wantsLayer = true
    content.layer?.backgroundColor =
      NSColor(srgbRed: 0.12, green: 0.13, blue: 0.17, alpha: 1)
      .cgColor

    let listTitle = Self.label(window.instance.title("启动预设"), size: 13, weight: .semibold)
    if window.instance.marker != nil { listTitle.textColor = .systemOrange }
    let listBackground = NSView()
    listBackground.wantsLayer = true
    listBackground.layer?.backgroundColor =
      NSColor(srgbRed: 0.098, green: 0.103, blue: 0.14, alpha: 1)
      .cgColor
    let column = NSTableColumn(identifier: NSUserInterfaceItemIdentifier("preset"))
    column.resizingMask = .autoresizingMask
    table.addTableColumn(column)
    table.columnAutoresizingStyle = .uniformColumnAutoresizingStyle
    table.headerView = nil
    table.rowHeight = 36
    table.style = .plain
    table.intercellSpacing.height = 3
    table.backgroundColor = .clear
    table.dataSource = self
    table.delegate = self
    table.setAccessibilityLabel("启动预设列表")
    let listScroll = NSScrollView()
    listScroll.documentView = table
    listScroll.drawsBackground = false
    listScroll.hasVerticalScroller = true

    let add = NSButton()
    configureListButton(add, "plus", label: "新建预设", action: #selector(showAddMenu(_:)))
    configureListButton(removeButton, "minus", label: "删除预设", action: #selector(confirmDelete))
    removeButton.isEnabled = false
    let listActions = NSStackView(views: [add, removeButton])
    listActions.spacing = 3

    let subcallDivider = NSBox()
    subcallDivider.boxType = .separator
    let subcallTitle = Self.label("子调用", size: 11, weight: .semibold)
    subcallTitle.textColor = .secondaryLabelColor
    let detailsRow = switchRow(autoOpen, "自动显示详情", help: "前台会话出现新调用时，显示时间线或日志。输入、选取文本或回看历史时不打断。")
    let alertsRow = switchRow(alertSwitch, "后台告警通知", help: "仅在应用位于后台时提醒，不附带任务或日志正文。")
    let subcalls = vertical([subcallTitle, detailsRow, alertsRow], spacing: 7)
    subcalls.setHuggingPriority(.required, for: .vertical)
    for row in [detailsRow, alertsRow] {
      row.widthAnchor.constraint(equalTo: subcalls.widthAnchor).isActive = true
    }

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
    env.commit = { [weak self] in
      guard let self else { return }
      self.commit(.extraEnv, value: self.env.string)
    }
    let envScroll = NSScrollView()
    envScroll.documentView = env
    envScroll.drawsBackground = true
    envScroll.backgroundColor = NSColor(srgbRed: 0.195, green: 0.203, blue: 0.245, alpha: 1)
    envScroll.borderType = .noBorder
    envScroll.wantsLayer = true
    envScroll.layer?.borderColor = NSColor.white.withAlphaComponent(0.09).cgColor
    envScroll.layer?.borderWidth = 1
    envScroll.layer?.cornerRadius = 7
    envScroll.layer?.masksToBounds = true
    envScroll.hasVerticalScroller = true
    envScroll.heightAnchor.constraint(equalToConstant: 70).isActive = true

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
    form.spacing = 16
    form.addArrangedSubview(header)
    header.widthAnchor.constraint(equalTo: form.widthAnchor).isActive = true

    let basic = panel(inset: 14)
    let extra = panel(inset: 14)
    for (field, control) in [
      (Field.name, name), (.model, model), (.effort, effort), (.optionAsAlt, options),
      (.extraArgs, args), (.extraEnv, envScroll),
    ] as [(Field, NSView)] {
      let section = [.extraArgs, .extraEnv].contains(field) ? extra : basic
      let label = Self.label(field.title, size: 12, weight: .medium)
      let caption = vertical([label], spacing: 0)
      caption.edgeInsets = NSEdgeInsets(
        top: field == .extraEnv ? 7 : 3, left: 0, bottom: 3, right: 0)
      caption.widthAnchor.constraint(equalToConstant: 98).isActive = true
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
    preview.setAccessibilityLabel("将运行")
    let caption = Self.label("将运行", size: 11, weight: .medium)
    caption.textColor = .secondaryLabelColor
    let previewGroup = vertical([caption, preview], spacing: 7)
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
    for view in [listTitle, listScroll, listActions, subcallDivider, subcalls] {
      view.translatesAutoresizingMaskIntoConstraints = false
      listBackground.addSubview(view)
    }
    NSLayoutConstraint.activate([
      listBackground.leadingAnchor.constraint(equalTo: content.leadingAnchor),
      listBackground.topAnchor.constraint(equalTo: content.topAnchor),
      listBackground.bottomAnchor.constraint(equalTo: separator.topAnchor),
      listBackground.widthAnchor.constraint(equalToConstant: 194),
      listTitle.topAnchor.constraint(equalTo: listBackground.topAnchor, constant: 18),
      listTitle.leadingAnchor.constraint(equalTo: listBackground.leadingAnchor, constant: 15),
      listScroll.topAnchor.constraint(equalTo: listTitle.bottomAnchor, constant: 8),
      listScroll.leadingAnchor.constraint(equalTo: listBackground.leadingAnchor, constant: 8),
      listScroll.trailingAnchor.constraint(equalTo: listBackground.trailingAnchor, constant: -8),
      listScroll.bottomAnchor.constraint(equalTo: listActions.topAnchor, constant: -5),
      listActions.leadingAnchor.constraint(equalTo: listTitle.leadingAnchor, constant: -3),
      listActions.bottomAnchor.constraint(equalTo: subcallDivider.topAnchor, constant: -9),
      subcallDivider.leadingAnchor.constraint(equalTo: listTitle.leadingAnchor),
      subcallDivider.trailingAnchor.constraint(equalTo: subcalls.trailingAnchor),
      subcallDivider.heightAnchor.constraint(equalToConstant: 1),
      subcalls.topAnchor.constraint(equalTo: subcallDivider.bottomAnchor, constant: 12),
      subcalls.leadingAnchor.constraint(equalTo: listTitle.leadingAnchor),
      subcalls.trailingAnchor.constraint(equalTo: listBackground.trailingAnchor, constant: -15),
      subcalls.bottomAnchor.constraint(equalTo: listBackground.bottomAnchor, constant: -15),
      form.leadingAnchor.constraint(equalTo: listBackground.trailingAnchor, constant: 22),
      form.trailingAnchor.constraint(equalTo: content.trailingAnchor, constant: -22),
      form.topAnchor.constraint(equalTo: content.topAnchor, constant: 17),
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

    // The native field editor and the multiline editor share the same key loop.
    window.initialFirstResponder = table
    table.nextKeyView = add
    add.nextKeyView = removeButton
    configureTabOrder()
  }

  private func configureTabOrder() {
    let candidates: [(Field, NSView)] = [
      (.name, name), (.model, model), (.effort, effort), (.optionAsAlt, alt),
      (.extraArgs, args), (.extraEnv, env),
    ]
    let fields = candidates.filter { groups[$0.0]?.isHidden == false }.map(\.1)
    let loop: [NSView] =
      [removeButton, autoOpen, alertSwitch] + (defaultButton.isHidden ? [] : [defaultButton])
      + fields + [table]
    for (from, to) in zip(loop, loop.dropFirst()) { from.nextKeyView = to }
  }

  private func switchRow(_ control: NSSwitch, _ title: String, help: String) -> NSStackView {
    control.controlSize = .small
    control.target = self
    control.action = #selector(changeSubcalls)
    control.setAccessibilityLabel("子调用" + title)
    control.toolTip = help
    let row = NSStackView()
    row.alignment = .centerY
    row.addView(Self.label(title, size: 12), in: .leading)
    row.addView(control, in: .trailing)
    row.toolTip = help
    return row
  }

  @objc private func changeSubcalls() {
    subcallPreferences = SubcallPreferences(
      autoOpen: autoOpen.state == .on, alerts: alertSwitch.state == .on)
    onSubcallsChanged?(subcallPreferences)
  }

  private func configureListButton(
    _ button: NSButton, _ symbol: String, label: String, action: Selector
  ) {
    button.image = NSImage(systemSymbolName: symbol, accessibilityDescription: label)
    button.imagePosition = .imageOnly
    button.isBordered = false
    button.target = self
    button.action = action
    button.toolTip = label
    button.setAccessibilityLabel(label)
    button.widthAnchor.constraint(equalToConstant: 25).isActive = true
    button.heightAnchor.constraint(equalToConstant: 23).isActive = true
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
    panel.wantsLayer = true
    panel.layer?.cornerRadius = 11
    panel.layer?.backgroundColor = NSColor.white.withAlphaComponent(0.04).cgColor
    panel.layer?.borderWidth = 1
    panel.layer?.borderColor = NSColor.white.withAlphaComponent(0.06).cgColor
    form.addArrangedSubview(panel)
    panel.widthAnchor.constraint(equalTo: form.widthAnchor).isActive = true
    return panel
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
      guard self.window.isVisible, !self.finishing else { return }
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
    NSColor(srgbRed: 0.19, green: 0.22, blue: 0.29, alpha: 1).setFill()
    NSBezierPath(roundedRect: bounds.insetBy(dx: 1, dy: 1), xRadius: 8, yRadius: 8).fill()
  }
}

@MainActor
private final class ProfileEnvironmentTextView: NSTextView {
  var commit: (() -> Void)?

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
