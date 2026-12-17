import AppKit
import CAnyoneCore
import SwiftUI

@MainActor
final class MainWindow: NSObject, NSWindowDelegate {
  let window: WorkspaceWindow
  private let split = NSSplitViewController()
  private let sidebarState = SidebarState()
  private let companion = CompanionGuide()
  private var companionPopover: CompanionPopover?
  private var activityPopover: WorkspaceActivityPopover?
  private weak var activityAnchor: NSView?
  private weak var sidebarActivityAnchor: NSView?
  private var activityOrigin: (id: UUID, core: UInt64)?
  private var noticeTask: Task<Void, Never>?
  private var noticeRevision: UInt64 = 0
  private var displayedRecapDay: UInt32?
  private var resumeBridge: Task<Void, Never>?
  private lazy var sidebarHost = NSHostingController(
    rootView: WorkspaceSidebar(state: sidebarState))
  private var sidebar: NSSplitViewItem { split.splitViewItems[0] }
  private var sidebarPreferences = SidebarPreferences()
  private(set) var appearancePreferences = AppearancePreferences()
  private(set) var terminalFont = TerminalFont.standard
  var onTerminalFontChanged: ((TerminalFont) -> Void)?
  private var restoringSidebar = false
  private var sidebarTarget: Bool?
  private var sidebarCollapseObservation: NSKeyValueObservation?
  private(set) var snapshotValue: WorkspaceSnapshot?
  private var directoryChecks = WorkspaceDirectoryChecks()
  private(set) var selection: UUID?
  private(set) var selectionRevision: UInt64 = 0
  private(set) var workspace: WorkspaceRuntime?
  var onOpenSettings: ((SettingsDestination) -> Void)?
  var projectContext: Int64? {
    didSet {
      if projectContext != oldValue {
        updateTitle()
        updateWelcome()
      }
    }
  }
  private(set) var terminal: TerminalView?
  private let terminalPane = WorkspaceTerminalPane()
  var agentEnd: AgentEnd? { terminalPane.agentEnd }
  var pendingContinuations = Set<WorkspaceSnapshot.FinishedRun>()
  private(set) var subcallDrawer: WorkspaceSubcallDrawer?
  private var changesPopover: WorkspaceChangesPopover?
  private var launchPopover: LaunchPopover?
  private var quotaPopover: WorkspaceQuotaPopover?
  private weak var quotaAnchor: NSView?
  private weak var pathAnchor: NSView?
  private let toggle = NSButton(
    image: NSImage(systemSymbolName: "sidebar.left", accessibilityDescription: "显示或隐藏边栏")!,
    target: nil, action: nil)
  private var historyPopover: WorkspaceHistoryPopover?
  private var shortcutGuide: WorkspaceShortcutPopover?
  private weak var guideButton: NSView?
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
  private let welcome = NSHostingView(rootView: WorkspaceWelcome())
  private(set) weak var welcomePresetButton: NSView?
  private var focusFailure: WorkspaceError?
  private var savesSidebar = false
  var visibleSessionIDs: [UUID] { sidebarState.content.visibleSessions }
  private let titleBar = NSHostingView(rootView: WorkspaceTitleBar())
  let findBar = TerminalFindBar()
  private let systemMetricsView = WorkspaceSystemMetricsView()
  var titleContent: WorkspaceTitleBarContent { titleBar.rootView.content }
  var displayedSystemMetrics: WorkspaceSnapshot.SystemMetrics { systemMetricsView.metrics }
  private(set) var titleDetail: WorkspaceTitleBarContent.Detail = .minimal
  var autoArchive: Bool { sidebarPreferences.autoArchive }
  var showsSystemMetrics: Bool { sidebarPreferences.systemMetrics }
  var quotaPreferences: QuotaPreferences { sidebarPreferences.quotas }
  var showsCompanion: Bool { sidebarPreferences.showsCompanion }
  var companionMotion: Bool { sidebarPreferences.companionMotion }
  var onCompanionMotionChanged: ((Bool) -> Void)?
  private var expirationTimer: Timer?
  private var mainWindowVisible = false
  private var snapshotTitleNow: Date?
  private let titleClock: () -> Date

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
    titleBar.rootView.openNotice = { [weak self] in self?.openNotice() }
    titleBar.rootView.openActivity = { [weak self] in self?.toggleActivity() }
    titleBar.rootView.goBack = { [weak self] in self?.returnFromActivity() }
    titleBar.rootView.openFind = { [weak self] in self?.openFind() }
    findBar.onDismiss = { [weak self] in self?.titleBar.rootView.searching = false }
    titleBar.rootView.registerActivity = { [weak self] in self?.activityAnchor = $0 }
    titleBar.rootView.openPath = { [weak self] in self?.showPathMenu() }
    titleBar.rootView.registerPath = { [weak self] in self?.pathAnchor = $0 }
    titleBar.rootView.openQuotas = { [weak self] in self?.toggleQuotas() }
    titleBar.rootView.registerQuotas = { [weak self] in self?.quotaAnchor = $0 }
    systemMetricsView.setDetail(.minimal)
    titleBar.rootView.onDetailChange = { [weak self] detail in
      guard let self, self.titleDetail != detail else { return }
      let wasShown = self.titleDetail != .minimal
      self.titleDetail = detail
      self.systemMetricsView.setDetail(detail)
      if wasShown != (detail != .minimal) {
        self.workspace?.submit(.setSystemMetrics(detail != .minimal))
      }
    }
    let content = NSViewController()
    let root = ThemePane(Theme.surface)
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

    welcome.sizingOptions = []
    welcome.safeAreaRegions = []
    welcome.rootView.registerPresetButton = { [weak self] view in self?.welcomePresetButton = view }
    welcome.rootView.start = { [weak self] id, action in
      // Let the accessibility action finish before transferring focus to the picker.
      DispatchQueue.main.async { [weak self] in
        guard let self, self.selection == nil, self.currentProject?.id == id else { return }
        self.perform(action)
      }
    }
    let controller = NSViewController()
    controller.view = terminalPane
    split.addSplitViewItem(NSSplitViewItem(viewController: controller))
    terminalPane.setCloseAction(target: self, action: #selector(closeSelectedSession(_:)))
    terminalPane.setRecoverAction(target: self, action: #selector(recoverSelectedSession(_:)))
    terminalPane.onEndAction = { [weak self] run, action in
      self?.performEndAction(action, for: run)
    }
    terminalPane.install(welcome)
    if let terminal {
      terminalPane.install(terminal)
      welcome.isHidden = true
    }

    let topBar = ThemePane(Theme.panel)
    toggle.target = self
    toggle.action = #selector(toggleSidebar(_:))
    toggle.isBordered = false
    toggle.contentTintColor = .secondaryLabelColor
    toggle.toolTip = "显示或隐藏边栏（⌃⌘S）"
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
    findBar.translatesAutoresizingMaskIntoConstraints = false
    topBar.addSubview(titleBar)
    topBar.addSubview(systemMetricsView)
    topBar.addSubview(toggle)
    topBar.addSubview(historyButton)
    topBar.addSubview(findBar)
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
      systemMetricsView.trailingAnchor.constraint(
        equalTo: historyButton.leadingAnchor, constant: -WorkspaceToolbarLayout.metricsGap),
      systemMetricsView.topAnchor.constraint(equalTo: topBar.topAnchor),
      systemMetricsView.bottomAnchor.constraint(equalTo: topBar.bottomAnchor),
      systemMetricsView.widthAnchor.constraint(equalToConstant: WorkspaceSystemMetricsView.width),
      historyButton.trailingAnchor.constraint(
        equalTo: topBar.trailingAnchor, constant: -WorkspaceToolbarLayout.inset),
      historyButton.centerYAnchor.constraint(equalTo: topBar.centerYAnchor),
      historyButton.widthAnchor.constraint(equalToConstant: WorkspaceHistoryPopover.buttonWidth),
      historyButton.heightAnchor.constraint(equalToConstant: 26),
      findBar.trailingAnchor.constraint(equalTo: historyButton.leadingAnchor, constant: -12),
      findBar.widthAnchor.constraint(equalToConstant: WorkspaceToolbarLayout.quotaWidth),
      findBar.centerYAnchor.constraint(equalTo: topBar.centerYAnchor),
      findBar.heightAnchor.constraint(equalToConstant: 28),
      split.view.topAnchor.constraint(equalTo: topBar.bottomAnchor),
      split.view.bottomAnchor.constraint(equalTo: root.bottomAnchor),
      split.view.leadingAnchor.constraint(equalTo: root.leadingAnchor),
      split.view.trailingAnchor.constraint(equalTo: root.trailingAnchor),
    ])

