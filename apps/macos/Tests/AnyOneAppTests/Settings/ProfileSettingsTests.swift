import AppKit
import CAnyoneCore
import Testing

@testable import AnyOneApp

struct ProfileSettingsTests {
  @Test @MainActor func settingsListUsesActualPresetRowsAndBothPickersKeepCustomValues() throws {
    _ = NSApplication.shared
    var commands: [WorkspaceRuntime.Command] = []
    let settings = ProfileSettingsWindow { command, _ in commands.append(command) }
    let root = try #require(settings.window.contentView)
    let codex = profile(id: 2)
    let shell = WorkspaceSnapshot.Profile(
      id: 5, agentKind: "shell", name: "终端", model: nil, effort: nil,
      optionAsAlt: AnyoneAltBoth.rawValue, isDefault: true)
    settings.receive([codex, shell])
    settings.select(codex.id)
    root.layoutSubtreeIfNeeded()
    let picker = try #require(control(NSPopUpButton.self, labeled: "启动预设列表", in: root))
    #expect(picker.numberOfItems == 2 && picker.isEnabled && !picker.visibleRect.isEmpty)
    #expect(picker.itemArray.map(\.title) == [codex.displayName, shell.displayName])
    #expect(picker.selectedItem?.representedObject as? Int64 == codex.id)
    let model = try #require(control(NSComboBox.self, labeled: "模型", in: root))
    let effort = try #require(control(NSComboBox.self, labeled: "思考档位", in: root))
    #expect(model.isEditable && effort.isEditable)
    #expect(model.frame.width > 200 && effort.frame.width > 200)
    #expect((model.objectValues as? [String])?.contains("gpt-6.2-sol") == true)
    #expect((effort.objectValues as? [String])?.contains("xhigh") == true)
    model.selectItem(withObjectValue: "gpt-6.2-sol")
    effort.selectItem(withObjectValue: "xhigh")
    #expect(commands.count == 2)
    guard case .updateProfile(2, .model, "gpt-6.2-sol")? = commands.first,
      case .updateProfile(2, .effort, "xhigh")? = commands.last
    else {
      Issue.record("模型和思考档位应独立提交")
      return
    }
    settings.select(shell.id)
    #expect(picker.indexOfSelectedItem == 1)
    #expect(picker.selectedItem?.representedObject as? Int64 == shell.id)
    settings.select(codex.id)
    settings.commit(.model, value: "custom:model")
    #expect(settings.value(for: .model) == "custom:model")
  }

  @Test @MainActor func duplicatePresetNamesKeepTheirIDsAndCurrentValues() throws {
    _ = NSApplication.shared
    let settings = ProfileSettingsWindow(instance: .isolated(32))
    defer { settings.window.close() }
    let first = profile(id: 1, name: "日常")
    let second = profile(id: 2, name: "日常", model: "manual")
    settings.receive([second, first])
    let root = try #require(settings.window.contentView)
    root.layoutSubtreeIfNeeded()
    let picker = try #require(control(NSPopUpButton.self, labeled: "启动预设列表", in: root))
    #expect(picker.numberOfItems == 2)
    #expect(Set(picker.itemArray.map(\.title)).count == 2)
    picker.selectItem(at: 1)
    try #require(picker.sendAction(picker.action, to: picker.target))
    #expect(settings.value(for: .model) == "manual")
    #expect(picker.selectedItem?.representedObject as? Int64 == second.id)
    settings.receive([first])
    #expect(picker.numberOfItems == 1 && settings.value(for: .model).isEmpty)
    settings.receive([])
    #expect(picker.numberOfItems == 0 && !picker.isEnabled)
    #expect(control(NSButton.self, labeled: "新建预设", in: root)?.isEnabled == true)
  }

  @Test @MainActor func narrowPresetEditorKeepsErrorsAndLastCommandVisible() throws {
    _ = NSApplication.shared
    let settings = ProfileSettingsWindow(instance: .isolated(33))
    defer { settings.window.close() }
    let window = settings.window
    window.setContentSize(window.contentMinSize)
    settings.receive([profile(id: 1)])
    let root = try #require(window.contentView)
    root.layoutSubtreeIfNeeded()
    let picker = try #require(control(NSPopUpButton.self, labeled: "启动预设列表", in: root))
    let anchor = picker.convert(picker.bounds, to: root)
    settings.setValue("--bad '", for: .extraArgs)
    settings.commit(.extraArgs, value: "--bad '")
    settings.setValue("invalid", for: .extraEnv)
    settings.commit(.extraEnv, value: "invalid")
    root.layoutSubtreeIfNeeded()
    let message = try #require(control(NSTextField.self, labeled: "上次有效命令 · 当前编辑未保存", in: root))
    let command = try #require(control(NSButton.self, labeled: "用预设新建", in: root))
    let env = try #require(control(NSTextView.self, labeled: "环境变量", in: root))
    #expect(picker.convert(picker.bounds, to: root) == anchor && !picker.visibleRect.isEmpty)
    #expect(!command.isEnabled && !env.visibleRect.isEmpty)
    #expect(root.bounds.contains(message.convert(message.bounds, to: root)))
    #expect(settings.fieldError(.extraEnv) != nil && settings.fieldError(.extraArgs) != nil)
    settings.commit(.extraArgs, value: "")
    settings.commit(.extraEnv, value: "")
    #expect(command.isEnabled && message.accessibilityLabel() == "启动命令预览")
  }

