import AppKit

extension MainWindow {
  var selectedSession: WorkspaceSnapshot.Session? {
    snapshotValue?.sessions.first { $0.id == selection }
  }

  var currentProject: WorkspaceSnapshot.Project? {
    guard let projects = snapshotValue?.projects else { return nil }
    let id = selectedSession?.projectID ?? projectContext
    return projects.first { $0.id == id } ?? projects.first
  }

  @objc func addProject(_ sender: Any?) {
    guard workspace != nil else { return }
    chooseDirectory(prompt: "添加项目", directory: nil) { [weak self] url in
      self?.workspace?.submit(.addProject(url.path)) { [weak self] result in
        switch result {
        case .success(.project(let id)):
          self?.projectContext = id
          self?.revealProject(id)
        case .failure(let error): self?.showCommandError("无法添加项目", error.message)
        default: break
        }
      }
    }
  }

  func removeProject(_ id: Int64) {
    guard let workspace, window.attachedSheet == nil,
      let project = snapshotValue?.projects.first(where: { $0.id == id })
    else { return }
    let alert = Self.projectRemovalAlert(project.name, instance: window.instance)
    alert.beginSheetModal(for: window) { [weak self] response in
      guard response == .alertSecondButtonReturn else { return }
      workspace.submit(.removeProject(id)) { [weak self] result in
        if case .failure(let error) = result {
          self?.showCommandError("无法移除项目", error.message)
        }
      }
    }
  }

  static func projectRemovalAlert(
    _ name: String, instance: WorkspaceInstance = .standard
  ) -> NSAlert {
    let alert = NSAlert()
    alert.alertStyle = .warning
    alert.messageText = instance.title("移除「\(name)」？")
    alert.informativeText = "移除会清除该项目的会话记录和保留的终端画面。"
    let cancel = alert.addButton(withTitle: "取消")
    cancel.keyEquivalent = "\r"
    let remove = alert.addButton(withTitle: "移除")
    remove.hasDestructiveAction = true
    return alert
  }

  func projectPlus(_ id: Int64) {
    guard let project = snapshotValue?.projects.first(where: { $0.id == id }) else { return }
    let event = NSApp.currentEvent
    let point = menuPoint(event)
    if event?.modifierFlags.contains(.option) == true {
      let root = URL(filePath: project.root, directoryHint: .isDirectory)
      chooseDirectory(prompt: "选择工作目录", directory: root) { [weak self] url in
        Task {
          let cwd = await onUtility { Self.subdirectory(url, of: root) }
          guard let self, self.window.isVisible else { return }
          if let cwd {
            self.showProfiles(for: id, cwd: cwd, at: point)
          } else {
            self.showCommandError("无法使用此工作目录", "请选择项目根目录下的子目录或 worktree。")
          }
        }
      }
    } else {
      showProfiles(for: id, cwd: nil, at: point)
    }
  }

  func newTerminal(in project: Int64?) {
    guard let workspace, let snapshotValue, window.attachedSheet == nil else { return }
    if let project {
      guard snapshotValue.projects.contains(where: { $0.id == project }) else { return }
      let session = selectedSession
      let cwd = session?.projectID == project ? session?.cwd : nil
      openTerminal(in: project, cwd: cwd, revision: advanceSelectionRevision())
      return
    }

    chooseDirectory(prompt: "在此打开终端", directory: nil) { [weak self] url in
      guard let self else { return }
      let revision = self.advanceSelectionRevision()
      workspace.submit(.addProject(url.path)) { [weak self] result in
        switch result {
        case .success(.project(let id)):
          // Project discovery can fold a worktree into its repository.
          self?.openTerminal(in: id, cwd: url.path, revision: revision)
        case .failure(let error): self?.showCommandError("无法添加项目", error.message)
        default: break
        }
      }
    }
  }

  private func openTerminal(
    in project: Int64, cwd: String?, revision: UInt64, rebuildIfMissing: Bool = false
  ) {
    let completion = trackSessionCreation(in: project, revision: revision)
    workspace?.submit(
      .createTerminal(projectID: project, cwd: cwd, rebuildIfMissing: rebuildIfMissing)
    ) { [weak self] result in
      guard !rebuildIfMissing, case .failure(.missingTerminal) = result else {
        completion(result)
        return
      }
      guard let self, self.selectionRevision == revision, self.window.isVisible,
        self.window.attachedSheet == nil
      else { return }
      let alert = Self.missingTerminalAlert(instance: self.window.instance)
      alert.beginSheetModal(for: self.window) { [weak self] response in
        guard response == .alertSecondButtonReturn else { return }
        self?.openTerminal(in: project, cwd: cwd, revision: revision, rebuildIfMissing: true)
      }
    }
  }