    window.title = instance.title("anyOne")
    window.titleVisibility = .hidden
    window.titlebarAppearsTransparent = true
    window.isReleasedWhenClosed = false
    window.contentViewController = content
    root.appearanceChanged = { [weak self] in self?.refreshTerminalStyle() }
    if let terminal { window.initialFirstResponder = terminal }
    window.setContentSize(size)
    root.layoutSubtreeIfNeeded()
    split.splitView.setPosition(sidebarPreferences.width, ofDividerAt: 0)
    sidebarHost.rootView.toggleProject = { [weak self] id in self?.toggleProject(id) }
    sidebarHost.rootView.addProject = { [weak self] in self?.addProject(nil) }
    sidebarHost.rootView.dropProject = { [weak self] url in self?.addDroppedProject(url) }
    sidebarHost.rootView.newSession = { [weak self] id in self?.projectPlus(id) }
    sidebarHost.rootView.newTerminal = { [weak self] id in self?.newTerminal(in: id) }
    sidebarHost.rootView.openActivity = { [weak self] in self?.toggleActivity() }
    sidebarHost.rootView.registerActivity = { [weak self] in self?.sidebarActivityAnchor = $0 }
    sidebarHost.rootView.archiveFinished = { [weak self] group in self?.archiveFinished(group) }
    sidebarHost.rootView.removeProject = { [weak self] id in self?.removeProject(id) }
    sidebarHost.rootView.selectSession = { [weak self] id in
      guard let self else { return }
      if sidebarState.content.activity.contains(id) {
        visitActivity(id)
      } else {
        selectSession(id)
      }
    }
    sidebarHost.rootView.jumpToActivity = { [weak self] in self?.jumpToActivity($0) }
    sidebarHost.rootView.visitBridge = { [weak self] in self?.visitBridge($0) }
    sidebarHost.rootView.showCompanion = { [weak self] in self?.showCompanion() }
    sidebarHost.rootView.setCompanionMotion = { [weak self] enabled in
      self?.setCompanionMotion(enabled)
    }
    window.dismissGuide = { [weak self] in self?.companion.cancel() }
    window.onWorkspaceInteraction = { [weak self] in
      guard let self, showsCompanion else { return }
      dismissCompanionNotice()
      retryRecap()
      if resumeBridge == nil
        && sidebarState.content.bridge.contains(where: { $0.status == .working })
      {
        updateBridgeMotion()
      }
    }
    sidebarHost.rootView.cancelGuide = window.dismissGuide ?? {}
    sidebarHost.rootView.renameSession = { [weak self] id in self?.renameSession(id) }
    sidebarHost.rootView.closeSession = { [weak self] id in self?.closeSession(id) }
    sidebarHost.rootView.openSubcall = { [weak self] call in self?.openSubcall(call) }
    sidebarHost.rootView.openChanges = { [weak self] id in self?.openChanges(id) }
    sidebarHost.rootView.restartDaemon = { [weak self] in self?.confirmDaemonRestart() }
    sidebarHost.rootView.openSettings = { [weak self] in
      self?.shortcutGuide?.close()
      self?.onOpenSettings?(.lastPage)
    }
    sidebarHost.rootView.showShortcuts = { [weak self] in self?.toggleShortcutGuide() }
    sidebarHost.rootView.registerShortcuts = { [weak self] in self?.guideButton = $0 }
    window.handleLogEscape = { [weak self] in
      guard let self, self.launchPopover == nil else { return false }
      return self.dismissFocusedSubcallDrawer()
    }
    window.handlePopoverKey = { [weak self] event in
      if let panel = self?.activityPopover { return panel.handle(event) }
      if let panel = self?.launchPopover { return panel.handle(event) }
      if let panel = self?.companionPopover, event.keyCode == 53,
        event.modifierFlags.intersection([.command, .control, .option, .shift]).isEmpty
      {
        panel.close()
        return true
      }
      if let guide = self?.shortcutGuide, event.keyCode == 53,
        event.modifierFlags.intersection([.command, .control, .option, .shift]).isEmpty
      {
        guide.close()
        return true
      }
      if let popover = self?.quotaPopover, event.keyCode == 53,
        event.modifierFlags.intersection([.command, .control, .option, .shift]).isEmpty
      {
        popover.close()
        return true
      }
      if let history = self?.historyPopover { return history.handle(event) }
      if let changes = self?.changesPopover { return changes.state.handle(event) }
      if self?.findBar.handle(event) == true { return true }
      return self?.handleEndReturn(event) == true
    }
    sidebarState.onSubcallTick = { [weak self] now in self?.subcallDrawer?.refreshTime(now) }
    for name in [NSNotification.Name.NSCalendarDayChanged, .NSSystemTimeZoneDidChange] {
      NotificationCenter.default.addObserver(
        self, selector: #selector(dayChanged), name: name, object: nil)
    }
    NSWorkspace.shared.notificationCenter.addObserver(
      self, selector: #selector(accessibilityChanged),
      name: NSWorkspace.accessibilityDisplayOptionsDidChangeNotification, object: nil)
    NotificationCenter.default.addObserver(
      self, selector: #selector(powerChanged),
      name: .NSProcessInfoPowerStateDidChange, object: nil)
    NotificationCenter.default.addObserver(
      self, selector: #selector(sidebarResized),
      name: NSSplitView.didResizeSubviewsNotification, object: split.splitView)
    sidebarCollapseObservation = sidebar.observe(\.isCollapsed) { [weak self] _, _ in
      MainActor.assumeIsolated {
        self?.dismissCompanionNotice()
        self?.activityPopover?.close()
        self?.updateActivity()
        self?.updateSubcallObservation()
        self?.updateTimeRefresh()
      }
    }
    update(WelcomeState())
  }

  private func handleEndReturn(_ event: NSEvent) -> Bool {
    guard event.keyCode == 36 || event.keyCode == 76, !event.isARepeat,
      event.modifierFlags.intersection([.command, .option, .control, .shift]).isEmpty,
      let end = agentEnd, end.canResume, window.isKeyWindow, window.attachedSheet == nil,
      shortcutGuide == nil, quotaPopover == nil, companionPopover == nil, subcallDrawer == nil,
      terminal?.hasMarkedText() != true, terminal?.confirmingPaste != true,
      window.firstResponder === terminal || window.firstResponder === window
        || terminalPane.containsEndControl(window.firstResponder)
    else { return false }
    performEndAction(.resume, for: end.run)
    return true
  }

  var canFind: Bool {
    guard let terminal else { return false }
    return !terminal.isHidden && terminal.hasUsableWorkspaceBinding && !terminal.hasMarkedText()
      && !terminal.confirmingPaste && !findBar.composing && window.attachedSheet == nil
  }

  func openFind() {
    guard canFind, let terminal else { return }
    activityPopover?.close()
    historyPopover?.close()
    changesPopover?.close()
    quotaPopover?.close()
    shortcutGuide?.close()
    companionPopover?.close()
    dismissCompanionNotice()
    closeSubcallDrawer(restoreFocus: false)
    titleBar.rootView.searching = true
    findBar.show(for: terminal)
  }

