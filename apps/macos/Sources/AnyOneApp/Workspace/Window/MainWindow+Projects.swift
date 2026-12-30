import AppKit

extension MainWindow {
  static func launchAlert(_ review: LaunchReview, instance: WorkspaceInstance) -> NSAlert {
    let alert = NSAlert()
    let agent = AgentAppearance.name(review.agent)
    alert.alertStyle = .warning
    alert.messageText = instance.title(
      review.recovery == nil ? "确认启动 \(agent)？" : "确认重新启动 \(agent)？")
    let source = review.recovery == nil ? "本次启动参数" : "原会话保存的启动参数"
    let effects = LaunchReview.effects(review.risks, for: review.agent)
    alert.informativeText = "\(source)将\(effects)。请先确认你信任当前目录和将要执行的操作。"
    alert.addButton(withTitle: "取消").keyEquivalent = "\r"
    alert.addButton(withTitle: "仍要启动").hasDestructiveAction = true
    return alert
  }

  var selectedSession: WorkspaceSnapshot.Session? {
    snapshotValue?.sessions.first { $0.id == selection }
  }

  var currentProject: WorkspaceSnapshot.Project? {
    guard let projects = snapshotValue?.projects else { return nil }
    let id = selectedSession?.projectID ?? projectContext
    return projects.first { $0.id == id } ?? projects.first
  }

  func launchDirectory(for project: Int64) -> String? {
    if let session = selectedSession, session.projectID == project { return session.cwd }
    guard let row = snapshotValue?.projects.first(where: { $0.id == project }) else { return nil }
    if let picked = sidebarState.pickedDirectory, picked.project == project,
      picked.root.utf8.elementsEqual(row.root.utf8)
    {
      return picked.cwd
    }
    return row.root
  }

  @objc func addProject(_ sender: Any?) {
    guard workspace != nil else { return }
    chooseDirectory(prompt: "添加项目", directory: nil) { [weak self] url in
      self?.submitProject(url)
    }
  }

  func addDroppedProject(_ url: URL) {
    guard workspace != nil, window.attachedSheet == nil else { return }
    Task { [weak self] in
      let directory = await onUtility { Self.existingDirectory(url.path) }
      guard let self, self.window.isVisible, self.window.attachedSheet == nil else { return }
      guard let directory else {
        self.showCommandError("无法添加项目", "请从访达拖入一个可访问的文件夹。")
        return
      }
      self.submitProject(directory)
    }
  }

  private func submitProject(_ url: URL) {
    workspace?.submit(.addProject(url.path)) { [weak self] result in
      switch result {
      case .success(.project(let id)):
        guard let self, let project = self.snapshotValue?.projects.first(where: { $0.id == id })
        else { return }
        self.sidebarState.pickedDirectory = .init(project: id, root: project.root, cwd: url.path)
        if self.selection == nil {
          self.projectContext = id
          if project.git.refreshing == false { self.workspace?.submit(.refreshGit([id])) }
        }
        self.revealProject(id)
        self.sidebarState.revealProject(id)
        self.updateWelcome()
        self.updateTitle()
      case .failure(let error): self?.showCommandError("无法添加项目", error.message)
      default: break
      }
    }
  }