  static func missingTerminalAlert(instance: WorkspaceInstance = .standard) -> NSAlert {
    let alert = NSAlert()
    alert.messageText = instance.title("终端预设已删除")
    alert.informativeText = "将用默认设置重建预设并打开终端，原来的自定义选项不会恢复。"
    alert.addButton(withTitle: "取消").keyEquivalent = "\r"
    alert.addButton(withTitle: "重建并打开")
    return alert
  }

  func showProfiles(for project: Int64, cwd: String? = nil, at point: NSPoint? = nil) {
    guard let view = window.contentView, window.attachedSheet == nil,
      let menu = profileMenu(for: project, cwd: cwd)
    else { return }
    if point == nil, selection == nil, let anchor = welcomePresetButton,
      anchor.window === window, !anchor.isHiddenOrHasHiddenAncestor, !anchor.visibleRect.isEmpty
    {
      let bounds = anchor.visibleRect
      let bottom = anchor.isFlipped ? bounds.maxY + 3 : bounds.minY - 3
      menu.popUp(positioning: nil, at: NSPoint(x: bounds.minX, y: bottom), in: anchor)
    } else {
      menu.popUp(positioning: nil, at: point ?? menuPoint(nil), in: view)
    }
  }

  func profileMenu(for project: Int64, cwd: String?) -> NSMenu? {
    guard snapshotValue?.projects.contains(where: { $0.id == project }) == true else { return nil }
    return profileMenu(destination: .project(project, cwd))
  }

  func profileMenu(for call: WorkspaceSnapshot.Subcall) -> NSMenu? {
    guard !call.cwd.isEmpty, subcallDrawer?.call.id == call.id else { return nil }
    return profileMenu(destination: .subcall(call.id, call.cwd))
  }