  func setAutoArchive(_ enabled: Bool) {
    guard autoArchive != enabled else { return }
    sidebarPreferences.autoArchive = enabled
    workspace?.submit(.setAutoArchive(enabled))
    if savesSidebar { SidebarPreferences.save(autoArchive: enabled, for: window.instance) }
  }

  func setQuotaPreferences(_ value: QuotaPreferences) {
    guard quotaPreferences != value else { return }
    let thresholdChanged =
      value.threshold != quotaPreferences.threshold
      || value.colorsLowBalance != quotaPreferences.colorsLowBalance
    sidebarPreferences.quotas = value
    if showsCompanion && thresholdChanged { syncCompanion() }
    updateTitle()
    if savesSidebar { value.save(for: window.instance) }
  }

  func setCompanionVisible(_ enabled: Bool) {
    guard showsCompanion != enabled else { return }
    sidebarPreferences.showsCompanion = enabled
    sidebarState.showsCompanion = enabled
    if !enabled { companionPopover?.close() }
    syncCompanion()
    if savesSidebar { SidebarPreferences.save(showsCompanion: enabled) }
    updateSidebar()
    updateBridgeMotion()
  }

  func setCompanionMotion(_ enabled: Bool) {
    guard enabled != companionMotion else { return }
    dismissCompanionNotice()
    sidebarState.companionMotion = enabled
    sidebarPreferences.companionMotion = enabled
    if savesSidebar { SidebarPreferences.save(companionMotion: enabled) }
    onCompanionMotionChanged?(enabled)
    updateBridgeMotion()
  }

  func setSystemMetrics(_ enabled: Bool) {
    guard showsSystemMetrics != enabled else { return }
    sidebarPreferences.systemMetrics = enabled
    titleBar.rootView.showSystemMetrics = enabled
    if savesSidebar { SidebarPreferences.save(systemMetrics: enabled, for: window.instance) }
  }

  private func showPathMenu() {
    guard let menu = pathMenu(), let anchor = pathAnchor, window.attachedSheet == nil else {
      return
    }
    menu.popUp(
      positioning: nil, at: NSPoint(x: anchor.bounds.minX, y: anchor.bounds.maxY), in: anchor)
  }

  private enum PathAction { case reveal, copy, launch, changes }

  var canOpenDirectoryPanel: Bool {
    !findBar.composing && terminal?.hasMarkedText() != true && window.attachedSheet == nil
  }