  @Test @MainActor func usingASavedPresetOnlyOpensTheExactLauncherChoice() async throws {
    _ = NSApplication.shared
    let native = VisibleWorkspaceWindow(
      contentRect: .init(x: 0, y: 0, width: 900, height: 600), styleMask: .titled,
      backing: .buffered, defer: false)
    try await withWorkspaceWindow(withDaemon: false, nativeWindow: native) {
      main, workspace, project, shell, _ in
      let settings = ProfileSettingsWindow(instance: .isolated(34))
      defer { settings.window.close() }
      settings.state.connect(to: main)
      let profiles = try #require(workspace.snapshot?.profiles)
      settings.receive(profiles)
      settings.select(shell.id)
      let root = try #require(settings.window.contentView)
      root.layoutSubtreeIfNeeded()
      let action = try #require(control(NSButton.self, labeled: "用预设新建", in: root))
      try #require(action.isEnabled && native.isKeyWindow)
      action.performClick(nil)
      let panel = try #require(main.panels.open[.launch] as? LaunchPopover)
      #expect(panel.state.selected == shell)
      #expect(panel.state.targetName == project.name && panel.state.directory == project.root)
      #expect(workspace.snapshot?.sessions.isEmpty == true)
      main.closePicker()
    }
  }

  @Test @MainActor func appearanceControlsFillOneColumnAndChangeOnlyTheChosenPreference() throws {
    _ = NSApplication.shared
    let settings = ProfileSettingsWindow(instance: .isolated(92), page: .appearance)
    defer { settings.window.close() }
    let root = try #require(settings.window.contentView)
    for size in [settings.window.contentMinSize, NSSize(width: 866, height: 598)] {
      settings.window.setContentSize(size)
      root.layoutSubtreeIfNeeded()
      let mode = try #require(control(NSSegmentedControl.self, labeled: "窗口外观", in: root))
      let terminal = try #require(control(NSSegmentedControl.self, labeled: "终端配色", in: root))
      let first = mode.convert(mode.bounds, to: root)
      let second = terminal.convert(terminal.bounds, to: root)
      #expect(first.width == 229 && first.maxX == size.width - 45)
      #expect(first.width == second.width && first.maxX == second.maxX)
      #expect(mode.segmentCount == 3 && terminal.segmentCount == 2)
      mode.selectedSegment = 1
      try #require(mode.sendAction(mode.action, to: mode.target))
      #expect(settings.state.appearance.mode == .light)
      terminal.selectedSegment = 1
      try #require(terminal.sendAction(terminal.action, to: terminal.target))
      #expect(settings.state.appearance.terminal == .dark)
      #expect(settings.state.appearance.darkPalette == .midnight)
      #expect(settings.state.appearance.style(dark: false, contrast: false).palette == .midnight)
    }
  }

  @Test @MainActor func onlyTheTerminalSettingsPageAcceptsFontShortcuts() throws {
    _ = NSApplication.shared
    let settings = ProfileSettingsWindow(instance: .isolated(42), page: .terminal)
    defer { settings.window.close() }
    let handle = try #require(settings.window.handleShortcut)
    #expect(handle(.fontSize(.larger)))
    #expect(settings.state.fontSize == TerminalFont.standard.applying(.larger))
    #expect(handle(.fontSize(.reset)))
    #expect(settings.state.fontSize == .standard)
    settings.state.page = .profiles
    #expect(!handle(.fontSize(.smaller)))
    #expect(settings.state.fontSize == .standard)
  }