  private func profileMenu(destination: PresetDestination) -> NSMenu? {
    guard let snapshot = snapshotValue, workspace != nil else { return nil }
    let menu = NSMenu()
    if case .subcall = destination {
      menu.addItem(.sectionHeader(title: "新会话不带入本次任务或回复"))
    }
    let groups = Dictionary(grouping: snapshot.profiles, by: \.agentKind)
    let kinds =
      AgentAppearance.kinds
      + groups.keys.filter { !AgentAppearance.kinds.contains($0) }
      .sorted()
    for kind in kinds {
      guard let profiles = groups[kind] else { continue }
      if !menu.items.isEmpty { menu.addItem(.separator()) }
      menu.addItem(.sectionHeader(title: AgentAppearance.name(kind)))
      for profile in profiles {
        let name = profile.isDefault ? "\(profile.name)（默认）" : profile.name
        let item = NSMenuItem(
          title: name, action: #selector(createFromPreset(_:)), keyEquivalent: "")
        item.target = self
        item.image = AgentAppearance.menuImage(kind)
        item.representedObject = PresetChoice(destination: destination, profile: profile)
        menu.addItem(item)
      }
    }
    if !menu.items.isEmpty { menu.addItem(.separator()) }
    let edit = NSMenuItem(title: "编辑预设…", action: #selector(openSettings), keyEquivalent: "")
    edit.target = self
    menu.addItem(edit)
    return menu
  }

  @objc func openSettings() { onOpenSettings?() }

  func createSession(project: Int64, cwd: String? = nil, profile: Int64) {
    guard let workspace else { return }
    workspace.submit(
      .createSession(projectID: project, cwd: cwd, profileID: profile),
      completion: trackSessionCreation(in: project))
  }

  func trackSessionCreation(in project: Int64, revision: UInt64? = nil)
    -> WorkspaceRuntime.Completion
  {
    let revision = revision ?? advanceSelectionRevision()
    return { [weak self] result in
      switch result {
      case .success(.session(let id)):
        guard let self, self.selectionRevision == revision else { return }
        self.revealProject(project)
        self.selectSession(id, userInitiated: false)
      case .failure(let error): self?.showCommandError("无法新建会话", error.message)
      default: break
      }
    }
  }

  private enum PresetDestination {
    case project(Int64, String?)
    case subcall(UInt64, String)
  }

  private struct PresetChoice {
    let destination: PresetDestination
    let profile: WorkspaceSnapshot.Profile
  }

  private func validPresetChoice(_ item: NSMenuItem) -> PresetChoice? {
    guard workspace != nil, let snapshot = snapshotValue,
      let choice = item.representedObject as? PresetChoice,
      snapshot.profiles.contains(choice.profile)
    else { return nil }
    switch choice.destination {
    case .project(let id, _):
      guard snapshot.projects.contains(where: { $0.id == id }) else { return nil }
    case .subcall(let id, let cwd):
      guard let current = subcallDrawer?.call, current.id == id, current.cwd == cwd else {
        return nil
      }
    }
    return choice
  }

  func isValidPresetItem(_ item: NSMenuItem) -> Bool { validPresetChoice(item) != nil }

  @objc func createFromPreset(_ sender: NSMenuItem) {
    guard let choice = validPresetChoice(sender) else { return }
    switch choice.destination {
    case .project(let project, let cwd):
      createSession(project: project, cwd: cwd, profile: choice.profile.id)
    case .subcall(_, let cwd):
      let revision = advanceSelectionRevision()
      // The normal project resolver verifies the directory off the main thread
      // and groups linked worktrees. Launch in the exact directory the user saw.
      workspace?.submit(.addProject(cwd)) { [weak self] result in
        guard let self, let workspace = self.workspace else { return }
        switch result {
        case .success(.project(let project)):
          guard self.snapshotValue?.profiles.contains(choice.profile) == true else {
            self.showCommandError("无法新建会话", "预设已更改，请重新选择。")
            return
          }
          workspace.submit(
            .createSession(projectID: project, cwd: cwd, profileID: choice.profile.id),
            completion: self.trackSessionCreation(in: project, revision: revision))
        case .failure:
          self.showCommandError("无法使用此工作目录", "请确认目录仍存在且可以访问。")
        default: break
        }
      }
    }
  }

  private func chooseDirectory(
    prompt: String, directory: URL?, completion: @escaping (URL) -> Void
  ) {
    guard window.isVisible, window.attachedSheet == nil else { return }
    // NSOpenPanel reads and persists the last directory in the app domain,
    // even when the workspace has a different HOME. Keep the standard picker
    // unchanged and never construct it for an isolated instance.
    if let sheet = Self.isolatedDirectoryPrompt(
      prompt: prompt, directory: directory, instance: window.instance)
    {
      let field = sheet.field
      sheet.alert.beginSheetModal(for: window) { [weak self] response in
        guard response == .alertFirstButtonReturn else { return }
        let path = field.stringValue
        Task {
          let selected = await onUtility {
            path.contains(where: \.isNewline) ? nil : Self.existingDirectory(path)
          }
          guard let self, self.window.isVisible else { return }
          guard let selected else {
            self.showCommandError("无法使用此目录", "请输入可访问的文件夹完整路径。")
            return
          }
          completion(selected)
        }
      }
      return
    }
    let panel = NSOpenPanel()
    panel.prompt = prompt
    panel.canChooseDirectories = true
    panel.canChooseFiles = false
    panel.canCreateDirectories = false
    panel.directoryURL = directory
    panel.beginSheetModal(for: window) { result in
      if result == .OK, let url = panel.url { completion(url) }
    }
  }

  static func isolatedDirectoryPrompt(
    prompt: String, directory: URL?, instance: WorkspaceInstance
  ) -> (alert: NSAlert, field: NSTextField)? {
    guard case .isolated = instance else { return nil }
    let alert = NSAlert()
    alert.messageText = instance.title(prompt)
    alert.informativeText = "输入文件夹的完整路径。测试实例不会记住上次选择的目录。"
    let field = NSTextField(frame: NSRect(x: 0, y: 0, width: 378, height: 24))
    field.setAccessibilityLabel("文件夹路径")
    field.placeholderString = "/Users/…"
    field.stringValue = directory?.path ?? ""
    field.usesSingleLineMode = true
    field.cell?.isScrollable = true
    alert.accessoryView = field
    alert.window.initialFirstResponder = field
    alert.addButton(withTitle: prompt)
    alert.addButton(withTitle: "取消").keyEquivalent = "\u{1b}"
    return (alert, field)
  }

  nonisolated static func existingDirectory(_ path: String) -> URL? {
    guard path.hasPrefix("/"), !path.contains("\0") else {
      return nil
    }
    let url = URL(filePath: path, directoryHint: .isDirectory)
    guard (try? url.resourceValues(forKeys: [.isDirectoryKey]).isDirectory) == true else {
      return nil
    }
    return url
  }

  nonisolated static func subdirectory(_ url: URL, of root: URL) -> String? {
    let selected = url.resolvingSymlinksInPath()
    let root = root.resolvingSymlinksInPath()
    var relationship = FileManager.URLRelationship.other
    do {
      try FileManager.default.getRelationship(
        &relationship, ofDirectoryAt: root, toItemAt: selected)
      guard relationship == .contains,
        try selected.resourceValues(forKeys: [.isDirectoryKey]).isDirectory == true
      else { return nil }
      return selected.path
    } catch {
      return nil
    }
  }

  private func menuPoint(_ event: NSEvent?) -> NSPoint {
    guard let view = window.contentView else { return .zero }
    if let event, event.window === window,
      event.type == .leftMouseUp || event.type == .leftMouseDown
    {
      return view.convert(event.locationInWindow, from: nil)
    }
    return NSPoint(x: 116, y: view.bounds.maxY - 38)
  }

  func showCommandError(_ title: String, _ reason: String) {
    guard window.isVisible else { return }
    let alert = NSAlert()
    alert.messageText = window.instance.title(title)
    alert.informativeText = reason
    alert.addButton(withTitle: "好")
    alert.beginSheetModal(for: window)
  }
}
