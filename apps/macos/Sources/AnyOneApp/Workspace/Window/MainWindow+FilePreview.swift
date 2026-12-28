import AppKit

/// A view is scoped to one visit. A return point owns only metadata, never
/// the view, attributed text or a selection from another document.
@MainActor
final class WorkspaceFileReading {
  struct Location {
    let project: Int64
    let root: String
    let cwd: String
    let tree: String
    let branch: String?
    let file: WorkspaceGitChanges.File
    let run: WorkspaceSidebarContent.Run?

    @MainActor func matches(window: MainWindow) -> Bool {
      guard run == window.selectedSession.map(WorkspaceSidebarContent.Run.init),
        let current = window.snapshotValue?.projects.first(where: { $0.id == project }),
        current.root.utf8.elementsEqual(root.utf8)
      else { return false }
      if let session = window.selectedSession, session.projectID == project {
        return session.cwd.utf8.elementsEqual(cwd.utf8)
      }
      return true
    }
  }

  struct Point {
    let location: Location
    let token: UInt64
    let mode: WorkspaceFileDocument.Mode
    let expanded: Bool
    let position: WorkspaceFilePreviewView.Position
  }

  let location: Location
  let view: WorkspaceFilePreviewView
  var selectionRevision: UInt64
  var revision: UInt64
  var mode: WorkspaceFileDocument.Mode = .diff
  var expanded = false
  private(set) var token: UInt64 = 0
  private(set) var attempt = UUID()
  var opening = false
  // Retain the last attested anchor through another interruption. It can
  // only request revalidation, never authorize a view or an external open.
  private var revalidating: Point?
  var point: Point? {
    guard token != 0 else { return revalidating }
    return Point(
      location: location, token: token, mode: mode, expanded: expanded,
      position: view.position)
  }

  init(_ location: Location, revision: UInt64, selectionRevision: UInt64) {
    self.location = location
    self.revision = revision
    self.selectionRevision = selectionRevision
    view = WorkspaceFilePreviewView(
      file: location.file, worktree: location.tree, branch: location.branch, canOpen: false)
  }

  private func invalidate() {
    attempt = UUID()
    opening = false
    token = 0
    revalidating = nil
  }

  func beginLoading(returning point: Point?) -> UUID {
    invalidate()
    revalidating = point
    view.setOpenEnabled(false)
    view.showLoading()
    return attempt
  }

  func show(_ document: WorkspaceFileDocument) {
    let position = revalidating?.mode == document.mode ? revalidating?.position : nil
    mode = document.mode
    revalidating = nil
    token = document.token
    view.setOpenEnabled(location.file.available)
    view.show(document, at: position)
  }

  func fail(_ problem: WorkspaceFileIssue) {
    invalidate()
    if problem == .changed || problem == .missing { revision = 0 }
    view.setOpenEnabled(problem.permitsExternalCheck && location.file.available)
    view.showIssue(problem.message, canRefresh: true)
  }
}

extension MainWindow {
  private var readerHasFocus: Bool {
    guard let reading = fileReading, let focus = window.firstResponder as? NSView else {
      return false
    }
    return window.isKeyWindow && isWindowVisible && window.attachedSheet == nil
      && panels.open.isEmpty && focus.isDescendant(of: reading.view)
      && reading.selectionRevision == selectionRevision
  }

  private func isCurrent(_ reading: WorkspaceFileReading, attempt: UUID) -> Bool {
    fileReading === reading && reading.attempt == attempt && reading.location.matches(window: self)
  }

  private func fileWasRemoved(_ reading: WorkspaceFileReading) {
    // A late response must not replace a panel the user has since opened.
    if readerHasFocus {
      closeFile(returnToList: true)
    } else {
      reading.fail(.missing)
    }
  }