  @Test @MainActor func subcallSwitchesAreIndependentAndLoadingDoesNotWriteBack() throws {
    _ = NSApplication.shared
    let settings = ProfileSettingsWindow(instance: .isolated(42))
    var changes: [SubcallPreferences] = []
    settings.onSubcallsChanged = { changes.append($0) }
    settings.state.page = .subcalls
    let automatic = settings.state.subcall(\.autoOpen)
    let alerts = settings.state.subcall(\.alerts)
    #expect(!automatic.wrappedValue && !alerts.wrappedValue)
    settings.subcallPreferences = .init(autoOpen: true, alerts: false)
    #expect(automatic.wrappedValue && changes.isEmpty)
    alerts.wrappedValue = true
    #expect(changes == [.init(autoOpen: true, alerts: true)])
    automatic.wrappedValue = false
    #expect(changes.last == .init(autoOpen: false, alerts: true))
  }

  @Test @MainActor func validatesBeforeSavingAndDisplaysCoreErrorsInTheField() {
    _ = NSApplication.shared
    var submissions: [WorkspaceRuntime.Command] = []
    var reply: WorkspaceRuntime.Completion?
    let settings = ProfileSettingsWindow { command, completion in
      submissions.append(command)
      reply = completion
    }
    let first = WorkspaceSnapshot.Profile(
      id: 1, agentKind: "codex", name: "codex", model: "gpt-6.2-sol", effort: "high",
      optionAsAlt: AnyoneAltBoth.rawValue, isDefault: true, extraArgs: "--no-daemon")
    let second = WorkspaceSnapshot.Profile(
      id: 2, agentKind: "shell", name: "终端", model: nil, effort: nil,
      optionAsAlt: AnyoneAltBoth.rawValue, isDefault: true)
    settings.receive([first, second])

    settings.setValue("--no-daemon '未闭合", for: .extraArgs)
    settings.commit(.extraArgs, value: "--no-daemon '未闭合")
    #expect(settings.fieldError(.extraArgs) == "单引号未闭合。")
    #expect(submissions.isEmpty)

    settings.commit(.name, value: "  日常  ")
    if case .updateProfile(1, .name, "日常")? = submissions.last {
      #expect(submissions.count == 1)
    } else {
      Issue.record("名称应以规范化后的文本提交")
    }
    reply?(.failure(WorkspaceError(status: AnyoneInvalidArgument.rawValue, detail: "核心拒绝了名称。")))
    #expect(settings.fieldError(.name) == "核心拒绝了名称。")
    #expect(settings.fieldError(.extraArgs) == "单引号未闭合。")

    settings.select(2)
    #expect(settings.fieldError(.name) == nil)
    #expect(settings.fieldError(.extraArgs) == nil)
    settings.select(1)
    #expect(settings.fieldError(.name) == "核心拒绝了名称。")
    settings.commit(.extraArgs, value: "--no-daemon")
    #expect(submissions.count == 1)
  }

  @Test @MainActor func revertingAFailedEditClearsOnlyThatFieldWithoutSavingAgain() {
    _ = NSApplication.shared
    var writes = 0
    let settings = ProfileSettingsWindow { _, reply in
      writes += 1
      reply?(.failure(.init(status: AnyoneInvalidArgument.rawValue, detail: "保存失败。")))
    }
    let first = profile(id: 1)
    let second = profile(id: 2)
    settings.receive([first, second])
    settings.commit(.name, value: "新名字")
    settings.commit(.effort, value: "high")
    #expect(settings.fieldError(.name) == "保存失败。")
    #expect(settings.fieldError(.effort) == "保存失败。")
    settings.select(second.id)
    settings.commit(.effort, value: "high")
    settings.select(first.id)
    settings.commit(.effort, value: "")
    #expect(settings.value(for: .effort).isEmpty)
    #expect(settings.fieldError(.effort) == nil)
    #expect(settings.fieldError(.name) == "保存失败。")
    settings.select(second.id)
    #expect(settings.fieldError(.effort) == "保存失败。")
    settings.select(first.id)
    #expect(settings.fieldError(.effort) == nil)
    #expect(writes == 3)
  }