  func removeProject(_ id: Int64) {
    guard let workspace, window.attachedSheet == nil,
      let project = snapshotValue?.projects.first(where: { $0.id == id })
    else { return }
    let alert = Self.projectRemovalAlert(project.name, instance: window.instance)
    alert.beginCancelFirstSheet(for: window) { [weak self] response in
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

  func manageProject(
    _ group: WorkspaceSidebarContent.Group, _ action: WorkspaceSidebar.ProjectAction
  ) {
    let id = group.id
    let root = group.root
    func current(_ main: MainWindow) -> WorkspaceSnapshot.Project? {
      main.snapshotValue?.projects.first {
        $0.id == id && $0.root.utf8.elementsEqual(root.utf8)
      }
    }
    guard let project = current(self), canOpenDirectoryPanel else { return }
    switch action {
    case .chooseDirectory: projectPlus(id, chooseFolder: true)
    case .reveal: revealDirectory(root) { current($0) != nil }
    case .copy:
      guard let directory = WorkspaceDirectory(project: project, session: nil) else { return }
      copyDirectoryPath(directory, fromProject: project.name)
    case .archive: archiveFinished(group)
    case .remove: removeProject(id)
    }
  }

  func projectPlus(_ id: Int64, chooseFolder: Bool = false) {
    guard let project = snapshotValue?.projects.first(where: { $0.id == id }) else { return }
    if chooseFolder || NSApp.currentEvent?.modifierFlags.contains(.option) == true {
      let root = URL(filePath: project.root, directoryHint: .isDirectory)
      chooseDirectory(prompt: "选择工作目录", directory: root) { [weak self] url in
        // NSOpenPanel can return an external linked worktree. The core
        // verifies its common directory without adding it to the workspace.
        DispatchQueue.main.async { [weak self] in
          guard let self, self.window.isVisible,
            self.snapshotValue?.projects.contains(where: {
              $0.id == id && $0.root.utf8.elementsEqual(project.root.utf8)
            }) == true
          else { return }
          self.showProfiles(for: id, cwd: url.path, fromProject: true)
        }
      }
    } else {
      showProfiles(for: id, fromProject: true)
    }
  }

  func newTerminal(in project: Int64?) {
    guard workspace != nil, let snapshotValue, window.attachedSheet == nil else { return }
    if let project {
      guard snapshotValue.projects.contains(where: { $0.id == project }) else { return }
      guard let cwd = launchDirectory(for: project) else { return }
      openTerminal(in: project, cwd: cwd, revision: advanceSelectionRevision())
      return
    }

    chooseDirectory(prompt: "在此打开终端", directory: nil) { [weak self] url in
      guard let self, currentProject == nil, window.isVisible else { return }
      let revision = self.advanceSelectionRevision()
      self.openTerminal(in: 0, cwd: url.path, revision: revision)
    }
  }

  private func openTerminal(in project: Int64, cwd: String, revision: UInt64) {
    workspace?.submit(
      .createTerminal(projectID: project, cwd: cwd),
      completion: trackSessionCreation(in: project, cwd: cwd, revision: revision))
  }

  static func missingTerminalAlert(instance: WorkspaceInstance = .standard) -> NSAlert {
    let alert = NSAlert()
    alert.messageText = instance.title("终端预设已删除")
    alert.informativeText = "将用默认设置重建预设并打开终端，原来的自定义选项不会恢复。"
    alert.addButton(withTitle: "取消").keyEquivalent = "\r"
    alert.addButton(withTitle: "重建并打开")
    return alert
  }

  func showProfiles(
    for project: Int64?, cwd: String? = nil, fromProject: Bool = false,
    preferred: WorkspaceSnapshot.Profile? = nil
  ) {
    guard let view = window.contentView, window.attachedSheet == nil,
      let picker = profilePicker(for: project, cwd: cwd)
    else { return }
    if let preferred {
      guard picker.profiles.contains(preferred) else { return }
      picker.select(preferred.id)
    }
    if !fromProject, selection == nil, let anchor = welcomePresetButton,
      anchor.window === window, !anchor.isHiddenOrHasHiddenAncestor, !anchor.visibleRect.isEmpty
    {
      showPicker(picker, at: anchor.visibleRect, in: anchor, edge: .minY, project: project)
    } else if let project, !sidebar.isCollapsed,
      let anchor = sidebarState.launchAnchors.object(forKey: NSNumber(value: project)),
      anchor.window === window, !anchor.visibleRect.isEmpty
    {
      showPicker(picker, at: anchor.bounds, in: anchor, edge: .maxX, project: project)
    } else if let project, let anchor = visibleProjectAnchor(project) {
      let bounds = anchor.bounds
      let height = min(bounds.height, SidebarAppearance.projectHeader)
      let y = anchor.isFlipped ? bounds.minY : bounds.maxY - height
      let rect = NSRect(x: bounds.minX, y: y, width: bounds.width, height: height)
      showPicker(picker, at: rect, in: anchor, edge: .maxX, project: project)
    } else {
      let height = WorkspaceToolbarLayout.height
      let y = view.isFlipped ? view.bounds.minY + height : view.bounds.maxY - height
      let rect = NSRect(x: view.bounds.midX, y: y, width: 1, height: 1)
      showPicker(picker, at: rect, in: view, edge: .minY, project: project)
    }
  }

  func profilePicker(for project: Int64?, cwd: String?) -> LaunchPickerState? {
    guard let project else {
      guard currentProject == nil, cwd == nil else { return nil }
      return profilePicker(destination: .chooseDirectory, directory: nil)
    }
    guard let root = snapshotValue?.projects.first(where: { $0.id == project })?.root else {
      return nil
    }
    guard let target = cwd ?? launchDirectory(for: project) else { return nil }
    return profilePicker(destination: .project(project, root, target), directory: target)
  }

  func profilePicker(for call: WorkspaceSnapshot.Subcall) -> LaunchPickerState? {
    guard !call.cwd.isEmpty, subcallDrawer?.call.id == call.id else { return nil }
    return profilePicker(
      destination: .subcall(call.session, call.id, call.cwd), directory: call.cwd)
  }

  private enum PresetDestination {
    case project(Int64, String, String)
    case subcall(UUID, UInt64, String)
    case chooseDirectory
  }

  private func profilePicker(destination: PresetDestination, directory: String?)
    -> LaunchPickerState?
  {
    guard let snapshot = snapshotValue, workspace != nil else { return nil }
    let fromSubcall: Bool
    switch destination {
    case .project, .chooseDirectory: fromSubcall = false
    case .subcall: fromSubcall = true
    }
    let picker = LaunchPickerState(
      profiles: snapshot.profiles, preferred: selectedSession?.agentKind,
      fallback: snapshot.fallbackProfileID, directory: directory, fromSubcall: fromSubcall,
      tools: localTools)
    picker.canUse = { [weak self] profile in
      guard let self, self.workspace != nil, let current = self.snapshotValue,
        current.profiles.contains(profile)
      else { return false }
      switch destination {
      case .chooseDirectory: return current.projects.isEmpty
      case .project(let id, let root, _):
        return current.projects.contains { $0.id == id && $0.root.utf8.elementsEqual(root.utf8) }
      case .subcall(let session, let id, let cwd):
        guard let drawer = self.subcallDrawer, drawer.call.id == id, drawer.call.session == session,
          drawer.call.cwd == cwd
        else { return false }
        return current.subcallsBySession[session]?.contains { $0.id == id && $0.cwd == cwd } == true
      }
    }
    if case .project(let id, let root, let cwd) = destination {
      picker.targetName = snapshot.projects.first(where: { $0.id == id })?.name
      var seen = Set<Data>()
      let paths = [cwd, root] + snapshot.sessions.filter { $0.projectID == id }.map(\.cwd)
      picker.locations = paths.filter { seen.insert(Data($0.utf8)).inserted }
      picker.onChooseDirectory = { [weak self, weak picker] in
        guard let self, let picker, let current: LaunchPopover = panels.panel(.launch),
          current.state === picker
        else { return }
        closePicker()
        projectPlus(id, chooseFolder: true)
      }
    }
    picker.onLaunch = { [weak self, weak picker] choice in
      guard let self, let picker, !isComposing else { return }
      let final: PresetDestination
      if case .project(let id, let root, _) = destination, let path = picker.directory {
        final = .project(id, root, path)
      } else {
        final = destination
      }
      closePicker()
      createFromPreset(choice, destination: final)
    }
    picker.onEdit = { [weak self, weak picker] in
      let selected = picker?.active
      let id = selected.flatMap { profile in
        self?.snapshotValue?.profiles.contains(profile) == true ? profile.id : nil
      }
      self?.openSettings(.profiles(id))
    }
    return picker
  }

  func createSession(project: Int64, cwd: String? = nil, profile: Int64) {
    guard let workspace else { return }
    let cwd = cwd ?? launchDirectory(for: project)
    workspace.submit(
      .createSession(projectID: project, cwd: cwd, profileID: profile),
      completion: trackSessionCreation(in: project, cwd: cwd))
  }

  func trackSessionCreation(in project: Int64, cwd: String? = nil, revision: UInt64? = nil)
    -> WorkspaceRuntime.Completion
  {
    let revision = revision ?? advanceSelectionRevision()
    let lastInput = window.lastTerminalInput
    let key = window.isKeyWindow
    let projectName = snapshotValue?.projects.first { $0.id == project }?.name
    sidebarState.launchFailure = nil
    return { [weak self] result in
      guard let self else { return }
      let current =
        self.selectionRevision == revision && self.window.lastTerminalInput == lastInput
        && (!key || self.window.isKeyWindow) && !self.isComposing && self.findBar.isHidden
      if !current {
        // A late permission or rebuild request must be cancelled, including
        // when the user typed in the same terminal without switching rows.
        switch result {
        case .success(.launchReview(let request, _)), .success(.rebuildTerminal(let request)):
          self.workspace?.submit(.resolveLaunch(request, false))
        case .failure(let error):
          // An old request must not present a modal over current input.
          let target = projectName.map { "「\($0)」" } ?? ""
          self.sidebarState.launchFailure = "\(target)无法新建会话。\(error.message)"
        default: break
        }
        return
      }
      switch result {
      case .success(.launchReview(let request, let review)):
        self.reviewCreation(request, review, project: project, cwd: cwd, revision: revision)
      case .success(.rebuildTerminal(let request)):
        self.reviewCreation(request, nil, project: project, cwd: cwd, revision: revision)
      case .success(.session(let id)):
        if let created = self.snapshotValue?.sessions.first(where: { $0.id == id }) {
          guard project == 0 || created.projectID == project else { return }
          self.revealProject(created.projectID)
          if let picked = self.sidebarState.pickedDirectory, created.projectID == picked.project,
            created.cwd.utf8.elementsEqual(picked.cwd.utf8)
          {
            self.sidebarState.pickedDirectory = nil
          }
        }
        self.selectSession(id, from: .launchResult)
      case .failure(let error): self.showCommandError("无法新建会话", error.message)
      default: break
      }
    }
  }

  private func reviewCreation(
    _ request: UInt64, _ review: LaunchReview?, project: Int64, cwd: String?, revision: UInt64
  ) {
    guard let workspace else { return }
    guard selectionRevision == revision, window.isVisible, canOpenDirectoryPanel else {
      workspace.submit(.resolveLaunch(request, false))
      return
    }
    let alert =
      review.map { Self.launchAlert($0, instance: window.instance) }
      ?? Self.missingTerminalAlert(instance: window.instance)
    if let cwd { alert.informativeText += "\n\n工作目录\n\(WorkspaceDirectory.display(cwd))" }
    alert.beginCancelFirstSheet(for: window) { [weak self] response in
      guard let self, response == .alertSecondButtonReturn, self.selectionRevision == revision,
        self.window.isVisible
      else {
        workspace.submit(.resolveLaunch(request, false))
        return
      }
      workspace.submit(
        .resolveLaunch(request, true),
        completion: self.trackSessionCreation(in: project, cwd: cwd, revision: revision))
    }
  }

  private func createFromPreset(_ choice: LaunchPickerState.Choice, destination: PresetDestination)
  {
    switch destination {
    case .project(let project, _, let cwd):
      workspace?.submit(
        choice.command(project: project, cwd: cwd),
        completion: trackSessionCreation(in: project, cwd: cwd))
    case .subcall(_, _, let cwd): createFromPreset(choice, in: cwd)
    case .chooseDirectory:
      let kind = choice.profile.agentKind
      let prompt = kind == "shell" ? "在此打开终端" : "在此启动 \(AgentAppearance.name(kind))"
      chooseDirectory(prompt: prompt, directory: nil) { [weak self] url in
        guard let self, currentProject == nil, window.isVisible else { return }
        createFromPreset(choice, in: url.path)
      }
    }
  }

  // Project zero asks the core to discover and add the project only after
  // checking the preset, the folder and any permission review.
  private func createFromPreset(_ choice: LaunchPickerState.Choice, in cwd: String) {
    guard snapshotValue?.profiles.contains(choice.profile) == true else {
      showCommandError("无法新建会话", "预设已更改，请重新选择。")
      return
    }
    if let issue = localTools.unavailableReason(for: choice.profile.agentKind) {
      showCommandError("无法新建会话", issue)
      return
    }
    workspace?.submit(
      choice.command(project: 0, cwd: cwd), completion: trackSessionCreation(in: 0, cwd: cwd))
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
    alert.informativeText =
      prompt == "添加项目"
      ? "也可取消后把文件夹拖到侧栏。测试实例不记住上次选择的目录。"
      : "输入文件夹的完整路径。测试实例不会记住上次选择的目录。"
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
    let target = url.resolvingSymlinksInPath()
    guard (try? target.resourceValues(forKeys: [.isDirectoryKey]).isDirectory) == true else {
      return nil
    }
    return url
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