  func showFile(
    _ location: WorkspaceFileReading.Location, revision: UInt64,
    returning point: WorkspaceFileReading.Point? = nil
  ) {
    guard location.matches(window: self), workspace != nil else { return }
    // Refresh may replace the document, but it must not collapse a reader
    // or switch a user who was inspecting source back to diff mode.
    let prior = fileReading
    let focus = prior == nil || readerHasFocus
    // Replacing the view after a list refresh is still the same visit.
    // In particular, it cannot supersede a pending history or launch action
    // that has no sheet or popover of its own.
    let reading = WorkspaceFileReading(
      location, revision: revision, selectionRevision: prior?.selectionRevision ?? selectionRevision
    )
    reading.expanded = prior?.expanded ?? point?.expanded ?? false
    reading.mode = point?.mode ?? prior?.mode ?? .diff
    let view = reading.view
    view.onClose = { [weak self, weak reading] in
      guard let self, let reading, self.fileReading === reading else { return }
      self.closeFile(returnToList: true)
    }
    view.onExpand = { [weak self, weak reading] in
      guard let self, let reading, self.fileReading === reading else { return }
      reading.expanded.toggle()
      self.terminalPane.showFile(reading.view, expanded: reading.expanded)
      reading.view.focusReading()
      self.fileReadingChanged()
    }
    view.onMode = { [weak self, weak reading] mode in
      guard let self, let reading, self.fileReading === reading, reading.token != 0 else { return }
      reading.selectionRevision = self.selectionRevision
      self.readFile(reading, mode: mode, previous: reading.point)
    }
    view.onRefresh = { [weak self, weak reading] in
      guard let self, let reading, self.fileReading === reading else { return }
      reading.selectionRevision = self.selectionRevision
      self.refreshFile(reading, returning: nil)
    }
    view.onOpen = { [weak self, weak reading] in
      guard let self, let reading, self.fileReading === reading else { return }
      self.openFileExternally(reading)
    }
    view.onCopyPath = { [weak self, weak reading] in
      guard let self, let reading, self.fileReading === reading,
        location.matches(window: self)
      else { return }
      guard let relative = String(bytes: location.file.path, encoding: .utf8) else {
        reading.view.showFeedback("此路径无法无损转换为文本")
        return
      }
      let path = location.tree + (location.tree.hasSuffix("/") ? "" : "/") + relative
      reading.view.showFeedback(self.copyPreviewPath(path) ? "已拷贝完整路径" : "拷贝失败")
    }

    fileReading = reading
    if let run = location.run, selectedSession?.projectID == location.project {
      recentFiles[run.id] = location
    }
    window.fileReader = view
    terminalPane.showFile(view, expanded: reading.expanded, animated: true)
    if focus { view.focusReading() }
    fileReadingChanged()
    if revision == 0 {
      refreshFile(reading, returning: point)
    } else {
      readFile(reading, mode: reading.mode, previous: point)
    }
  }

  func closeFile(returnToList: Bool) {
    guard let reading = fileReading else { return }
    fileReading = nil
    window.fileReader = nil
    terminalPane.showFile(nil)
    fileReadingChanged()
    if returnToList, reading.location.matches(window: self) {
      openChanges(reading.location.project, returning: reading.location)
      if panels.open[.changes] == nil { restoreTerminalFocusIfNeeded() }
    }
  }

  func restoreFile(_ point: WorkspaceFileReading.Point) {
    guard point.location.matches(window: self) else { return }
    // A sibling checkout can have replaced the project's only cached list.
    // Refetch in the restored run, then attest the result using its old token.
    showFile(point.location, revision: 0, returning: point)
  }