  @Test @MainActor func previewFollowsTheStoredProfileDuringTypingValidationAndSaving() throws {
    _ = NSApplication.shared
    var replies = [WorkspaceRuntime.Completion]()
    let settings = ProfileSettingsWindow(instance: .isolated(91)) { _, reply in
      if let reply { replies.append(reply) }
    }
    defer { settings.window.close() }
    var codex = profile(id: 1)
    codex.extraArgs = "--old"
    let other = profile(id: 2)
    settings.receive([codex, other])
    let root = try #require(settings.window.contentView)
    root.layoutSubtreeIfNeeded()
    let preview = try #require(control(NSTextField.self, labeled: "启动命令预览", in: root))
    try #require(control(NSButton.self, labeled: "高级选项", in: root)).performClick(nil)
    let field = try #require(control(NSTextField.self, labeled: "额外参数", in: root))
    let previous = preview.stringValue
    #expect(previous.hasSuffix("--old"))
    field.stringValue = "--new '"
    settings.controlTextDidChange(.init(name: NSControl.textDidChangeNotification, object: field))
    #expect(preview.accessibilityLabel() == "上次有效命令 · 当前编辑未保存")
    settings.commit(.extraArgs, value: field.stringValue)
    #expect(replies.isEmpty && settings.fieldError(.extraArgs) != nil)
    #expect(preview.stringValue == previous && preview.toolTip == previous)
    settings.commit(.extraArgs, value: "--new")
    #expect(settings.fieldError(.extraArgs) == nil)
    #expect(preview.accessibilityLabel() == "上次有效命令 · 正在保存")
    #expect(preview.stringValue == previous)
    settings.select(other.id)
    let failed = try #require(replies.first)
    failed(.failure(.stopped))
    #expect(preview.accessibilityLabel() == "启动命令预览")
    settings.select(codex.id)
    settings.commit(.extraArgs, value: "--new")
    codex.extraArgs = "--new"
    settings.receive([codex, other])
    let saved = try #require(replies.last)
    saved(.success(.done))
    #expect(preview.stringValue.hasSuffix("--new"))
    #expect(preview.accessibilityLabel() == "启动命令预览")
    settings.setValue("bad", for: .extraEnv)
    settings.commit(.extraEnv, value: "bad")
    #expect(preview.accessibilityLabel() == "上次有效命令 · 当前编辑未保存")
    settings.commit(.extraEnv, value: "")
    #expect(preview.accessibilityLabel() == "启动命令预览")
  }

  @Test @MainActor func longArgumentsKeepTheEntireCommandInTheFixedWidthForm() throws {
    _ = NSApplication.shared
    let settings = ProfileSettingsWindow()
    let view = try #require(settings.window.contentView)
    var first = WorkspaceSnapshot.Profile(
      id: 1, agentKind: "codex", name: "codex", model: "gpt-6.2-astra", effort: "low",
      optionAsAlt: AnyoneAltBoth.rawValue, isDefault: true, extraArgs: "--no-daemon")
    let second = profile(id: 2)
    settings.receive([first, second])
    view.layoutSubtreeIfNeeded()
    let originalWidth = view.bounds.width
    let preview = try #require(
      control(NSTextField.self, labeled: "启动命令预览", in: view))
    let lineHeight = preview.frame.height
    try #require(control(NSButton.self, labeled: "高级选项", in: view)).performClick(nil)
    let args = try #require(control(NSTextField.self, labeled: "额外参数", in: view))
    #expect(args.cell?.isScrollable == true)

    first.extraArgs += " --sandbox read-only -c check_for_update_on_startup=false"
    settings.receive([first, second])
    view.layoutSubtreeIfNeeded()
    #expect(view.bounds.width == originalWidth)
    #expect(preview.frame.height > lineHeight)
    #expect(preview.stringValue.hasSuffix(first.extraArgs))
    #expect(preview.toolTip == preview.stringValue)
    #expect(preview.isSelectable)

    first.extraArgs +=
      " -c project_doc_max_bytes=4096 --add-dir /tmp/" + String(repeating: "a", count: 200)
    settings.receive([first, second])
    view.layoutSubtreeIfNeeded()
    #expect(view.bounds.width == originalWidth)
    #expect(preview.frame.height <= 3 * lineHeight)
    #expect(preview.stringValue.hasSuffix(first.extraArgs))
    #expect(preview.toolTip == preview.stringValue)

