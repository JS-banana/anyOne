import AppKit
import CAnyoneCore
import SwiftUI

@MainActor
final class MainWindow: NSObject, NSWindowDelegate {
  let window: WorkspaceWindow
  private let split = NSSplitViewController()
  private let sidebarState = SidebarState()
  private lazy var sidebarHost = NSHostingController(
    rootView: WorkspaceSidebar(state: sidebarState))
  private var sidebar: NSSplitViewItem { split.splitViewItems[0] }
  private var sidebarPreferences = SidebarPreferences()
  private var restoringSidebar = false
  private var sidebarCollapseObservation: NSKeyValueObservation?
  private(set) var snapshotValue: WorkspaceSnapshot?
  private(set) var selection: UUID?
  private(set) var selectionRevision: UInt64 = 0
  private(set) var workspace: WorkspaceRuntime?
  var onOpenSettings: (() -> Void)?
  var projectContext: Int64? {
    didSet {
      if projectContext != oldValue { updateTitle() }
    }
  }
  private(set) var terminal: TerminalView?
  private let terminalPane = WorkspaceTerminalPane()
  private(set) var subcallDrawer: WorkspaceSubcallDrawer?
  private var changesPopover: WorkspaceChangesPopover?
  private var quotaPopover: WorkspaceQuotaPopover?
  private let quotaButton = NSButton(title: "额度", target: nil, action: nil)
  private lazy var quotaWidth = quotaButton.widthAnchor.constraint(
    equalToConstant: WorkspaceQuotaPopover.buttonWidth)
  private lazy var historyTrailing = historyButton.trailingAnchor.constraint(
    equalTo: systemMetricsView.leadingAnchor, constant: -8)
  private var historyPopover: WorkspaceHistoryPopover?
  private var historyReopening = false
  private let historyButton = NSButton(
    image: NSImage(systemSymbolName: "clock.arrow.circlepath", accessibilityDescription: "历史会话")!,
    target: nil, action: nil)
  private var expandedGitProjects: Set<Int64> = []
  typealias SubmitSubcallCommand = (WorkspaceRuntime.Command, WorkspaceRuntime.Completion?) -> Void
  private let submitSubcallCommand: SubmitSubcallCommand?
  private var logCommandSender: SubmitSubcallCommand? {
    submitSubcallCommand ?? workspace?.submit(_:completion:)
  }
  private var logFollowRevision: UInt64 = 0
  private let welcome = NSView()
  private let sessionPrompt = NSTextField(labelWithString: "")
  private var focusFailure: WorkspaceError?
  private let addButton = NSButton(title: "添加项目", target: nil, action: nil)
  private var savesSidebar = false
  var visibleSessionIDs: [UUID] { sidebarState.content.visibleSessions }
  private let titleBar = NSHostingView(rootView: WorkspaceTitleBar())
  private let systemMetricsView = WorkspaceSystemMetricsView()
  var titleContent: WorkspaceTitleBarContent { titleBar.rootView.content }
  var displayedSystemMetrics: WorkspaceSnapshot.SystemMetrics { systemMetricsView.metrics }
  private(set) var titleDetail: WorkspaceTitleBarContent.Detail?
  private var countdownTimer: Timer?
  private var mainWindowVisible = false
  private var snapshotTitleNow: Date?
  private let titleClock: () -> Date
  private let rowLabels: [NSTextField]
  private let status: NSTextField

  init(
    size: NSSize, terminal: TerminalView? = nil, instance: WorkspaceInstance = .standard,
    submitSubcallCommand: SubmitSubcallCommand? = nil,
    nativeWindow: WorkspaceWindow? = nil, titleClock: @escaping () -> Date = Date.init
  ) {
    window =
      nativeWindow
      ?? WorkspaceWindow(
        contentRect: NSRect(origin: .zero, size: size),
        styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView],
        backing: .buffered, defer: false)
    status = Self.label("", size: 13, color: .secondaryLabelColor)
    rowLabels = WelcomeState.kinds.map { _ in Self.label("", size: 14) }
    self.terminal = terminal
    self.submitSubcallCommand = submitSubcallCommand
    self.titleClock = titleClock
    super.init()
    window.delegate = self
    window.instance = instance
    titleBar.rootView.instance = instance
    sidebarHost.sizingOptions = []
    titleBar.sizingOptions = []
    titleBar.safeAreaRegions = []
    titleBar.rootView.openQuotas = { [weak self] in self?.toggleQuotas() }
    titleBar.rootView.onDetailChange = { [weak self] detail in
      guard let self, self.titleDetail != detail else { return }
      // Refreshing the host can report the same layout again.
      self.titleDetail = detail
      self.systemMetricsView.setDetail(detail)
      // Use the graph's vacated space in compact mode.
      self.historyTrailing.constant =
        switch detail {
        case .full: -8
        case .compact: WorkspaceSystemMetricsView.graphSpace - 8
        case .minimal: WorkspaceSystemMetricsView.width
        }
      self.quotaWidth.constant = detail == .compact ? 28 : WorkspaceQuotaPopover.buttonWidth
      self.quotaButton.imagePosition = detail == .compact ? .imageOnly : .imageLeading
      self.updateTitle()
    }
    let content = NSViewController()
    let root = Self.pane(color: NSColor(srgbRed: 0.10, green: 0.11, blue: 0.14, alpha: 1))
    content.view = root