  func reconcileFileReading(in snapshot: WorkspaceSnapshot) {
    if !recentFiles.isEmpty {
      for (id, location) in recentFiles {
        if !snapshot.sessions.contains(where: {
          $0.id == id && WorkspaceSidebarContent.Run($0) == location.run
        }) {
          recentFiles.removeValue(forKey: id)
        }
      }
    }
    guard let reading = fileReading else { return }
    let loc = reading.location
    guard loc.matches(window: self),
      let project = snapshot.projects.first(where: { $0.id == loc.project })
    else {
      closeFile(returnToList: false)
      return
    }
    let git = project.git
    if reading.revision > 0, git.revision == 0 || git.revision > reading.revision {
      // A change elsewhere in the checkout advances the whole list. Keep
      // the reader's position only if the core attests this exact document.
      guard let point = reading.point, git.isReady, git.revision > 0,
        git.worktree?.utf8.elementsEqual(loc.tree.utf8) == true,
        git.cwd?.utf8.elementsEqual(loc.cwd.utf8) == true
      else {
        reading.fail(.changed)
        return
      }
      reading.revision = git.revision
      readFile(reading, mode: reading.mode, previous: point)
    }
  }

  private func readFile(
    _ reading: WorkspaceFileReading, mode: WorkspaceFileDocument.Mode,
    previous: WorkspaceFileReading.Point?
  ) {
    let loc = reading.location
    guard let workspace, loc.matches(window: self) else { return }
    reading.mode = mode
    let attempt = reading.beginLoading(returning: previous)
    workspace.submit(
      .previewChange(
        project: loc.project, revision: reading.revision, path: loc.file.path,
        mode: mode, previous: previous?.token ?? 0)
    ) { [weak self, weak reading] result in
      guard let self, let reading, self.isCurrent(reading, attempt: attempt) else { return }
      guard case .success(.filePreview(let response)) = result else {
        reading.fail(.unavailable)
        return
      }
      switch response {
      case .failure(.missing):
        self.fileWasRemoved(reading)
      case .failure(let problem):
        reading.fail(problem)
      case .success(let document):
        reading.show(document)
      }
    }
  }

  private func refreshFile(
    _ reading: WorkspaceFileReading, returning point: WorkspaceFileReading.Point?
  ) {
    let loc = reading.location
    guard let workspace, loc.matches(window: self) else { return }
    reading.revision = 0
    let attempt = reading.beginLoading(returning: point)
    workspace.submit(.listChanges(loc.project)) { [weak self, weak reading] result in
      guard let self, let reading, self.isCurrent(reading, attempt: attempt) else { return }
      guard case .success(.changes(let project, let list?)) = result, project == loc.project,
        list.revision > 0, list.cwd?.utf8.elementsEqual(loc.cwd.utf8) == true,
        list.worktree?.utf8.elementsEqual(loc.tree.utf8) == true
      else {
        reading.fail(.changed)
        return
      }
      guard let file = list.files.first(where: { $0.id == loc.file.id }) else {
        self.fileWasRemoved(reading)
        return
      }
      let next = WorkspaceFileReading.Location(
        project: project, root: loc.root, cwd: loc.cwd, tree: loc.tree,
        branch: list.branch, file: file, run: loc.run)
      self.showFile(next, revision: list.revision, returning: point)
    }
  }

  private func openFileExternally(_ reading: WorkspaceFileReading) {
    let loc = reading.location
    guard let workspace, !reading.opening, loc.file.available, loc.matches(window: self)
    else { return }
    guard let url = loc.file.url(in: loc.tree) else {
      reading.view.showFeedback("文件名无法无损转换，无法在外部打开")
      return
    }
    let attempt = reading.attempt
    reading.opening = true
    workspace.submit(.checkChange(loc.project, reading.revision, loc.file.path)) {
      [weak self, weak reading] result in
      guard let self, let reading, self.isCurrent(reading, attempt: attempt) else { return }
      reading.opening = false
      guard case .success(.done) = result else {
        reading.fail(.changed)
        return
      }
      Task { [weak self, weak reading] in
        guard let self, let reading, self.isCurrent(reading, attempt: attempt) else { return }
        let opened = await onUtility { NSWorkspace.shared.open(url) }
        if !opened && self.isCurrent(reading, attempt: attempt) {
          reading.view.showFeedback("无法在外部打开")
        }
      }
    }
  }
}