    let invalid = first.extraArgs + " '"
    settings.setValue(invalid, for: .extraArgs)
    settings.commit(.extraArgs, value: invalid)
    view.layoutSubtreeIfNeeded()
    #expect(settings.fieldError(.extraArgs) == "单引号未闭合。")
    #expect(view.bounds.width == originalWidth)
    settings.select(2)
    view.layoutSubtreeIfNeeded()
    #expect(preview.frame.height == lineHeight)
    #expect(view.bounds.width == originalWidth)
  }

  @Test @MainActor func lateSnapshotsAndFailuresFollowTheEditedPreset() throws {
    _ = NSApplication.shared
    var commands: [WorkspaceRuntime.Command] = []
    var replies: [WorkspaceRuntime.Completion] = []
    let settings = ProfileSettingsWindow { command, reply in
      commands.append(command)
      if let reply { replies.append(reply) }
    }
    var first = profile(id: 1, env: "BASE=1")
    var second = profile(id: 2, env: "OTHER=1")
    settings.receive([first, second])

    settings.commit(.extraEnv, value: "BASE=1\nNEW=2")
    settings.select(2)
    settings.select(1)
    #expect(settings.value(for: .extraEnv) == "BASE=1\nNEW=2")
    first.extraEnv = "BASE=1\nNEW=2"
    first.extraArgs = "--no-daemon"
    settings.receive([first, second])
    let firstReply = try #require(replies.first)
    firstReply(.success(.done))
    #expect(settings.value(for: .extraEnv) == first.extraEnv)
    #expect(settings.value(for: .extraArgs) == "--no-daemon")

    settings.commit(.extraEnv, value: settings.value(for: .extraEnv) + "\nTHIRD=3")
    if case .updateProfile(1, .extraEnv, "BASE=1\nNEW=2\nTHIRD=3")? = commands.last {
      #expect(commands.count == 2)
    } else {
      Issue.record("更新应保留刚保存的环境变量")
    }
    settings.select(2)
    let secondReply = try #require(replies.last)
    secondReply(.failure(.init(status: AnyoneStoreError.rawValue)))
    second.extraEnv = "OTHER=2"
    settings.receive([first, second])
    #expect(settings.fieldError(.extraEnv) == nil)
    #expect(settings.value(for: .extraEnv) == "OTHER=2")
    settings.select(1)
    #expect(settings.fieldError(.extraEnv) == "无法读写工作区数据库")
    #expect(settings.value(for: .extraEnv) == first.extraEnv)

    settings.commit(.extraEnv, value: first.extraEnv + "\nRETRY=4")
    settings.select(2)
    settings.select(1)
    #expect(settings.value(for: .extraEnv) == first.extraEnv + "\nRETRY=4")
    let retryReply = try #require(replies.last)
    retryReply(.failure(.stopped))
    #expect(settings.fieldError(.extraEnv) == "工作区已关闭")
  }

  @Test @MainActor func terminationCommitsTheEditorAndWaitsForTheResult() async throws {
    _ = NSApplication.shared
    let (results, enqueue) = AsyncStream.makeStream(of: WorkspaceRuntime.Completion.self)
    let settings = ProfileSettingsWindow { command, reply in
      if case .updateProfile(1, .extraEnv, "BASE=1\nFINAL=2") = command, let reply {
        enqueue.yield(reply)
      }
    }
    settings.receive([profile(id: 1, env: "BASE=1")])
    let root = try #require(settings.window.contentView)
    try #require(control(NSButton.self, labeled: "高级选项", in: root)).performClick(nil)
    root.layoutSubtreeIfNeeded()
    let editor = try #require(control(NSTextView.self, labeled: "环境变量", in: root))
    #expect(settings.window.makeFirstResponder(editor))
    editor.string = "BASE=1\nFINAL=2"

    var drained = false
    let draining = Task {
      let result = await settings.finishEditingForTermination()
      drained = true
      return result
    }
    // Finish the stream when draining returns so a missing commit fails the test
    // instead of leaving an iterator suspended.
    let finish = Task {
      let timedOut = await draining.value
      enqueue.finish()
      return timedOut
    }
    var iterator = results.makeAsyncIterator()
    let reply = try #require(await iterator.next())
    #expect(!drained)
    reply(.success(.done))
    #expect(await finish.value.isEmpty)
  }

  @Test @MainActor func terminationTimeoutReportsOnlyNamesOfPendingFields() async {
    _ = NSApplication.shared
    let settings = ProfileSettingsWindow { _, _ in }
    settings.receive([profile(id: 1)])
    settings.commit(.extraEnv, value: "KEY=fixture")
    settings.commit(.name, value: "新名称")
    let fields = await settings.finishEditingForTermination(timeout: .zero)
    #expect(Set(fields) == ["名称", "环境变量"])
  }

  private func profile(id: Int64, env: String = "", name: String? = nil, model: String? = nil)
    -> WorkspaceSnapshot.Profile
  {
    .init(
      id: id, agentKind: "codex", name: name ?? "codex \(id)", model: model, effort: nil,
      optionAsAlt: AnyoneAltBoth.rawValue, isDefault: id == 1, extraEnv: env)
  }

  @MainActor private func control<T: NSView>(
    _ type: T.Type, labeled label: String, in view: NSView
  ) -> T? {
    if let field = view as? T, field.accessibilityLabel() == label { return field }
    return view.subviews.lazy.compactMap { control(type, labeled: label, in: $0) }.first
  }
}