    split.splitView.isVertical = true
    split.splitView.dividerStyle = .thin
    let sidebar = NSSplitViewItem(sidebarWithViewController: sidebarHost)
    sidebar.canCollapse = true
    sidebar.canCollapseFromWindowResize = false
    sidebar.minimumThickness = 240
    sidebar.maximumThickness = 420
    // Hold the sidebar across window resizes while yielding to divider drags.
    sidebar.holdingPriority = NSLayoutConstraint.Priority(350)
    sidebar.preferredThicknessFraction = 300 / size.width
    split.addSplitViewItem(sidebar)

    let rows = zip(WelcomeState.kinds, rowLabels).map { kind, value in
      let name = Self.label(kind, size: 14, weight: .semibold)
      name.widthAnchor.constraint(equalToConstant: 72).isActive = true
      value.lineBreakMode = .byTruncatingMiddle
      value.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
      let row = NSStackView(views: [name, value])
      row.alignment = .firstBaseline
      row.spacing = 12
      return row
    }
    let heading = Self.label("欢迎使用 anyOne", size: 28, weight: .semibold)
    let subheading = Self.label("Agent 命令行工具", size: 14, color: .secondaryLabelColor)
    addButton.target = self
    addButton.action = #selector(addProject(_:))
    addButton.bezelStyle = .rounded
    addButton.isHidden = true
    let panel = Self.stack([heading, addButton, subheading] + rows + [status], spacing: 12)
    panel.setCustomSpacing(24, after: addButton)
    if let last = rows.last {
      panel.setCustomSpacing(24, after: last)
    }
    welcome.addSubview(panel)
    NSLayoutConstraint.activate(
      [
        panel.topAnchor.constraint(equalTo: welcome.topAnchor, constant: 48),
        panel.leadingAnchor.constraint(equalTo: welcome.leadingAnchor, constant: 36),
        panel.trailingAnchor.constraint(equalTo: welcome.trailingAnchor, constant: -36),
        // Let all rows use the available width so long paths truncate rather than disappear.
      ] + rows.map { $0.widthAnchor.constraint(equalTo: panel.widthAnchor) })
    let controller = NSViewController()
    controller.view = terminalPane
    split.addSplitViewItem(NSSplitViewItem(viewController: controller))
    terminalPane.setCloseAction(target: self, action: #selector(closeSelectedSession(_:)))
    terminalPane.setRecoverAction(target: self, action: #selector(recoverSelectedSession(_:)))
    terminalPane.install(welcome)
    sessionPrompt.font = .systemFont(ofSize: 14)
    sessionPrompt.textColor = .secondaryLabelColor
    sessionPrompt.alignment = .center
    let prompt = NSView()
    prompt.addSubview(sessionPrompt)
    sessionPrompt.translatesAutoresizingMaskIntoConstraints = false
    NSLayoutConstraint.activate([
      sessionPrompt.centerXAnchor.constraint(equalTo: prompt.centerXAnchor),
      sessionPrompt.centerYAnchor.constraint(equalTo: prompt.centerYAnchor),
    ])
    terminalPane.install(prompt)
    prompt.isHidden = true
    if let terminal {
      terminalPane.install(terminal)
      welcome.isHidden = true
    }

    let topBar = Self.pane(color: NSColor(srgbRed: 0.12, green: 0.13, blue: 0.17, alpha: 1))
    let toggle = NSButton(
      image: NSImage(systemSymbolName: "sidebar.left", accessibilityDescription: "显示或隐藏边栏")!,
      target: self, action: #selector(toggleSidebar(_:)))
    toggle.isBordered = false
    toggle.contentTintColor = .secondaryLabelColor
    toggle.toolTip = "显示或隐藏边栏"
    quotaButton.target = self
    quotaButton.action = #selector(toggleQuotas)
    quotaButton.image = NSImage(
      systemSymbolName: "gauge.with.dots.needle.67percent", accessibilityDescription: nil)
    quotaButton.imagePosition = .imageLeading
    quotaButton.font = .systemFont(ofSize: 11, weight: .medium)
    quotaButton.isBordered = false
    quotaButton.contentTintColor = .secondaryLabelColor
    quotaButton.toolTip = "订阅额度"
    quotaButton.setAccessibilityLabel("订阅额度")
    quotaButton.translatesAutoresizingMaskIntoConstraints = false
    historyButton.target = self
    historyButton.action = #selector(openHistory)
    historyButton.isBordered = false
    historyButton.contentTintColor = .secondaryLabelColor
    historyButton.toolTip = "历史会话（⌘Y）"
    historyButton.setAccessibilityLabel("历史会话")
    titleBar.translatesAutoresizingMaskIntoConstraints = false
    systemMetricsView.translatesAutoresizingMaskIntoConstraints = false
    toggle.translatesAutoresizingMaskIntoConstraints = false
    historyButton.translatesAutoresizingMaskIntoConstraints = false
    topBar.addSubview(titleBar)
    topBar.addSubview(systemMetricsView)
    topBar.addSubview(toggle)
    topBar.addSubview(quotaButton)
    topBar.addSubview(historyButton)
    content.addChild(split)
    root.addSubview(topBar)
    root.addSubview(split.view)
    topBar.translatesAutoresizingMaskIntoConstraints = false
    split.view.translatesAutoresizingMaskIntoConstraints = false
    NSLayoutConstraint.activate([
      topBar.topAnchor.constraint(equalTo: root.topAnchor),
      topBar.leadingAnchor.constraint(equalTo: root.leadingAnchor),
      topBar.trailingAnchor.constraint(equalTo: root.trailingAnchor),
      topBar.heightAnchor.constraint(equalToConstant: 40),
      toggle.leadingAnchor.constraint(equalTo: topBar.leadingAnchor, constant: 79),
      toggle.centerYAnchor.constraint(equalTo: topBar.centerYAnchor),
      toggle.widthAnchor.constraint(equalToConstant: 28),
      toggle.heightAnchor.constraint(equalToConstant: 26),
      titleBar.topAnchor.constraint(equalTo: topBar.topAnchor),
      titleBar.bottomAnchor.constraint(equalTo: topBar.bottomAnchor),
      titleBar.leadingAnchor.constraint(equalTo: topBar.leadingAnchor),
      titleBar.trailingAnchor.constraint(equalTo: topBar.trailingAnchor),
      systemMetricsView.trailingAnchor.constraint(equalTo: topBar.trailingAnchor, constant: -16),
      systemMetricsView.topAnchor.constraint(equalTo: topBar.topAnchor),
      systemMetricsView.bottomAnchor.constraint(equalTo: topBar.bottomAnchor),
      systemMetricsView.widthAnchor.constraint(equalToConstant: WorkspaceSystemMetricsView.width),
      quotaButton.trailingAnchor.constraint(equalTo: historyButton.leadingAnchor, constant: -4),
      quotaButton.centerYAnchor.constraint(equalTo: topBar.centerYAnchor),
      quotaWidth,
      quotaButton.heightAnchor.constraint(equalToConstant: 26),
      historyTrailing,
      historyButton.centerYAnchor.constraint(equalTo: topBar.centerYAnchor),
      historyButton.widthAnchor.constraint(equalToConstant: WorkspaceHistoryPopover.buttonWidth),
      historyButton.heightAnchor.constraint(equalToConstant: 26),
      split.view.topAnchor.constraint(equalTo: topBar.bottomAnchor),
      split.view.bottomAnchor.constraint(equalTo: root.bottomAnchor),
      split.view.leadingAnchor.constraint(equalTo: root.leadingAnchor),
      split.view.trailingAnchor.constraint(equalTo: root.trailingAnchor),
    ])

    window.title = instance.title("anyOne")
    window.titleVisibility = .hidden
    window.titlebarAppearsTransparent = true
    window.appearance = NSAppearance(named: .darkAqua)
    window.isReleasedWhenClosed = false
    window.contentViewController = content
    if let terminal { window.initialFirstResponder = terminal }
    window.setContentSize(size)
    root.layoutSubtreeIfNeeded()
    split.splitView.setPosition(sidebarPreferences.width, ofDividerAt: 0)
    sidebarHost.rootView.toggleProject = { [weak self] id in self?.toggleProject(id) }
    sidebarHost.rootView.addProject = { [weak self] in self?.addProject(nil) }
    sidebarHost.rootView.newSession = { [weak self] id in self?.projectPlus(id) }
    sidebarHost.rootView.newTerminal = { [weak self] id in self?.newTerminal(in: id) }
    sidebarHost.rootView.removeProject = { [weak self] id in self?.removeProject(id) }
    sidebarHost.rootView.selectSession = { [weak self] id in self?.selectSession(id) }
    sidebarHost.rootView.renameSession = { [weak self] id in self?.renameSession(id) }
    sidebarHost.rootView.closeSession = { [weak self] id in self?.closeSession(id) }
    sidebarHost.rootView.openSubcall = { [weak self] call in self?.openSubcall(call) }
    sidebarHost.rootView.openChanges = { [weak self] id in self?.openChanges(id) }
    sidebarHost.rootView.restartDaemon = { [weak self] in self?.confirmDaemonRestart() }
    sidebarHost.rootView.openSettings = { [weak self] in self?.openSettings() }
    window.handleLogEscape = { [weak self] in self?.dismissFocusedSubcallDrawer() == true }
    window.handlePopoverKey = { [weak self] event in
      if let popover = self?.quotaPopover, event.keyCode == 53,
        event.modifierFlags.intersection([.command, .control, .option, .shift]).isEmpty
      {
        popover.close()
        return true
      }
      if let history = self?.historyPopover { return history.handle(event) }
      return self?.changesPopover?.state.handle(event) == true
    }
    sidebarState.onSubcallTick = { [weak self] now in self?.subcallDrawer?.refreshTime(now) }
    NotificationCenter.default.addObserver(
      self, selector: #selector(sidebarResized),
      name: NSSplitView.didResizeSubviewsNotification, object: split.splitView)
    sidebarCollapseObservation = sidebar.observe(\.isCollapsed) { [weak self] _, _ in
      MainActor.assumeIsolated {
        self?.updateSubcallObservation()
        self?.updateTimeRefresh()
      }
    }
    update(WelcomeState())
  }

  private func updateTitle() {
    let now = snapshotTitleNow ?? titleClock()
    let content = WorkspaceTitleBarContent(
      project: currentProject, session: selectedSession,
      quotas: snapshotValue?.quotas ?? [], now: now)
    if titleBar.rootView.content != content { titleBar.rootView.content = content }
    quotaPopover?.receive(quotaContent(now: now))
    scheduleCountdown(now: now)
  }

  private func quotaContent(now: Date) -> WorkspaceQuotaContent {
    WorkspaceQuotaContent(session: selectedSession, quotas: snapshotValue?.quotas ?? [], now: now)
  }

  @objc func toggleQuotas() {
    if let quotaPopover {
      quotaPopover.close()
      return
    }
    historyPopover?.close()
    changesPopover?.close()
    let now = snapshotTitleNow ?? titleClock()
    let panel = WorkspaceQuotaPopover(quotaContent(now: now))
    quotaPopover = panel
    panel.onDismiss = { [weak self, weak panel] in
      guard let self, self.quotaPopover === panel else { return }
      self.quotaPopover = nil
      self.scheduleCountdown()
      if let terminal = self.terminal, !terminal.isHidden, !terminal.failed {
        self.window.makeFirstResponder(terminal)
      }
    }
    panel.show(from: quotaButton)
    scheduleCountdown(now: now)
  }

  private func scheduleCountdown(now: Date? = nil) {
    let display = titleDetail ?? .full
    let titleRefresh = titleContent.session?.nextRefresh(for: display, now: now ?? titleClock())
    guard snapshotTitleNow == nil, mainWindowVisible,
      let refresh = [titleRefresh, quotaPopover?.nextExpiration].compactMap({ $0 }).min()
    else {
      countdownTimer?.invalidate()
      countdownTimer = nil
      return
    }
    if countdownTimer?.fireDate == refresh { return }
    countdownTimer?.invalidate()
    let timer = Timer(fire: refresh, interval: 0, repeats: false) { [weak self] _ in
      MainActor.assumeIsolated {
        self?.countdownTimer = nil
        self?.updateTitle()
      }
    }
    countdownTimer = timer
    RunLoop.main.add(timer, forMode: .common)
  }

  func update(_ state: WelcomeState) {
    for (label, text) in zip(rowLabels, state.rows) {
      label.stringValue = text
    }
    status.stringValue = state.phase.text
  }

  func snapshotPNG() -> Data? {
    guard let view = window.contentView else { return nil }
    return UISnapshot.png(for: view)
  }

  func snapshotSidebarPNG(width: CGFloat, contrast: ColorSchemeContrast? = nil) -> Data? {
    sidebarHost.rootView.previewContrast = contrast
    sidebarPreferences.width = width
    restoreSidebarWidth()
    window.contentView?.layoutSubtreeIfNeeded()
    return UISnapshot.png(for: sidebarHost.view)
  }

  func showSnapshot(
    _ snapshot: WorkspaceSnapshot, selected: UUID?, collapsed: Set<Int64>, now: Date,
    expandedSubcalls: Set<UUID> = [], preview: NSView?
  ) {
    setSidebarPreferences(SidebarPreferences(collapsed: collapsed), persist: false)
    sidebarState.canManage = true
    sidebarState.now = now
    sidebarState.subcallNow = now
    snapshotTitleNow = now
    sidebarState.expandedSubcalls = expandedSubcalls
    addButton.isHidden = false
    selection = selected
    updateWorkspace(snapshot)
    if let preview { terminalPane.install(preview) }
  }

  func showSnapshotLog(for call: WorkspaceSnapshot.Subcall, text: String, stopped: Bool = false) {
    openSubcall(call)
    guard let drawer = subcallDrawer, let stream = drawer.streams.first else { return }
    drawer.select(stream)
    window.contentView?.layoutSubtreeIfNeeded()
    drawer.followCompleted(.success(.done))
    drawer.receive(.init(id: call.id, stream: stream, reset: true, text: text))
    if stopped {
      drawer.receive(
        .init(id: call.id, stream: stream, reset: false, text: "", stopReason: .fileReplaced))
    }
  }

  func setVersion(_ version: String) {
    if sidebarState.version != version { sidebarState.version = version }
  }

  func setSidebarPreferences(_ preferences: SidebarPreferences, persist: Bool) {
    sidebarPreferences = preferences
    savesSidebar = persist && window.instance == .standard
    restoreSidebarWidth()
    updateSidebar()
  }

  func connect(_ workspace: WorkspaceRuntime) {
    self.workspace = workspace
    if mainWindowVisible { workspace.submit(.setWindowVisible(true)) }
    window.handleShortcut = { [weak self] action in self?.perform(action) == true }
    sidebarState.canManage = true
    addButton.isHidden = false
    let terminal = TerminalView(workspace: workspace)
    terminal.isHidden = true
    terminalPane.install(terminal)
    self.terminal = terminal
    terminal.onFocusFailure = { [weak self] id, error in
      guard let self, self.selection == id else { return }
      self.focusFailure = error
      self.updateSessionBanner()
    }
    terminal.onWorkspaceStatusChanged = { [weak self] in self?.updateSessionBanner() }
    workspace.onDaemonCompatibilityChanged = { [weak self] in self?.updateSessionBanner() }
    workspace.onSubcallLog = { [weak self] log in self?.subcallDrawer?.receive(log) }
    workspace.onSubcallTimeline = { [weak self] view in self?.subcallDrawer?.receive(view) }
    workspace.onSystemMetrics = { [weak self] metrics in self?.updateSystemMetrics(metrics) }
    _ = workspace.observe { [weak self] snapshot in self?.updateWorkspace(snapshot) }
    if let snapshot = workspace.snapshot {
      updateWorkspace(snapshot)
    } else {
      updateSessionBanner()
    }
  }

  func updateSystemMetrics(_ metrics: WorkspaceSnapshot.SystemMetrics) {
    snapshotValue?.system = metrics
    var displayed = metrics
    if workspace != nil, !mainWindowVisible { displayed.cpuHistory = [] }
    systemMetricsView.update(displayed)
  }

  func updateWorkspace(_ snapshot: WorkspaceSnapshot) {
    let previous = snapshotValue
    let preferredProject = selectedSession?.projectID
    snapshotValue = snapshot
    updateSystemMetrics(snapshot.system)
    if let project = changesPopover?.state.project,
      !snapshot.projects.contains(where: { $0.id == project })
    {
      changesPopover?.close()
    }
    if selection != nil, selectedSession == nil {
      selection = nil
      focusFailure = nil
      terminal?.bind(to: nil)
    }
    updateWorkspacePresentation()
    sidebarState.observeSubcalls(in: snapshot, after: previous)
    if let history = historyPopover,
      previous?.historyRevision != snapshot.historyRevision
        || previous?.projects.map(\.name) != snapshot.projects.map(\.name)
        || preferredProject != selectedSession?.projectID
    {
      history.state.search(history.state.filter)
    }
    guard let drawer = subcallDrawer else { return }
    guard
      let call = snapshot.subcallsBySession[drawer.call.session]?.first(where: {
        $0.id == drawer.call.id
      })
    else {
      closeSubcallDrawer(restoreFocus: subcallDrawerHasFocus)
      return
    }
    guard call != drawer.call else { return }
    drawer.update(call, now: sidebarState.subcallNow)
    let stream =
      drawer.stream.flatMap { drawer.streams.contains($0) ? $0 : nil } ?? drawer.streams.first
    if drawer.timeline == nil, drawer.stream != stream { followSubcallLog(stream) }
    updateTimeRefresh()
  }

  static func daemonRestartAlert(
    aliveSessions: Int, instance: WorkspaceInstance = .standard
  ) -> NSAlert {
    let alert = NSAlert()
    alert.messageText = instance.title("更新守护进程？")
    alert.informativeText = "将结束 \(aliveSessions) 个运行中的会话（Agent 进程会退出）。点开会话时会按原对话恢复。"
    alert.alertStyle = .warning
    let cancel = alert.addButton(withTitle: "取消")
    cancel.keyEquivalent = "\r"
    let update = alert.addButton(withTitle: "更新")
    update.hasDestructiveAction = true
    return alert
  }

  private func confirmDaemonRestart() {
    guard let snapshot = snapshotValue, snapshot.daemonOutdated, !snapshot.daemonUpdating,
      snapshot.daemonAliveSessionsValid,
      !sidebarState.daemonRestartRequested, let workspace, window.attachedSheet == nil
    else { return }

    let alert = Self.daemonRestartAlert(
      aliveSessions: snapshot.daemonAliveSessions, instance: window.instance)
    alert.beginSheetModal(for: window) { [weak self] response in
      guard let self, response == .alertSecondButtonReturn else { return }
      self.sidebarState.daemonRestartRequested = true
      workspace.submit(
        .restartDaemon(
          generation: snapshot.daemonGeneration, aliveSessions: snapshot.daemonAliveSessions)
      ) { [weak self] result in
        guard let self else { return }
        self.sidebarState.daemonRestartRequested = false
        if case .failure(let error) = result {
          self.showCommandError("无法更新守护进程", error.message)
        }
      }
    }
  }

  func openSubcall(_ requested: WorkspaceSnapshot.Subcall) {
    guard
      let call = snapshotValue?.subcallsBySession[requested.session]?.first(where: {
        $0.id == requested.id
      })
    else { return }
    if subcallDrawer?.call.id == call.id {
      subcallDrawer?.focus()
      return
    }
    let drawer = WorkspaceSubcallDrawer(call: call, now: sidebarState.subcallNow)
    drawer.onClose = { [weak self] in self?.closeSubcallDrawer() }
    drawer.onStream = { [weak self] stream in self?.followSubcallLog(stream) }
    drawer.onTimeline = { [weak self] in self?.followSubcallTimeline() }
    drawer.onNewSession = { [weak self] sender in
      guard let self, self.window.attachedSheet == nil, let call = self.subcallDrawer?.call,
        let menu = self.profileMenu(for: call)
      else { return }
      menu.popUp(positioning: nil, at: NSPoint(x: 0, y: sender.bounds.minY - 3), in: sender)
    }
    subcallDrawer = drawer
    sidebarState.viewedSubcallID = call.id
    terminalPane.showDrawer(drawer)
    if call.agentKind == "codex" {
      followSubcallTimeline()
    } else {
      followSubcallLog(drawer.streams.first)
    }
    updateTimeRefresh()
    drawer.focus()
  }

  private func followSubcallTimeline() {
    guard let drawer = subcallDrawer else { return }
    logFollowRevision &+= 1
    drawer.selectTimeline(subscription: logFollowRevision)
    startSubcallFollow(.followSubcallTimeline(drawer.call.id, logFollowRevision))
  }

  private func followSubcallLog(_ stream: WorkspaceSubcallStream?) {
    guard let drawer = subcallDrawer else { return }
    logFollowRevision &+= 1
    drawer.select(stream)
    guard let stream else {
      stopSubcallFollow(revision: logFollowRevision)
      return
    }
    startSubcallFollow(.followSubcallLog(drawer.call.id, stream))
  }

  private func startSubcallFollow(_ command: WorkspaceRuntime.Command) {
    let revision = logFollowRevision
    logCommandSender?(command) { [weak self] result in
      guard let self, self.logFollowRevision == revision else { return }
      self.subcallDrawer?.followCompleted(result)
      if case .failure = result { self.stopSubcallFollow(revision: revision) }
    }
  }

  private func stopSubcallFollow(revision: UInt64) {
    logCommandSender?(.stopSubcallLog) { [weak self] result in
      guard case .failure(let error) = result, error.status == AnyoneQueueFull.rawValue else {
        return
      }
      DispatchQueue.main.asyncAfter(deadline: .now() + .milliseconds(100)) { [weak self] in
        guard let self, self.logFollowRevision == revision else { return }
        self.stopSubcallFollow(revision: revision)
      }
    }
  }

  private var subcallDrawerHasFocus: Bool {
    guard let drawer = subcallDrawer, let responder = window.firstResponder as? NSView else {
      return false
    }
    return responder === drawer || responder.isDescendant(of: drawer)
  }

  private func dismissFocusedSubcallDrawer() -> Bool {
    guard let drawer = subcallDrawer, drawer.window === window, isWindowVisible,
      !drawer.isHiddenOrHasHiddenAncestor, !drawer.visibleRect.isEmpty, subcallDrawerHasFocus
    else { return false }
    closeSubcallDrawer()
    return true
  }

  private func closeSubcallDrawer(restoreFocus: Bool = true) {
    guard subcallDrawer != nil else { return }
    subcallDrawer = nil
    sidebarState.viewedSubcallID = nil
    terminalPane.showDrawer(nil)
    logFollowRevision &+= 1
    stopSubcallFollow(revision: logFollowRevision)
    if restoreFocus, let terminal, !terminal.isHidden, !terminal.failed {
      window.makeFirstResponder(terminal)
    }
    updateTimeRefresh()
  }

  @discardableResult
  func advanceSelectionRevision() -> UInt64 {
    selectionRevision &+= 1
    return selectionRevision
  }

  func selectSession(_ id: UUID, userInitiated: Bool = true, confirmRecovery: Bool = false) {
    guard let session = snapshotValue?.sessions.first(where: { $0.id == id }) else { return }
    let previousProject = selectedSession?.projectID
    if userInitiated { advanceSelectionRevision() }
    if selection != id { closeSubcallDrawer(restoreFocus: false) }
    let retry =
      terminal?.hasUsableWorkspaceBinding == false
      && WorkspacePresentation.canReattach(session)
    if selection != id || focusFailure != nil || retry
      || (userInitiated && session.lifecycle == AnyoneDormant.rawValue)
    {
      selection = id
      projectContext = session.projectID
      focusFailure = nil
      terminal?.bind(to: id, confirmRecovery: confirmRecovery)
      updateWorkspacePresentation()
      if let history = historyPopover, previousProject != session.projectID {
        history.state.search(history.state.filter)
      }
    }
    if let terminal, !terminal.failed { window.makeFirstResponder(terminal) }
  }

  func revealProject(_ id: Int64) {
    if sidebarPreferences.collapsed.contains(id) { toggleProject(id) }
  }

  private func updateWorkspacePresentation() {
    let session = selectedSession
    updateTitle()
    let hasProjects = snapshotValue?.projects.isEmpty == false
    if welcome.isHidden != hasProjects { welcome.isHidden = hasProjects }
    let hideTerminal = session == nil
    if let terminal, terminal.isHidden != hideTerminal { terminal.isHidden = hideTerminal }
    let hidePrompt = !hasProjects || session != nil
    if let prompt = sessionPrompt.superview, prompt.isHidden != hidePrompt {
      prompt.isHidden = hidePrompt
    }
    let prompt =
      snapshotValue?.sessions.isEmpty == true ? "⌘T 新建终端，或点项目右侧的 + 选择预设" : "选择一个会话"
    if sessionPrompt.stringValue != prompt { sessionPrompt.stringValue = prompt }
    updateSessionBanner()
    updateSidebar()
  }

  private func updateSessionBanner() {
    let session = selectedSession
    let banner =
      if let failure = terminal?.workspaceFailure {
        WorkspacePresentation.Banner(
          text: failure, canClose: session.map(WorkspacePresentation.isExited) == true)
      } else {
        WorkspacePresentation.banner(
          for: session,
          failure: workspace?.daemonIncompatible == true
            && focusFailure?.status == AnyoneDaemonIncompatible.rawValue ? nil : focusFailure,
          notice: terminal?.sessionNotice)
      }
    if workspace?.daemonIncompatible == true {
      let message = "守护进程版本不兼容。结束旧会话或重启机器后重试。"
      terminalPane.show(
        WorkspacePresentation.Banner(
          text: banner.map { "\($0.text) · \(message)" } ?? message,
          canClose: banner?.canClose ?? false, canRecover: banner?.canRecover ?? false))
    } else {
      terminalPane.show(banner)
    }
  }

  func stop() async {
    setWindowVisibility(false)
    closeSubcallDrawer(restoreFocus: false)
    sidebarState.stopTimeRefresh()
    if let terminal {
      await withCheckedContinuation { done in terminal.stop { done.resume() } }
    }
  }

  func updateSubcallObservation() {
    guard NSApp?.isActive == true, window.isKeyWindow, isWindowVisible, !sidebar.isCollapsed,
      let selected = selectedSession, !sidebarPreferences.collapsed.contains(selected.projectID)
    else {
      sidebarState.watchSubcalls(of: nil)
      return
    }
    sidebarState.watchSubcalls(of: selected)
  }

  private func updateSidebar() {
    updateSubcallObservation()
    let updated = WorkspaceSidebarContent(
      snapshot: snapshotValue, collapsed: sidebarPreferences.collapsed, selected: selection)
    if sidebarState.content != updated {
      sidebarState.content = updated
      updateTimeRefresh()
    }
    if let workspace {
      let expanded = updated.groups.filter { !$0.collapsed }.map(\.id)
      let added = expanded.filter { !expandedGitProjects.contains($0) }
      expandedGitProjects = Set(expanded)
      if !added.isEmpty { workspace.submit(.refreshGit(added)) }
    }
  }

  private func toggleProject(_ id: Int64) {
    if selectedSession == nil { projectContext = id }
    if sidebarPreferences.collapsed.remove(id) == nil {
      sidebarPreferences.collapsed.insert(id)
    }
    if savesSidebar { SidebarPreferences.save(collapsed: sidebarPreferences.collapsed) }
    updateSidebar()
  }

  @objc func toggleSidebar(_ sender: Any?) {
    restoringSidebar = true
    sidebar.isCollapsed.toggle()
    if !sidebar.isCollapsed {
      restoreSidebarWidth()
      sidebarState.focusRequest &+= 1
    }
    restoringSidebar = false
  }

  private func restoreSidebarWidth() {
    restoringSidebar = true
    defer { restoringSidebar = false }
    split.view.layoutSubtreeIfNeeded()
    split.splitView.setPosition(sidebarPreferences.width, ofDividerAt: 0)
  }

  @objc private func sidebarResized() {
    guard !restoringSidebar, !sidebar.isCollapsed, window.isVisible else { return }
    let width = sidebarHost.view.frame.width
    guard (240...420).contains(width), width != sidebarPreferences.width else { return }
    sidebarPreferences.width = width
    if savesSidebar { SidebarPreferences.save(width: width) }
  }

  func windowDidBecomeKey(_ notification: Notification) { updateSubcallObservation() }
  func windowDidResignKey(_ notification: Notification) { sidebarState.watchSubcalls(of: nil) }
  func windowDidChangeOcclusionState(_ notification: Notification) { updateWindowVisibility() }
  func windowDidMiniaturize(_ notification: Notification) { updateWindowVisibility() }
  func windowDidDeminiaturize(_ notification: Notification) { updateWindowVisibility() }

  func windowWillClose(_ notification: Notification) {
    setWindowVisibility(false)
    quotaPopover?.close()
    changesPopover?.close()
    historyPopover?.close()
    closeSubcallDrawer(restoreFocus: false)
    sidebarState.stopTimeRefresh()
  }

  func updateWindowVisibility() {
    setWindowVisibility(isWindowVisible)
    updateSubcallObservation()
    updateTimeRefresh()
  }

  private func setWindowVisibility(_ visible: Bool) {
    guard visible != mainWindowVisible else { return }
    mainWindowVisible = visible
    workspace?.submit(.setWindowVisible(visible))
    if visible {
      updateTitle()
    } else {
      if let metrics = snapshotValue?.system { updateSystemMetrics(metrics) }
      scheduleCountdown()
    }
  }

  private func updateTimeRefresh() {
    sidebarState.updateTimeRefresh(
      windowVisible: isWindowVisible, sidebarVisible: !sidebar.isCollapsed,
      runningDrawer: subcallDrawer?.call.isRunning == true)
  }

  private var isWindowVisible: Bool {
    window.isVisible && !window.isMiniaturized && NSApp?.isHidden != true
      && window.occlusionState.contains(.visible)
  }

  private static func pane(color: NSColor) -> NSView {
    let view = NSView()
    view.wantsLayer = true
    view.layer?.backgroundColor = color.cgColor
    return view
  }

  private static func label(
    _ text: String, size: CGFloat, weight: NSFont.Weight = .regular, color: NSColor = .labelColor
  ) -> NSTextField {
    let label = NSTextField(labelWithString: text)
    label.font = .systemFont(ofSize: size, weight: weight)
    label.textColor = color
    return label
  }

  private static func stack(_ views: [NSView], spacing: CGFloat) -> NSStackView {
    let stack = NSStackView(views: views)
    stack.orientation = .vertical
    stack.alignment = .leading
    stack.spacing = spacing
    stack.translatesAutoresizingMaskIntoConstraints = false
    return stack
  }
}

extension MainWindow {
  var selectedGitProject: WorkspaceSnapshot.Project? {
    guard let project = selectedSession?.projectID else { return nil }
    return snapshotValue?.projects.first {
      $0.id == project && $0.git.state != AnyoneGitNotRepository.rawValue
    }
  }

  func refreshVisibleGitProjects() {
    guard let workspace, window.isVisible, !window.isMiniaturized, !sidebar.isCollapsed else {
      return
    }
    let visible = sidebarState.content.groups.filter {
      !$0.collapsed && visibleGitAnchor($0.id) != nil
    }
    .map(\.id)
    if !visible.isEmpty { workspace.submit(.refreshGit(visible)) }
  }

  func openChanges(_ id: Int64) {
    guard let workspace, let container = window.contentView,
      let project = snapshotValue?.projects.first(where: { $0.id == id }),
      project.git.state != AnyoneGitNotRepository.rawValue
    else { return }
    if changesPopover?.state.project == id { return }
    quotaPopover?.close()
    historyPopover?.close()
    changesPopover?.close()
    let changes = WorkspaceChangesPopover(project: id, name: project.name)
    changesPopover = changes
    changes.onDismiss = { [weak self, weak changes] in
      guard let self, self.changesPopover === changes else { return }
      self.changesPopover = nil
      if let terminal = self.terminal, !terminal.isHidden, !terminal.failed {
        self.window.makeFirstResponder(terminal)
      }
    }
    changes.state.onOpen = { [weak self, weak changes] file in
      changes?.close()
      Task { [weak self] in
        let opened = await onUtility { NSWorkspace.shared.open(file.url(in: project.root)) }
        if !opened {
          self?.showCommandError("无法打开文件", "\(project.name) · \(file.displayPath)")
        }
      }
    }

    if let anchor = visibleGitAnchor(id), !sidebar.isCollapsed {
      let visible = anchor.visibleRect
      let row = NSRect(
        x: visible.minX, y: visible.minY, width: visible.width,
        height: min(visible.height, WorkspaceGitSummaryRow.height))
      changes.show(relativeTo: row, of: anchor)
    } else {
      let top = NSRect(x: 12, y: container.bounds.maxY - 86, width: 1, height: 28)
      changes.show(relativeTo: top, of: container)
    }
    workspace.submit(.cachedChanges(id)) { [weak changes] result in
      if case .success(.changes(id, let list)) = result {
        changes?.receive(list, finished: false)
      }
    }
    workspace.submit(.listChanges(id)) { [weak changes] result in
      if case .success(.changes(id, let list)) = result {
        changes?.receive(list, finished: true)
      } else {
        changes?.receive(nil, finished: true)
      }
    }
  }

  private func visibleGitAnchor(_ id: Int64) -> NSView? {
    guard let view = sidebarState.projectAnchors.object(forKey: NSNumber(value: id)),
      view.window === window, !view.visibleRect.isEmpty
    else { return nil }
    return view
  }

  var historyHasKeyWindow: Bool { historyPopover?.isKeyWindow == true }
  var canReopenLatest: Bool { snapshotValue?.hasArchivedSessions == true && !historyReopening }

  @objc func openHistory() {
    guard let workspace else { return }
    if let historyPopover {
      historyPopover.focusSearch()
      return
    }
    changesPopover?.close()
    quotaPopover?.close()
    let history = WorkspaceHistoryPopover()
    historyPopover = history
    history.onDismiss = { [weak self, weak history] in
      guard let self, self.historyPopover === history else { return }
      self.historyPopover = nil
      if let terminal = self.terminal, !terminal.isHidden, !terminal.failed {
        self.window.makeFirstResponder(terminal)
      }
    }
    history.state.onQuery = { [weak self, weak workspace] filter, completion in
      workspace?.submit(
        .listHistory(preferredProject: self?.selectedSession?.projectID, filter: filter),
        completion: completion)
    }
    history.state.onOpen = { [weak self] id in self?.reopenSession(id) }
    history.show(from: historyButton)
    history.state.search("")
  }

  func reopenSession(_ id: UUID?) {
    guard let workspace, !historyReopening else { return }
    historyReopening = true
    historyPopover?.state.setReopenError(nil)
    let revision = advanceSelectionRevision()
    workspace.submit(.reopenSession(id)) { [weak self] result in
      guard let self else { return }
      self.historyReopening = false
      switch result {
      case .success(.session(let id)):
        self.historyPopover?.close()
        guard self.selectionRevision == revision, self.window.isVisible,
          let project = self.snapshotValue?.sessions.first(where: { $0.id == id })?.projectID
        else { return }
        self.revealProject(project)
        self.selectSession(id)
      case .failure(let error):
        guard self.window.isVisible else { return }
        if self.historyPopover == nil { self.openHistory() }
        self.historyPopover?.state.setReopenError(error)
      default: break
      }
    }
  }

  func snapshotHistoryPNG(_ rows: [WorkspaceHistoryRow], now: Date) -> Data? {
    guard let container = window.contentView else { return nil }
    let state = WorkspaceHistoryState(now: now)
    state.receive(rows)
    let view = WorkspaceHistoryContent(state: state)
    view.wantsLayer = true
    view.layer?.backgroundColor = NSColor(srgbRed: 0.15, green: 0.16, blue: 0.20, alpha: 1).cgColor
    view.layer?.borderWidth = 1
    view.layer?.borderColor = NSColor.white.withAlphaComponent(0.16).cgColor
    view.layer?.cornerRadius = 10
    view.layer?.shadowOpacity = 0.4
    view.layer?.shadowRadius = 10
    container.layoutSubtreeIfNeeded()
    let anchor = container.convert(historyButton.bounds, from: historyButton)
    let size = view.contentSize
    view.frame = NSRect(
      x: min(max(8, anchor.midX - size.width / 2), container.bounds.maxX - size.width - 8),
      y: max(8, anchor.minY - size.height - 6),
      width: size.width, height: size.height)
    container.addSubview(view, positioned: .above, relativeTo: nil)
    defer { view.removeFromSuperview() }
    return snapshotPNG()
  }

  func snapshotChangesPNG(project: Int64, list: WorkspaceGitChanges) -> Data? {
    guard let container = window.contentView,
      let name = snapshotValue?.projects.first(where: { $0.id == project })?.name
    else { return nil }
    let state = WorkspaceChangesState(project: project, name: name)
    state.receive(list, finished: true)
    let view = NSHostingView(rootView: WorkspaceChangesView(state: state))
    view.wantsLayer = true
    view.layer?.backgroundColor = NSColor(srgbRed: 0.15, green: 0.16, blue: 0.20, alpha: 1).cgColor
    view.layer?.borderWidth = 1
    view.layer?.borderColor = NSColor.white.withAlphaComponent(0.16).cgColor
    view.layer?.cornerRadius = 10
    view.layer?.shadowOpacity = 0.4
    view.layer?.shadowRadius = 10
    let height = WorkspaceChangesView.height(for: list)
    let y =
      visibleGitAnchor(project).map { container.convert($0.bounds, from: $0).midY }
      ?? container.bounds.maxY - 170
    view.frame = NSRect(
      x: sidebarHost.view.frame.width + 8, y: max(8, y - height / 2),
      width: WorkspaceChangesView.width, height: height)
    container.addSubview(view, positioned: .above, relativeTo: nil)
    defer { view.removeFromSuperview() }
    return snapshotPNG()
  }
}