  func pathMenu() -> NSMenu? {
    guard let directory = titleContent.directory else { return nil }
    let menu = NSMenu()
    menu.autoenablesItems = false
    func add(_ title: String, _ symbol: String, _ action: PathAction) {
      let item = menu.addItem(
        withTitle: title, action: #selector(runPathAction(_:)), keyEquivalent: "")
      item.image = NSImage(systemSymbolName: symbol, accessibilityDescription: nil)
      item.target = self
      item.representedObject = (directory, action)
      if action == .launch || action == .changes { item.isEnabled = canOpenDirectoryPanel }
      item.toolTip = WorkspaceDirectory.display(
        action == .changes ? directory.root : directory.path)
    }
    let path = WorkspaceDirectory.display(directory.path)
    let shortPath = path.count > 52 ? "…" + path.suffix(51) : path
    let scope = directory.isRoot ? "项目根目录" : "会话启动目录"
    menu.addItem(.sectionHeader(title: "\(scope)  \(shortPath)"))
    add("在访达中显示", "folder", .reveal)
    add("拷贝目录路径", "doc.on.doc", .copy)
    add("在此目录新建会话…", "plus", .launch)
    if selectedGitProject != nil {
      menu.addItem(.separator())
      add("查看项目根目录改动", "square.stack.3d.up", .changes)
    }
    return menu
  }

  @objc private func runPathAction(_ sender: NSMenuItem) {
    guard let (directory, action) = sender.representedObject as? (WorkspaceDirectory, PathAction),
      titleContent.directory?.hasSameDestination(as: directory) == true, window.isVisible,
      window.attachedSheet == nil
    else { return }
    let path = directory.path
    switch action {
    case .copy:
      copyWorkspacePath(path)
      return
    case .launch:
      guard canOpenDirectoryPanel else { return }
      showProfiles(for: directory.projectID, cwd: path)
      return
    case .changes:
      if selectedGitProject?.id == directory.projectID { openChanges(directory.projectID) }
      return
    case .reveal: break
    }
    Task { [weak self] in
      let url = await onUtility { Self.existingDirectory(path) }
      guard let self, self.titleContent.directory?.hasSameDestination(as: directory) == true,
        self.window.isVisible,
        self.window.attachedSheet == nil
      else { return }
      guard let url else {
        self.showCommandError("无法显示工作目录", "目录已移动或不可访问。")
        return
      }
      NSWorkspace.shared.activateFileViewerSelecting([url])
    }
  }

  private func updateTitle() {
    let now = snapshotTitleNow ?? titleClock()
    let project = currentProject
    if sidebarState.currentProjectID != project?.id { sidebarState.currentProjectID = project?.id }
    let content = WorkspaceTitleBarContent(
      project: project, session: selectedSession, rootAliases: directoryChecks.rootAliases,
      quotas: snapshotValue?.quotas ?? [], now: now, display: quotaPreferences)
    if titleBar.rootView.content != content { titleBar.rootView.content = content }
    let back = returnSession.map { session in
      let name = snapshotValue?.projects.first(where: { $0.id == session.projectID })?.name
      return [name, WorkspacePresentation.title(session)].compactMap { $0 }.joined(separator: " › ")
    }
    if titleBar.rootView.backTitle != back { titleBar.rootView.backTitle = back }
    quotaPopover?.receive(quotaContent(now: now))
    if let companionPopover, let snapshotValue {
      companionPopover.receive(overview(snapshotValue, now: now))
    }
    scheduleExpiration()
  }

  private func quotaContent(now: Date) -> WorkspaceQuotaContent {
    WorkspaceQuotaContent(
      session: selectedSession, quotas: snapshotValue?.quotas ?? [], now: now,
      display: quotaPreferences)
  }

  func showPicker(_ picker: LaunchPickerState, at rect: NSRect, in anchor: NSView, edge: NSRectEdge)
  {
    activityPopover?.close()
    launchPopover?.close()
    shortcutGuide?.close()
    companionPopover?.close()
    quotaPopover?.close()
    historyPopover?.close()
    changesPopover?.close()
    let panel = LaunchPopover(picker, owner: window)
    launchPopover = panel
    panel.onDismiss = { [weak self, weak panel] in
      guard let self, self.launchPopover === panel else { return }
      self.launchPopover = nil
    }
    panel.show(at: rect, in: anchor, edge: edge)
  }

  var pickingProfile: Bool { launchPopover != nil }
  func closePicker() { launchPopover?.close() }

  func toggleShortcutGuide() {
    activityPopover?.close()
    if let shortcutGuide {
      shortcutGuide.close()
      return
    }
    guard workspace != nil, isWindowVisible, window.attachedSheet == nil else { return }
    closePicker()
    historyPopover?.close()
    changesPopover?.close()
    companionPopover?.close()
    quotaPopover?.close()
    let guide = WorkspaceShortcutPopover()
    guide.onDismiss = { [weak self, weak guide] in
      if self?.shortcutGuide === guide { self?.shortcutGuide = nil }
    }
    shortcutGuide = guide
    if let guideButton, guideButton.window === window, !sidebar.isCollapsed,
      !guideButton.isHiddenOrHasHiddenAncestor, !guideButton.visibleRect.isEmpty
    {
      guide.show(from: guideButton, edge: .maxX)
    } else {
      guide.show(from: toggle, edge: .minY)
    }
  }

  @objc func toggleQuotas() {
    activityPopover?.close()
    closePicker()
    shortcutGuide?.close()
    companionPopover?.close()
    if let quotaPopover {
      quotaPopover.close()
      return
    }
    historyPopover?.close()
    changesPopover?.close()
    let now = snapshotTitleNow ?? titleClock()
    guard window.attachedSheet == nil, isWindowVisible else { return }
    let panel = WorkspaceQuotaPopover(quotaContent(now: now))
    quotaPopover = panel
    panel.onDismiss = { [weak self, weak panel] in
      guard let self, self.quotaPopover === panel else { return }
      // The read-only popover never takes the workspace's first responder.
      // An outside click can also have focused a different control already.
      self.quotaPopover = nil
      self.scheduleExpiration()
    }
    panel.show(in: titleBar, button: quotaAnchor)
    scheduleExpiration()
  }

  private func scheduleExpiration() {
    let titleRefresh = titleContent.nextExpiration
    guard snapshotTitleNow == nil, mainWindowVisible,
      let refresh = [titleRefresh, quotaPopover?.nextExpiration, companionPopover?.nextExpiration]
        .compactMap({ $0 }).min()
    else {
      expirationTimer?.invalidate()
      expirationTimer = nil
      return
    }
    if expirationTimer?.fireDate == refresh { return }
    expirationTimer?.invalidate()
    let timer = Timer(fire: refresh, interval: 0, repeats: false) { [weak self] _ in
      MainActor.assumeIsolated {
        self?.expirationTimer = nil
        self?.updateTitle()
      }
    }
    expirationTimer = timer
    RunLoop.main.add(timer, forMode: .common)
  }

  func update(_ state: WelcomeState) {
    welcome.rootView.state = state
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
    expandedSubcalls: Set<UUID> = [], preview: NSView?,
    find: (text: String, index: Int, total: Int)? = nil
  ) {
    setSidebarPreferences(SidebarPreferences(collapsed: collapsed), persist: false)
    sidebarState.canManage = true
    sidebarState.subcallNow = now
    snapshotTitleNow = now
    sidebarState.expandedSubcalls = expandedSubcalls
    welcome.rootView.canAdd = true
    selection = selected
    updateWorkspace(snapshot)
    if let preview { terminalPane.install(preview) }
    if let find {
      titleBar.rootView.searching = true
      findBar.isHidden = false
      findBar.field.stringValue = find.text
      findBar.count.stringValue = "\(find.index)/\(find.total)"
    }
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

  func setSubcallPreferences(_ value: SubcallPreferences) {
    sidebarPreferences.subcalls = value
    updateSubcallObservation()
  }

  func setSidebarPreferences(_ preferences: SidebarPreferences, persist: Bool) {
    sidebarPreferences = preferences
    savesSidebar = persist && window.instance == .standard
    sidebarState.showsCompanion = preferences.showsCompanion
    sidebarState.companionMotion = preferences.companionMotion
    if titleBar.rootView.showSystemMetrics != preferences.systemMetrics {
      titleBar.rootView.showSystemMetrics = preferences.systemMetrics
    }
    restoreSidebarWidth()
    updateTitle()
    updateSidebar()
  }

  func setAppearance(_ value: AppearancePreferences, persist: Bool = true) {
    let changed = appearancePreferences != value
    appearancePreferences = value
    if NSApp.appearance?.name != value.mode.native?.name {
      NSApp.appearance = value.mode.native
    }
    refreshTerminalStyle()
    if persist && changed { value.save(for: window.instance) }
  }

  @objc private func accessibilityChanged() {
    refreshTerminalStyle()
    dismissCompanionNotice()
    updateBridgeMotion()
  }

  @objc nonisolated private func powerChanged() {
    Task { @MainActor [weak self] in
      guard let self else { return }
      sidebarState.lowPower = ProcessInfo.processInfo.isLowPowerModeEnabled
      dismissCompanionNotice()
      updateBridgeMotion()
    }
  }

  private func refreshTerminalStyle() {
    guard let terminal else { return }
    terminal.setTerminalStyle(appearancePreferences.style(for: window.effectiveAppearance))
  }

  func configureStandaloneFont(_ value: TerminalFont) {
    guard workspace == nil, let terminal else { return }
    terminalFont = value
    terminal.setFontSize(value)
    window.handleShortcut = { [weak self] action in
      guard WorkspaceShortcut.viewMenu.contains(where: { $0.action == action }) else {
        return false
      }
      return self?.perform(action) == true
    }
  }

  func changeTerminalFontSize(_ change: TerminalFont.Change) {
    setTerminalFont(terminalFont.applying(change))
  }

  func setTerminalFont(_ next: TerminalFont) {
    guard next != terminalFont else { return }
    terminalFont = next
    terminal?.setFontSize(next)
    onTerminalFontChanged?(next)
  }

  func connect(_ workspace: WorkspaceRuntime, fontSize: TerminalFont = .standard) {
    terminalFont = fontSize
    self.workspace = workspace
    if showsCompanion { syncCompanion() }
    if titleDetail != .minimal { workspace.submit(.setSystemMetrics(true)) }
    if mainWindowVisible { workspace.submit(.setWindowVisible(true)) }
    window.handleShortcut = { [weak self] action in self?.perform(action) == true }
    sidebarState.canManage = true
    welcome.rootView.canAdd = true
    let terminal = TerminalView(workspace: workspace)
    terminal.setFontSize(fontSize)
    terminal.isHidden = true
    terminalPane.install(terminal)
    self.terminal = terminal
    refreshTerminalStyle()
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
    if returnSession == nil { activityOrigin = nil }
    if workspace != nil { checkDirectoryAliases(in: snapshot) }
    updateSystemMetrics(snapshot.system)
    if let changes = changesPopover, !changes.state.matchesProject(in: snapshot) {
      changesPopover?.close()
    }
    if selection != nil, selectedSession == nil {
      selection = nil
      focusFailure = nil
      terminal?.bind(to: nil)
    }
    updateWorkspacePresentation()
    updateBridgeMotion()
    updateCompanion(snapshot)
    if let call = sidebarState.observeSubcalls(in: snapshot, after: previous) {
      offerSubcallDetails(call)
    }
    if let history = historyPopover,
      previous?.historyRevision != snapshot.historyRevision
        || previous?.projects.map(\.name) != snapshot.projects.map(\.name)
        || preferredProject != selectedSession?.projectID
    {
      history.state.search(history.state.filter)
    }
    if let panel = launchPopover, let profile = panel.state.selected, !panel.state.canUse(profile) {
      panel.state.isCurrent = false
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
    drawer.update(
      call, now: sidebarState.subcallNow,
      parentLabel: call.parentLabel(in: snapshot.subcallsBySession[call.session] ?? []))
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

  private func offerSubcallDetails(_ call: WorkspaceSnapshot.Subcall) {
    guard sidebarPreferences.subcalls.autoOpen, subcallDrawer == nil,
      let terminal, terminal.inputSession?.id == selectedSession?.coreID
    else { return }
    let reading = logFollowRevision
    let selected = selectionRevision
    terminal.whenSafeToPresent { [weak self] in
      guard let self, self.logFollowRevision == reading, self.selectionRevision == selected,
        self.sidebarPreferences.subcalls.autoOpen, self.subcallDrawer == nil,
        self.window.isKeyWindow, self.isWindowVisible, self.window.attachedSheet == nil,
        !self.window.inLiveResize, self.snapshotValue?.appActive == true,
        self.snapshotValue?.focused == call.session, self.selection == call.session,
        let current = self.snapshotValue?.subcallsBySession[call.session]?.first(where: {
          $0.id == call.id
        }),
        current.isRunning, current.hasAutomaticDetails, let terminal = self.terminal,
        terminal.inputSession?.id == self.selectedSession?.coreID,
        self.terminalPane.canShowAutomatically(cursor: terminal.cursor?.cellFromTop)
      else { return }
      self.presentSubcall(current, focus: false)
    }
  }

  func revealNotification(_ target: WorkspaceNotificationTarget) {
    guard terminal?.hasMarkedText() != true, !findBar.composing, let snapshot = snapshotValue,
      let session = snapshot.sessions.first(where: { $0.id == target.session }),
      WorkspacePresentation.canVisitActivity(session)
    else { return }
    let call = target.call(in: snapshot)
    if target.isSubcall && call == nil { closeSubcallDrawer(restoreFocus: false) }
    revealProject(session.projectID)
    selectSession(session.id, viaActivity: true)
    if let call { openSubcall(call) }
  }

  func openSubcall(_ requested: WorkspaceSnapshot.Subcall) {
    presentSubcall(requested, focus: true)
  }

  private func presentSubcall(_ requested: WorkspaceSnapshot.Subcall, focus: Bool) {
    guard
      let call = snapshotValue?.subcallsBySession[requested.session]?.first(where: {
        $0.id == requested.id
      })
    else { return }
    guard !findBar.composing else { return }
    findBar.dismiss(restoreFocus: false)
    if subcallDrawer?.call.id == call.id {
      if focus { subcallDrawer?.focus() }
      return
    }
    let drawer = WorkspaceSubcallDrawer(
      call: call, now: sidebarState.subcallNow,
      parentLabel: call.parentLabel(in: snapshotValue?.subcallsBySession[call.session] ?? []))
    drawer.onClose = { [weak self] in self?.closeSubcallDrawer() }
    drawer.onStream = { [weak self] stream in self?.followSubcallLog(stream) }
    drawer.onTimeline = { [weak self] in self?.followSubcallTimeline() }
    drawer.onNewSession = { [weak self] sender in
      guard let self, self.window.attachedSheet == nil, let call = self.subcallDrawer?.call,
        let picker = self.profilePicker(for: call)
      else { return }
      self.showPicker(picker, at: sender.bounds, in: sender, edge: .minY)
    }
    subcallDrawer = drawer
    sidebarState.viewedSubcallID = call.id
    terminalPane.showDrawer(drawer)
    if focus ? call.hasTimeline : call.timelineCandidate {
      followSubcallTimeline()
    } else {
      followSubcallLog(focus ? drawer.streams.first : call.automaticLog)
    }
    updateTimeRefresh()
    if focus { drawer.focus() }
  }

  private func followSubcallTimeline() {
    guard let drawer = subcallDrawer, drawer.call.hasTimeline else { return }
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
    if launchPopover?.state.fromSubcall == true { closePicker() }
    subcallDrawer = nil
    sidebarState.viewedSubcallID = nil
    terminalPane.showDrawer(nil)
    logFollowRevision &+= 1
    stopSubcallFollow(revision: logFollowRevision)
    if restoreFocus { restoreTerminalFocusIfNeeded() }
    updateTimeRefresh()
  }

  @discardableResult
  func advanceSelectionRevision() -> UInt64 {
    selectionRevision &+= 1
    return selectionRevision
  }

  var returnSession: WorkspaceSnapshot.Session? {
    guard let origin = activityOrigin, selection != origin.id,
      let session = snapshotValue?.sessions.first(where: { $0.id == origin.id }),
      session.coreID == origin.core, WorkspacePresentation.canVisitActivity(session)
    else { return nil }
    return session
  }

  func returnFromActivity() {
    guard let session = returnSession, terminal?.hasMarkedText() != true, !findBar.composing,
      terminal?.hasPendingInput != true, window.attachedSheet == nil
    else { return }
    revealProject(session.projectID)
    selectSession(session.id)
  }

  func selectSession(
    _ id: UUID, userInitiated: Bool = true, confirmRecovery: Bool = false, viaActivity: Bool = false
  ) {
    guard !findBar.composing,
      let session = snapshotValue?.sessions.first(where: { $0.id == id })
    else { return }
    findBar.dismiss(restoreFocus: false)
    let previousProject = selectedSession?.projectID
    if userInitiated { advanceSelectionRevision() }
    if selection != id {
      // Visiting several alerts in succession keeps a single way back to the original terminal.
      if !viaActivity || id == activityOrigin?.id {
        activityOrigin = nil
      } else if activityOrigin == nil, let current = selectedSession, let core = current.coreID,
        WorkspacePresentation.canVisitActivity(current)
      {
        activityOrigin = (current.id, core)
      }
      dismissCompanionNotice()
      closeSubcallDrawer(restoreFocus: false)
    }
    let retry =
      terminal?.hasUsableWorkspaceBinding == false
      && WorkspacePresentation.canReattach(session)
    if selection != id || focusFailure != nil || retry
      || (userInitiated && session.lifecycle == AnyoneDormant.rawValue)
    {
      selection = id
      projectContext = session.projectID
      focusFailure = nil
      // Only a selection made while the session was visibly dormant may relaunch it.
      let recovery: TerminalView.Recovery =
        confirmRecovery
        ? .confirmed : session.lifecycle == AnyoneDormant.rawValue ? .ifNeeded : .never
      terminal?.bind(to: id, recovery: recovery)
      updateWorkspacePresentation()
      if let history = historyPopover, previousProject != session.projectID {
        history.state.search(history.state.filter)
      }
    }
    if let terminal, !terminal.failed {
      window.makeFirstResponder(terminal.isHidden ? window : terminal)
    }
  }

  func revealProject(_ id: Int64) {
    if sidebarPreferences.collapsed.contains(id) { toggleProject(id) }
  }

  private func updateWelcome() {
    let hidden = selectedSession != nil
    if welcome.isHidden != hidden { welcome.isHidden = hidden }
    guard !hidden else { return }
    let project = currentProject.map {
      WorkspaceWelcome.Project(id: $0.id, name: $0.name)
    }
    if welcome.rootView.project != project { welcome.rootView.project = project }
  }

  private func checkDirectoryAliases(in snapshot: WorkspaceSnapshot) {
    let pending = directoryChecks.update(snapshot)
    guard !pending.isEmpty else { return }
    Task { [weak self] in
      let aliases = await onUtility { pending.filter { $0.value.directory.refersToRoot() } }
      guard let self, self.directoryChecks.accept(aliases) else { return }
      self.updateSidebar()
      self.updateTitle()
    }
  }

  private func updateWorkspacePresentation() {
    updateSidebar()
    updateTitle()
    updateWelcome()
    updateSessionBanner()
  }

  private func updateSessionBanner() {
    let session = selectedSession
    let calls = session.flatMap { snapshotValue?.subcallsBySession[$0.id] } ?? []
    let end = session.flatMap { AgentEnd($0, calls: calls) }
    let hideTerminal = session == nil || end?.showsPage == true
    let attached =
      terminal?.hasUsableWorkspaceBinding ?? (snapshotTitleNow != nil && session?.coreID != nil)
    let searchable = !hideTerminal && attached
    if titleBar.rootView.hasTerminal != searchable { titleBar.rootView.hasTerminal = searchable }
    if !searchable { findBar.dismiss(restoreFocus: false) }
    if let terminal, terminal.isHidden != hideTerminal {
      if hideTerminal, window.firstResponder === terminal { window.makeFirstResponder(window) }
      terminal.isHidden = hideTerminal
    }
    terminalPane.showEnd(end)
    let failure =
      workspace?.daemonIncompatible == true
        && focusFailure?.status == AnyoneDaemonIncompatible.rawValue ? nil : focusFailure
    let banner: WorkspacePresentation.Banner?
    if end != nil {
      // The card or output header already owns the exit status and actions.
      let issue = terminal?.workspaceFailure ?? failure.map { "无法回看：\($0.message)" }
      banner = issue.map { .init(text: $0) }
    } else {
      banner = WorkspacePresentation.banner(
        for: session, calls: calls, workspaceFailure: terminal?.workspaceFailure,
        failure: failure, notice: terminal?.sessionNotice)
    }
    if workspace?.daemonIncompatible == true {
      let message = "守护进程版本不兼容。结束旧会话或重启机器后重试。"
      terminalPane.show(
        WorkspacePresentation.Banner(
          text: banner.map { "\($0.text) · \(message)" } ?? message,
          closeAction: banner?.closeAction, canRecover: banner?.canRecover ?? false,
          recoveryConfirmation: banner?.recoveryConfirmation ?? false))
    } else {
      terminalPane.show(banner)
    }
  }

  func stop() async {
    dismissCompanionNotice()
    stopBridgeMotion()
    setWindowVisibility(false)
    closeSubcallDrawer(restoreFocus: false)
    sidebarState.stopTimeRefresh()
    if let terminal {
      await withCheckedContinuation { done in terminal.stop { done.resume() } }
    }
  }

  func updateSubcallObservation() {
    guard NSApp?.isActive == true, window.isKeyWindow, isWindowVisible,
      let selected = selectedSession
    else {
      sidebarState.watchSubcalls(of: nil)
      return
    }
    let listed = !sidebar.isCollapsed && !sidebarPreferences.collapsed.contains(selected.projectID)
    sidebarState.watchSubcalls(of: selected, listed: listed)
  }

  private func updateSidebar() {
    updateSubcallObservation()
    let updated = WorkspaceSidebarContent(
      snapshot: snapshotValue, collapsed: sidebarPreferences.collapsed, selected: selection,
      showCompanion: showsCompanion, rootAliases: directoryChecks.rootAliases)
    if sidebarState.content != updated {
      sidebarState.content = updated
      updateActivity()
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
    dismissCompanionNotice()
    if selectedSession == nil { projectContext = id }
    if sidebarPreferences.collapsed.remove(id) == nil {
      sidebarPreferences.collapsed.insert(id)
    }
    if savesSidebar { SidebarPreferences.save(collapsed: sidebarPreferences.collapsed) }
    updateSidebar()
  }

  func visitBridge(_ point: BridgePoint) {
    let arch = SidebarArch(width: sidebarHost.view.bounds.width)
    guard showsCompanion, terminal?.hasMarkedText() != true, !findBar.composing,
      BridgePoint.group(sidebarState.content.bridge, capacity: arch.capacity).contains(point),
      let target = point.target(after: selection),
      let session = snapshotValue?.sessions.first(where: { $0.id == target }),
      !session.displaced, WorkspacePresentation.isLive(session), session.displayedAgent != "shell"
    else { return }
    revealProject(session.projectID)
    if target == selection { sidebarState.revealSelection() }
    selectSession(target, viaActivity: true)
  }

  private var allowsCompanionMotion: Bool {
    showsCompanion && companionMotion && !sidebarState.lowPower && window.isKeyWindow
      && isWindowVisible && !sidebar.isCollapsed && sidebarTarget == nil
      && !window.inLiveResize && window.attachedSheet == nil && snapshotValue?.appActive == true
      && !NSWorkspace.shared.accessibilityDisplayShouldReduceMotion
  }

  private func stopBridgeMotion() {
    resumeBridge?.cancel()
    resumeBridge = nil
    terminal?.onInputDrained = nil
    if sidebarState.animateBridge { sidebarState.animateBridge = false }
  }

  // Only a running agent needs an ambient light. Resume it once after a
  // burst of input or scrolling, never from an idle polling timer.
  private func updateBridgeMotion() {
    guard allowsCompanionMotion,
      sidebarState.content.bridge.contains(where: { $0.status == .working })
    else {
      stopBridgeMotion()
      return
    }
    let wait = window.lastTerminalInput + 1 - CACurrentMediaTime()
    if wait > 0 && resumeBridge == nil {
      resumeBridge = Task { @MainActor [weak self] in
        do { try await Task.sleep(for: .seconds(wait)) } catch { return }
        self?.resumeBridge = nil
        self?.updateBridgeMotion()
      }
    }
    // A large paste can outlast the quiet period. Wait for the last queued
    // event, even if the agent never emits another snapshot.
    if wait <= 0, let terminal, terminal.hasPendingInput {
      terminal.onInputDrained = { [weak self] in self?.updateBridgeMotion() }
    }
    let enabled =
      wait <= 0 && terminal?.hasMarkedText() != true && terminal?.hasPendingInput != true
    if sidebarState.animateBridge != enabled { sidebarState.animateBridge = enabled }
  }

  var companionReminders: CompanionReminders { sidebarPreferences.reminders }

  func setCompanionReminders(_ value: CompanionReminders) {
    guard value != companionReminders else { return }
    sidebarPreferences.reminders = value
    if savesSidebar { SidebarPreferences.save(reminders: value, for: window.instance) }
    if showsCompanion { syncCompanion() }
  }

  @objc nonisolated private func dayChanged() {
    Task { @MainActor [weak self] in
      if let self, self.showsCompanion { self.syncCompanion() }
    }
  }

  private func syncCompanion() {
    dismissCompanionNotice()
    let quota = quotaPreferences
    workspace?.submit(
      .setCompanion(
        showsCompanion, quota.colorsLowBalance ? UInt8(clamping: quota.threshold) : 0,
        companionReminders))
  }

  var hasVisibleCompanion: Bool {
    showsCompanion && isWindowVisible && !sidebar.isCollapsed
  }

  private var permitsNotice: Bool {
    hasVisibleCompanion && window.isKeyWindow
      && sidebarTarget == nil && !window.inLiveResize && window.attachedSheet == nil
      && snapshotValue?.appActive == true && launchPopover == nil && historyPopover == nil
      && changesPopover == nil && quotaPopover == nil && shortcutGuide == nil
      && companionPopover == nil && terminal?.hasMarkedText() != true && findBar.isHidden
      && terminal?.hasPendingInput != true && terminal?.confirmingPaste != true
  }

  private func dismissCompanionNotice() {
    noticeRevision &+= 1
    noticeTask?.cancel()
    noticeTask = nil
    if titleBar.rootView.notice != nil {
      titleBar.rootView.notice = nil
      sidebarState.noticePose = nil
    }
    companion.cancel()
  }

  // Only a recap is retryable. Other notices belong to their original event.
  private func retryRecap() {
    guard showsCompanion, companionReminders.recap, let snapshot = snapshotValue,
      case .recap(let day) = snapshot.companionEvent, displayedRecapDay != day
    else { return }
    updateCompanion(snapshot)
  }

  private func updateCompanion(_ snapshot: WorkspaceSnapshot) {
    guard showsCompanion else { return }
    if let notice = titleBar.rootView.notice,
      !permitsNotice || CompanionNotice(notice.event, in: snapshot, now: titleClock()) != notice
    {
      dismissCompanionNotice()
    }
    guard let event = snapshot.companionEvent else { return }
    if case .recap(let day) = event {
      guard companionReminders.recap, displayedRecapDay != day, hasVisibleCompanion,
        window.isKeyWindow, sidebarTarget == nil
      else { return }
    } else if !permitsNotice {
      return
    }
    guard let notice = CompanionNotice(event, in: snapshot, now: titleClock()) else { return }
    dismissCompanionNotice()
    let revision = noticeRevision
    // Allow the key that submitted a turn to finish. Any further interaction
    // withdraws this offer, including a change to preedit or the scroll position.
    let delay = max(0, window.lastTerminalInput + 1 - CACurrentMediaTime())
    noticeTask = Task { @MainActor [weak self] in
      if delay > 0 {
        do { try await Task.sleep(for: .seconds(delay)) } catch { return }
      }
      guard let self, self.noticeRevision == revision else { return }
      if case .recap = event, let terminal = self.terminal, terminal.hasPendingInput {
        terminal.onInputDrained = { [weak self] in
          self?.updateBridgeMotion()
          self?.retryRecap()
        }
        return
      }
      guard self.permitsNotice else { return }
      let show: @MainActor @Sendable () -> Void = { [weak self] in
        guard let self, self.noticeRevision == revision, self.permitsNotice,
          let latest = self.snapshotValue,
          CompanionNotice(event, in: latest, now: self.titleClock()) == notice
        else { return }
        if case .recap = event, latest.companionEvent != event { return }
        self.presentNotice(notice)
      }
      if let terminal = self.terminal, terminal.hasUsableWorkspaceBinding {
        terminal.whenSafeToPresent(show)
      } else {
        show()
      }
    }
  }

  private func presentNotice(_ notice: CompanionNotice, preview: Bool = false) {
    titleBar.rootView.companionX = sidebarHost.view.frame.width / 2
    titleBar.rootView.notice = notice
    sidebarState.noticePose = notice.pose
    if let cue = notice.cue, preview || allowsCompanionMotion {
      companion.present(
        cue, in: window, sidebar: sidebarState, terminal: terminal, selected: selection,
        preview: preview)
    }
    guard !preview else { return }
    if case .recap(let day) = notice.event {
      // Do not consume a recap while Settings is key or preedit is active.
      displayedRecapDay = day
      workspace?.submit(.companionRecapShown(day))
    }
    noticeTask = Task { @MainActor [weak self] in
      do { try await Task.sleep(for: .seconds(5)) } catch { return }
      self?.dismissCompanionNotice()
    }
  }

  private func openNotice() {
    guard let notice = titleBar.rootView.notice, let snapshot = snapshotValue else { return }
    dismissCompanionNotice()
    guard permitsNotice, CompanionNotice(notice.event, in: snapshot, now: titleClock()) == notice
    else { return }
    switch notice.event {
    case .waiting(let id), .finished(let id, _):
      if id == selection { sidebarState.revealSelection() }
      revealNotification(.init(session: id, subcall: nil))
    case .stalled(let id, let call):
      revealNotification(.init(session: id, subcall: call))
    case .low: toggleQuotas()
    case .rest, .recap: showCompanion()
    }
  }

  private func overview(_ snapshot: WorkspaceSnapshot, now: Date) -> CompanionOverview {
    CompanionOverview(
      activity: sidebarState.content.activity, snapshot: snapshot,
      display: quotaPreferences, recap: companionReminders.recap, now: now)
  }

  func showCompanion() {
    guard showsCompanion, terminal?.hasMarkedText() != true, terminal?.hasPendingInput != true,
      let snapshot = snapshotValue, let dock = sidebarState.companion, dock.window === window,
      window.attachedSheet == nil, isWindowVisible, !sidebar.isCollapsed, sidebarTarget == nil
    else { return }
    if let companionPopover {
      companionPopover.close()
      return
    }
    dismissCompanionNotice()
    closePicker()
    shortcutGuide?.close()
    historyPopover?.close()
    quotaPopover?.close()
    changesPopover?.close()
    let content = overview(snapshot, now: titleClock())
    let panel = CompanionPopover(
      CompanionOverviewView(content: content) { [weak self] action in
        self?.performCompanionAction(action)
      })
    companionPopover = panel
    panel.onDismiss = { [weak self, weak panel] in
      guard let self, self.companionPopover === panel else { return }
      self.companionPopover = nil
      self.scheduleExpiration()
    }
    panel.show(from: dock)
    scheduleExpiration()
  }

  func performCompanionAction(_ action: CompanionOverviewView.Action) {
    companionPopover?.close()
    guard showsCompanion, terminal?.hasMarkedText() != true, terminal?.hasPendingInput != true
    else { return }
    switch action {
    case .waiting, .running:
      jumpToActivity(action == .waiting ? .waiting : .working)
    case .quotas: toggleQuotas()
    case .locate: locateCompanion()
    }
  }

  private func locateCompanion() {
    if let selected = selectedSession {
      if allowsCompanionMotion,
        CACurrentMediaTime() - window.lastTerminalInput > 1,
        companion.present(
          .init(id: selected.id, project: selected.projectID, mood: .idle, locateInput: true),
          in: window, sidebar: sidebarState, terminal: terminal, selected: selected.id,
          drawer: subcallDrawer)
      {
        return
      }
      dismissCompanionNotice()
      revealProject(selected.projectID)
      sidebarState.revealSelection()
    }
  }

  func snapshotCompanionPNG(_ event: CompanionEvent) -> Data? {
    guard let snapshotValue,
      let notice = CompanionNotice(event, in: snapshotValue, now: snapshotTitleNow ?? titleClock())
    else { return nil }
    window.contentView?.layoutSubtreeIfNeeded()
    presentNotice(notice, preview: true)
    defer { dismissCompanionNotice() }
    return snapshotPNG()
  }

  func closeContext(for id: UUID) -> String {
    sidebarState.content.closeContext(for: id)
  }

  var nextActivity: UUID? {
    terminal?.hasMarkedText() == true || findBar.composing
      ? nil : sidebarState.content.activity.next
  }

  private func updateActivity() {
    let content = sidebarState.content
    let activity = sidebar.isCollapsed ? content.activity.badges.first : nil
    if titleBar.rootView.activity != activity { titleBar.rootView.activity = activity }
    activityPopover?.receive(content)
  }

  private func toggleActivity() {
    if let activityPopover {
      activityPopover.close()
      return
    }
    guard sidebarTarget == nil, isWindowVisible,
      let anchor = sidebar.isCollapsed ? activityAnchor : sidebarActivityAnchor,
      anchor.window === window, window.attachedSheet == nil,
      nextActivity != nil, terminal?.hasPendingInput != true
    else { return }
    closePicker()
    historyPopover?.close()
    changesPopover?.close()
    quotaPopover?.close()
    shortcutGuide?.close()
    let panel = WorkspaceActivityPopover(content: sidebarState.content, owner: window)
    activityPopover = panel
    panel.onDismiss = { [weak self, weak panel] in
      if self?.activityPopover === panel { self?.activityPopover = nil }
    }
    panel.onVisit = { [weak self, weak panel] id in
      // Closing can enqueue a terminal focus report. Check pending input first.
      guard let self, let panel, self.activityPopover === panel, self.sidebarTarget == nil,
        self.terminal?.hasPendingInput != true, self.terminal?.hasMarkedText() != true
      else { return }
      panel.close()
      self.visitActivity(id)
    }
    panel.show(in: sidebar.isCollapsed ? titleBar : sidebarHost.view, from: anchor)
  }

  func jumpToActivity(_ kind: WorkspaceSidebarContent.Activity.Kind? = nil) {
    let activity = sidebarState.content.activity
    guard let category = kind ?? activity.badges.first?.kind,
      let target = activity.next(in: category)
    else {
      return
    }
    visitActivity(target)
  }

  func visitActivity(_ target: UUID) {
    let activity = sidebarState.content.activity
    guard terminal?.hasMarkedText() != true, !findBar.composing, window.attachedSheet == nil,
      activity.contains(target),
      let session = snapshotValue?.sessions.first(where: { $0.id == target }),
      WorkspacePresentation.canVisitActivity(session)
    else { return }
    revealProject(session.projectID)
    if selection == target { sidebarState.revealSelection() }
    selectSession(target, viaActivity: true)
  }

  @objc func toggleSidebar(_ sender: Any?) {
    activityPopover?.close()
    companionPopover?.close()
    dismissCompanionNotice()
    stopBridgeMotion()
    shortcutGuide?.close()
    if let target = sidebarTarget {
      sidebarTarget = !target
      return
    }
    let target = !sidebar.isCollapsed
    restoringSidebar = true
    guard isWindowVisible, !window.inLiveResize,
      !NSWorkspace.shared.accessibilityDisplayShouldReduceMotion
    else {
      sidebar.isCollapsed = target
      finishSidebarTransition()
      return
    }

    sidebarTarget = target
    NSAnimationContext.runAnimationGroup { context in
      context.duration = 0.23
      context.timingFunction = CAMediaTimingFunction(controlPoints: 0.22, 0.74, 0.27, 1)
      sidebar.animator().isCollapsed = target
    } completionHandler: { [weak self] in
      MainActor.assumeIsolated {
        guard let self else { return }
        let requested = self.sidebarTarget
        self.sidebarTarget = nil
        if requested != target && self.sidebar.isCollapsed == target {
          self.toggleSidebar(nil)
        } else {
          self.finishSidebarTransition()
        }
      }
    }
  }

  private func finishSidebarTransition() {
    if !sidebar.isCollapsed {
      restoreSidebarWidth()
      sidebarState.revealSelection()
      sidebarState.focusRequest &+= 1
    }
    restoringSidebar = false
    updateBridgeMotion()
    retryRecap()
  }

  private func restoreSidebarWidth() {
    restoringSidebar = true
    defer { restoringSidebar = false }
    split.view.layoutSubtreeIfNeeded()
    split.splitView.setPosition(sidebarPreferences.width, ofDividerAt: 0)
  }

  @objc private func sidebarResized() {
    dismissCompanionNotice()
    guard !restoringSidebar, sidebarTarget == nil, !sidebar.isCollapsed, window.isVisible else {
      return
    }
    let width = sidebarHost.view.frame.width
    guard (240...420).contains(width), width != sidebarPreferences.width else { return }
    sidebarPreferences.width = width
    if savesSidebar { SidebarPreferences.save(width: width) }
  }

  func windowDidBecomeKey(_ notification: Notification) {
    updateSubcallObservation()
    updateBridgeMotion()
    retryRecap()
  }
  func windowDidResignKey(_ notification: Notification) {
    dismissCompanionNotice()
    stopBridgeMotion()
    sidebarState.watchSubcalls(of: nil)
  }
  func windowDidChangeOcclusionState(_ notification: Notification) { updateWindowVisibility() }
  func windowDidMiniaturize(_ notification: Notification) { updateWindowVisibility() }
  func windowDidDeminiaturize(_ notification: Notification) { updateWindowVisibility() }

  func windowWillClose(_ notification: Notification) {
    findBar.dismiss(restoreFocus: false)
    activityPopover?.close()
    dismissCompanionNotice()
    stopBridgeMotion()
    setWindowVisibility(false)
    closePicker()
    shortcutGuide?.close()
    companionPopover?.close()
    quotaPopover?.close()
    changesPopover?.close()
    historyPopover?.close()
    closeSubcallDrawer(restoreFocus: false)
    sidebarState.stopTimeRefresh()
  }

  func updateWindowVisibility() {
    if !isWindowVisible { dismissCompanionNotice() }
    setWindowVisibility(isWindowVisible)
    if isWindowVisible { retryRecap() }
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
      scheduleExpiration()
    }
  }

  private func updateTimeRefresh() {
    updateBridgeMotion()
    sidebarState.updateTimeRefresh(
      windowVisible: isWindowVisible, sidebarVisible: !sidebar.isCollapsed,
      runningDrawer: subcallDrawer?.call.isRunning == true)
  }

  private var isWindowVisible: Bool {
    window.isVisible && !window.isMiniaturized && NSApp?.isHidden != true
      && window.occlusionState.contains(.visible)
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
      !$0.collapsed && visibleProjectAnchor($0.id) != nil
    }
    .map(\.id)
    if !visible.isEmpty { workspace.submit(.refreshGit(visible)) }
  }

  func restoreTerminalFocusIfNeeded() {
    // A transient panel has its own responder. Keep the underlying reader
    // and selection intact until the user explicitly returns to the terminal.
    guard subcallDrawer == nil, findBar.isHidden, let terminal, window.firstResponder !== terminal,
      !terminal.isHidden, !terminal.failed
    else { return }
    window.makeFirstResponder(terminal)
  }

  func openChanges(_ id: Int64) {
    guard canOpenDirectoryPanel else { return }
    activityPopover?.close()
    guard let workspace, let container = window.contentView,
      let project = snapshotValue?.projects.first(where: { $0.id == id }),
      project.git.state != AnyoneGitNotRepository.rawValue
    else { return }
    if changesPopover?.state.project.id == id { return }
    closePicker()
    shortcutGuide?.close()
    companionPopover?.close()
    quotaPopover?.close()
    historyPopover?.close()
    changesPopover?.close()
    let changes = WorkspaceChangesPopover(project: project, owner: window)
    changesPopover = changes
    changes.onDismiss = { [weak self, weak changes] in
      guard let self, self.changesPopover === changes else { return }
      self.changesPopover = nil
      self.restoreTerminalFocusIfNeeded()
    }
    changes.state.onOpen = { [weak self, weak changes] file in
      guard let self, let changes, self.changesPopover === changes,
        let snapshot = self.snapshotValue, changes.state.matchesProject(in: snapshot)
      else { return }
      changes.close()
      Task { [weak self] in
        let opened = await onUtility { NSWorkspace.shared.open(file.url(in: project.root)) }
        if !opened {
          self?.showCommandError("无法打开文件", "\(project.name) · \(file.displayPath)")
        }
      }
    }

    if let anchor = visibleProjectAnchor(id) {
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

  func visibleProjectAnchor(_ id: Int64) -> NSView? {
    guard !sidebar.isCollapsed,
      let view = sidebarState.projectAnchors.object(forKey: NSNumber(value: id)),
      view.window === window, !view.visibleRect.isEmpty
    else { return nil }
    return view
  }

  var historyHasKeyWindow: Bool { historyPopover?.isKeyWindow == true }
  var canReopenLatest: Bool { snapshotValue?.hasArchivedSessions == true && !historyReopening }

  @objc func openHistory() {
    activityPopover?.close()
    guard let workspace else { return }
    closePicker()
    shortcutGuide?.close()
    if let historyPopover {
      historyPopover.focusSearch()
      return
    }
    changesPopover?.close()
    companionPopover?.close()
    quotaPopover?.close()
    let history = WorkspaceHistoryPopover()
    historyPopover = history
    history.onDismiss = { [weak self, weak history] in
      guard let self, self.historyPopover === history else { return }
      self.historyPopover = nil
      self.restoreTerminalFocusIfNeeded()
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
    view.layer?.borderWidth = 1
    view.layer?.borderColor = NSColor.labelColor.withAlphaComponent(0.16).cgColor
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
      let source = snapshotValue?.projects.first(where: { $0.id == project })
    else { return nil }
    let state = WorkspaceChangesState(project: source)
    state.receive(list, finished: true)
    let view = WorkspaceChangesHostingView(state: state)
    view.layer?.borderWidth = 1
    view.layer?.borderColor = NSColor.labelColor.withAlphaComponent(0.16).cgColor
    view.layer?.cornerRadius = 10
    view.layer?.shadowOpacity = 0.4
    view.layer?.shadowRadius = 10
    let height = WorkspaceChangesView.height(for: list)
    let y =
      visibleProjectAnchor(project).map { container.convert($0.bounds, from: $0).midY }
      ?? container.bounds.maxY - 170
    view.frame = NSRect(
      x: sidebarHost.view.frame.width + 8, y: max(8, y - height / 2),
      width: WorkspaceChangesView.width, height: height)
    container.addSubview(view, positioned: .above, relativeTo: nil)
    defer { view.removeFromSuperview() }
    return snapshotPNG()
  }
}
