import AppKit
import CAnyoneCore
import SwiftUI

@MainActor
final class MainWindow: NSObject, NSWindowDelegate {
  let window: WorkspaceWindow
  private let split = NSSplitViewController()
  let sidebarState = SidebarState()
  private lazy var companion = CompanionController(main: self)
  let panels = WorkspacePanels()
  private var companionPopover: CompanionPopover? { panels.panel(.companion) }
  private var activityPopover: WorkspaceActivityPopover? { panels.panel(.activity) }
  private weak var activityAnchor: NSView?
  private weak var sidebarActivityAnchor: NSView?
  private enum ActivityOrigin {
    case run(WorkspaceSidebarContent.Run, file: WorkspaceFileReading.Point?)
    case unavailable(String)
  }
  private var activityOrigin: ActivityOrigin?
  private var activityDetail: UInt64?
  private(set) lazy var sidebarHost = NSHostingController(
    rootView: WorkspaceSidebar(state: sidebarState))
  var sidebar: NSSplitViewItem { split.splitViewItems[0] }
  private var sidebarPreferences = SidebarPreferences()
  private(set) var appearancePreferences = AppearancePreferences()
  private(set) var terminalFont = TerminalFont.standard
  var onTerminalFontChanged: ((TerminalFont) -> Void)?
  private lazy var sidebarCollapse = SidebarCollapseController(main: self, split: split)
  var sidebarTarget: Bool? { sidebarCollapse.target }
  private var sidebarFocusIntent: (revision: UInt64, input: Double)?
  private var sidebarCollapseObservation: NSKeyValueObservation?
  private(set) var snapshotValue: WorkspaceSnapshot?
  private var directoryChecks = WorkspaceDirectoryChecks()
  private(set) var selection: UUID? {
    didSet { if selection != oldValue { clearCopyConfirmation() } }
  }
  private(set) var selectionRevision: UInt64 = 0
  private var notificationVisit: UInt64?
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
  let terminalPane = WorkspaceTerminalPane()
  var fileReading: WorkspaceFileReading?
  var recentFiles: [UUID: WorkspaceFileReading.Location] = [:]
  var agentEnd: AgentEnd? { terminalPane.agentEnd }
  var pendingContinuations = Set<WorkspaceSnapshot.FinishedRun>()
  var endReview: (run: WorkspaceSnapshot.FinishedRun, token: UUID, plan: WorkspaceRecoveryPlan)?
  private lazy var drawers = SubcallDrawerController { [weak self] in self?.logCommandSender }
  var subcallDrawer: WorkspaceSubcallDrawer? { drawers.drawer }
  private var changesPopover: WorkspaceChangesPopover? { panels.panel(.changes) }
  private var launchPopover: LaunchPopover? { panels.panel(.launch) }
  private var quotaPopover: WorkspaceQuotaPopover? { panels.panel(.quota) }
  private weak var quotaAnchor: NSView?
  private weak var pathAnchor: NSView?
  private let toggle = HoverIconButton(
    symbol: "sidebar.left", accessibilityDescription: "显示或隐藏边栏")
  private var historyPopover: WorkspaceHistoryPopover? { panels.panel(.history) }
  private var shortcutGuide: WorkspaceShortcutPopover? { panels.panel(.shortcuts) }
  private weak var guideButton: NSView?
  private var historyReopening = false
  private let writePathToPasteboard: (String) -> Bool
  private var copyNoticeTask: Task<Void, Never>?
  private var expandedGitProjects: Set<Int64> = []
  private var gitSelection: UUID?
  typealias SubmitSubcallCommand = (WorkspaceRuntime.Command, WorkspaceRuntime.Completion?) -> Void
  private let submitSubcallCommand: SubmitSubcallCommand?
  private var logCommandSender: SubmitSubcallCommand? {
    submitSubcallCommand ?? workspace?.submit(_:completion:)
  }
  private let welcome = NSHostingView(rootView: WorkspaceWelcome())
  private(set) weak var welcomePresetButton: NSView?
  private(set) var focusFailure: WorkspaceError?
  private var savesSidebar = false
  var visibleSessionIDs: [UUID] { sidebarState.content.visibleSessions }
  let titleBar = NSHostingView(rootView: WorkspaceTitleBar(state: WorkspaceTitleBarState()))
  var titleBarState: WorkspaceTitleBarState { titleBar.rootView.state }
  let findBar = TerminalFindBar()
  private let systemMetricsView = WorkspaceSystemMetricsView()
  var titleContent: WorkspaceTitleBarContent { titleBarState.content }
  var displayedSystemMetrics: WorkspaceSnapshot.SystemMetrics { systemMetricsView.metrics }
  private(set) var titleDetail: WorkspaceTitleBarContent.Detail = .minimal
  var autoArchive: Bool { sidebarPreferences.autoArchive }
  var showsSystemMetrics: Bool { sidebarPreferences.systemMetrics }
  var quotaPreferences: QuotaPreferences { sidebarPreferences.quotas }
  var showsCompanion: Bool { sidebarPreferences.showsCompanion }
  var companionMotion: Bool { sidebarPreferences.companionMotion }
  var companionStyle: CompanionStyle { sidebarPreferences.companionStyle }
  var onCompanionMotionChanged: ((Bool) -> Void)?
  private var expirationTimer: Timer?
  private var mainWindowVisible = false
  // A failed replacement can leave the previous reader active in the core.
  // Keep ownership until an explicit revocation, including across retries.
  private var reader: (target: WorkspaceSnapshot.Reading, attempt: UUID)?
  private var readingScheduled = false
  /// The window's time source. An offscreen snapshot pins it to the snapshot's
  /// time and runs no expiration timers.
  private(set) var clock: () -> Date
  private var isPreview = false

  init(
    size: NSSize, terminal: TerminalView? = nil, instance: WorkspaceInstance = .standard,
    submitSubcallCommand: SubmitSubcallCommand? = nil,
    writePathToPasteboard: @escaping (String) -> Bool = { copyWorkspacePath($0) },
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
    self.writePathToPasteboard = writePathToPasteboard
    clock = titleClock
    super.init()
    window.delegate = self
    window.instance = instance
    titleBarState.instance = instance
    sidebarHost.sizingOptions = []
    sidebarHost.safeAreaRegions = []
    titleBar.sizingOptions = []
    titleBar.safeAreaRegions = []
    titleBarState.openActivity = { [weak self] in self?.toggleActivity() }
    titleBarState.goBack = { [weak self] in self?.returnFromActivity() }
    titleBarState.openHistory = { [weak self] in self?.openHistory() }
    titleBarState.openSettings = { [weak self] in self?.sidebarHost.rootView.openSettings() }
    titleBarState.openFind = { [weak self] in self?.openFind() }
    titleBarState.openExcerpt = { [weak self] in self?.toggleExcerpt() }
    panels.onChange = { [weak self] in
      self?.withdrawNotification()
      self?.companion.updateFlow()
      self?.updateReading()
    }
    findBar.onDismiss = { [weak self] in
      self?.titleBarState.searching = false
      self?.companion.updateFlow()
    }
    titleBarState.registerActivity = { [weak self] in self?.activityAnchor = $0 }
    titleBarState.openPath = { [weak self] in self?.showPathMenu() }
    titleBarState.registerPath = { [weak self] in self?.pathAnchor = $0 }
    titleBarState.openQuotas = { [weak self] in self?.toggleQuotas() }
    titleBarState.registerQuotas = { [weak self] in self?.quotaAnchor = $0 }
    systemMetricsView.setDetail(.minimal)
    titleBarState.onDetailChange = { [weak self] detail in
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
    welcome.rootView.openSession = { [weak self] entry in
      guard let self, selection == nil, window.attachedSheet == nil,
        let session = snapshotValue?.sessions.first(where: { $0.id == entry.id }),
        session.projectID == currentProject?.id, entry.matches(session)
      else { return }
      if entry.needsAttention {
        visitActivity(entry.id, expected: entry.row.activityTarget(), filter: entry.row.activity)
      } else {
        revealProject(session.projectID)
        selectSession(entry.id)
      }
    }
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
    terminalPane.onTerminalFocus = { [weak self] in self?.closeFile(returnToList: false) }
    terminalPane.setRecoverAction(target: self, action: #selector(recoverSelectedSession(_:)))
    terminalPane.onEndAction = { [weak self] run, action in
      self?.performEndAction(action, for: run)
    }
    terminalPane.install(welcome)
    if let terminal {
      terminalPane.install(terminal)
      welcome.isHidden = true
    }

    let topBar = ThemePane(DesignTokens.Surface.chrome)
    toggle.target = self
    toggle.action = #selector(toggleSidebar(_:))
    toggle.toolTip = "显示或隐藏边栏（⌃⌘S）"
    titleBar.translatesAutoresizingMaskIntoConstraints = false
    systemMetricsView.translatesAutoresizingMaskIntoConstraints = false
    toggle.translatesAutoresizingMaskIntoConstraints = false
    findBar.translatesAutoresizingMaskIntoConstraints = false
    topBar.addSubview(titleBar)
    topBar.addSubview(systemMetricsView)
    topBar.addSubview(toggle)
    content.addChild(split)
    root.addSubview(topBar)
    root.addSubview(split.view)
    // Float above the terminal. A narrow split must not move its divider or resize the PTY.
    root.addSubview(findBar)
    let findWidth = findBar.widthAnchor.constraint(
      equalToConstant: WorkspaceToolbarLayout.findWidth)
    findWidth.priority = .init(300)
    let findTop = findBar.topAnchor.constraint(equalTo: topBar.bottomAnchor, constant: 6)
    let findBottom = findBar.bottomAnchor.constraint(equalTo: root.bottomAnchor, constant: -8)
    findBar.onPlacement = { below in
      (below ? findTop : findBottom).isActive = false
      (below ? findBottom : findTop).isActive = true
    }
    topBar.translatesAutoresizingMaskIntoConstraints = false
    split.view.translatesAutoresizingMaskIntoConstraints = false
    NSLayoutConstraint.activate([
      topBar.topAnchor.constraint(equalTo: root.topAnchor),
      topBar.leadingAnchor.constraint(equalTo: root.leadingAnchor),
      topBar.trailingAnchor.constraint(equalTo: root.trailingAnchor),
      topBar.heightAnchor.constraint(equalToConstant: WorkspaceToolbarLayout.height),
      toggle.leadingAnchor.constraint(equalTo: topBar.leadingAnchor, constant: 83),
      toggle.centerYAnchor.constraint(equalTo: topBar.centerYAnchor),
      toggle.widthAnchor.constraint(equalToConstant: 28),
      toggle.heightAnchor.constraint(equalToConstant: 26),
      titleBar.topAnchor.constraint(equalTo: topBar.topAnchor),
      titleBar.bottomAnchor.constraint(equalTo: topBar.bottomAnchor),
      titleBar.leadingAnchor.constraint(equalTo: topBar.leadingAnchor),
      titleBar.trailingAnchor.constraint(equalTo: topBar.trailingAnchor),
      systemMetricsView.trailingAnchor.constraint(
        equalTo: topBar.trailingAnchor, constant: -WorkspaceToolbarLayout.inset),
      systemMetricsView.topAnchor.constraint(equalTo: topBar.topAnchor),
      systemMetricsView.bottomAnchor.constraint(equalTo: topBar.bottomAnchor),
      systemMetricsView.widthAnchor.constraint(equalToConstant: WorkspaceSystemMetricsView.width),
      findBar.trailingAnchor.constraint(equalTo: root.trailingAnchor, constant: -16),
      findBar.widthAnchor.constraint(lessThanOrEqualTo: terminalPane.widthAnchor, constant: -24),
      findWidth,
      findTop,
      findBar.heightAnchor.constraint(equalToConstant: 46),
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
    sidebarHost.rootView.toggleProject = { [weak self] id in
      guard let self else { return }
      if selectedSession == nil { projectContext = id }
      toggleProject(id)
    }
    sidebarHost.rootView.addProject = { [weak self] in self?.addProject(nil) }
    sidebarHost.rootView.dropProject = { [weak self] url in self?.addDroppedProject(url) }
    sidebarHost.rootView.newSession = { [weak self] id in
      self?.holdSidebarActivation()
      self?.projectPlus(id)
    }
    sidebarHost.rootView.openPickedDirectory = { [weak self] picked in
      guard let self, sidebarState.pickedDirectory == picked,
        snapshotValue?.projects.contains(where: {
          $0.id == picked.project && $0.root.utf8.elementsEqual(picked.root.utf8)
        }) == true
      else { return }
      showProfiles(for: picked.project, cwd: picked.cwd, fromProject: true)
    }
    sidebarHost.rootView.newTerminal = { [weak self] id in self?.newTerminal(in: id) }
    sidebarHost.rootView.openActivity = { [weak self] in self?.toggleActivity($0) }
    sidebarHost.rootView.openHistory = { [weak self] in self?.openHistory() }
    sidebarHost.rootView.registerActivity = { [weak self] in self?.sidebarActivityAnchor = $0 }
    sidebarHost.rootView.manageProject = { [weak self] group, action in
      self?.manageProject(group, action)
    }
    sidebarHost.rootView.selectSession = { [weak self] id in
      self?.holdSidebarActivation()
      self?.selectSession(id)
    }
    sidebarHost.rootView.leaveSidebar = { [weak self] in
      self?.holdSidebarActivation()
      self?.restoreTerminalFocusIfNeeded()
    }
    sidebarHost.rootView.visitBridge = { [weak self] in self?.visitBridge($0) }
    sidebarHost.rootView.openNotice = { [weak self] in self?.companion.openNotice($0) }
    sidebarHost.rootView.canInteract = { [weak self] in self?.companion.canInteract == true }
    sidebarHost.rootView.stroll = { [weak self] in self?.companion.stroll() }
    sidebarHost.rootView.showCompanion = { [weak self] in self?.showCompanion() }
    sidebarHost.rootView.companionMenu = { [weak self] in self?.companionMenu() }
    window.cancelTransientActions = { [weak self] in
      self?.withdrawNotification()
      self?.companion.guide.cancel()
    }
    window.onWorkspaceInteraction = { [weak self] in
      self?.withdrawNotification()
      guard let self, showsCompanion else { return }
      sidebarState.companion?.cancelPlayback()
      if sidebarState.allowCompanionTransitions {
        sidebarState.allowCompanionTransitions = false
      }
      companion.dismissNotice()
      companion.retryRecap()
      if !sidebarState.content.activity.working.isEmpty,
        !companion.resumesFlow || sidebarState.animateFlow
      {
        companion.updateFlow()
      }
    }
    sidebarHost.rootView.cancelGuide = { [weak self] in self?.companion.guide.cancel() }
    sidebarHost.rootView.renameSession = { [weak self] id in self?.renameSession(id) }
    sidebarHost.rootView.closeSession = { [weak self] id in self?.closeSession(id) }
    sidebarHost.rootView.openSubcall = { [weak self] call in self?.openSubcall(call) }
    sidebarHost.rootView.openChanges = { [weak self] id in self?.openChanges(id) }
    sidebarHost.rootView.restartDaemon = { [weak self] in self?.confirmDaemonRestart() }
    sidebarHost.rootView.openSettings = { [weak self] in self?.openSettings(.lastPage) }
    sidebarHost.rootView.showShortcuts = { [weak self] in self?.toggleShortcutGuide() }
    sidebarHost.rootView.registerShortcuts = { [weak self] in self?.guideButton = $0 }
    window.handleLogEscape = { [weak self] in
      guard let self, self.launchPopover == nil else { return false }
      return self.dismissFocusedSubcallDrawer()
    }
    window.handlePopoverKey = { [weak self] event in
      guard self?.isComposing == false else { return false }
      if let panel = self?.activityPopover { return panel.handle(event) }
      if let panel = self?.launchPopover { return panel.handle(event) }
      if self?.companionPopover != nil, event.keyCode == 53,
        event.modifierFlags.intersection([.command, .control, .option, .shift]).isEmpty
      {
        self?.panels.close(.companion)
        return true
      }
      if self?.shortcutGuide != nil, event.keyCode == 53,
        event.modifierFlags.intersection([.command, .control, .option, .shift]).isEmpty
      {
        self?.panels.close(.shortcuts)
        return true
      }
      if self?.quotaPopover != nil, event.keyCode == 53,
        event.modifierFlags.intersection([.command, .control, .option, .shift]).isEmpty
      {
        self?.panels.close(.quota)
        return true
      }
      if let excerpt: WorkspaceExcerptPanel = self?.panels.panel(.excerpt) {
        return excerpt.handle(event)
      }
      if let history = self?.historyPopover { return history.handle(event) }
      if let changes = self?.changesPopover { return changes.handle(event) }
      if let self, self.fileReading != nil, event.keyCode == 53,
        event.modifierFlags.intersection([.command, .control, .option, .shift]).isEmpty
      {
        self.closeFile(returnToList: true)
        return true
      }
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
    for (wake, sleep) in CompanionController.wakeSignals {
      for signal in [wake, sleep] {
        NSWorkspace.shared.notificationCenter.addObserver(
          self, selector: #selector(companionAvailabilityChanged(_:)), name: signal, object: nil)
      }
    }
    NotificationCenter.default.addObserver(
      self, selector: #selector(powerChanged),
      name: .NSProcessInfoPowerStateDidChange, object: nil)
    NotificationCenter.default.addObserver(
      self, selector: #selector(sidebarResized),
      name: NSSplitView.didResizeSubviewsNotification, object: split.splitView)
    sidebarCollapseObservation = sidebar.observe(\.isCollapsed) { [weak self] _, _ in
      MainActor.assumeIsolated {
        self?.companion.dismissNotice()
        self?.panels.close(.activity)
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
      fileReading == nil,
      terminal?.hasMarkedText() != true, terminal?.confirmingPaste != true,
      window.firstResponder === terminal || window.firstResponder === window
        || terminalPane.containsEndControl(window.firstResponder)
    else { return false }
    performEndAction(.resume, for: end.run)
    return true
  }

  var canFind: Bool {
    guard let terminal, fileReading == nil else { return false }
    return !terminal.isHidden && terminal.hasUsableWorkspaceBinding && !terminal.hasMarkedText()
      && !terminal.confirmingPaste && !isComposing && window.attachedSheet == nil
  }

  func openFind() {
    guard canFind, let terminal else { return }
    advanceSelectionRevision()
    panels.closeAll()
    companion.dismissNotice()
    closeSubcallDrawer(restoreFocus: false)
    titleBarState.searching = true
    findBar.show(for: terminal)
    companion.updateFlow()
  }

  private func updateExcerptAvailability(_ session: WorkspaceSnapshot.Session?, searchable: Bool) {
    let enabled = searchable && session?.canExcerpt == true && session?.agentKind != "shell"
    if titleBarState.hasExcerpt != enabled { titleBarState.hasExcerpt = enabled }
    if let open: WorkspaceExcerptPanel = panels.panel(.excerpt),
      !enabled || session.map(WorkspaceSidebarContent.Run.init) != open.run
    {
      panels.close(.excerpt)
    }
  }

  func toggleExcerpt() {
    if panels.open[.excerpt] != nil {
      panels.close(.excerpt)
      return
    }
    guard let workspace, let session = selectedSession, session.canExcerpt,
      session.agentKind != "shell", titleBarState.hasExcerpt, canFind, window.isKeyWindow,
      isWindowVisible,
      let project = snapshotValue?.projects.first(where: { $0.id == session.projectID })
    else { return }
    advanceSelectionRevision()
    findBar.dismiss(restoreFocus: true)
    panels.closeConflicts(with: .excerpt)
    companion.dismissNotice()
    closeSubcallDrawer(restoreFocus: false)
    let panel = WorkspaceExcerptPanel(session: session, project: project.name)
    titleBarState.excerptOpen = true
    panels.present(panel, as: .excerpt) { [weak self] in
      self?.titleBarState.excerptOpen = false
    }
    panel.show(in: window, trigger: titleBarState.excerptButton)
    panel.read(session, from: workspace)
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
    if !enabled { panels.close(.companion) }
    syncCompanion()
    if savesSidebar { SidebarPreferences.save(showsCompanion: enabled) }
    updateSidebar()
    companion.updateFlow()
  }

  func setCompanionStyle(_ style: CompanionStyle) {
    guard style != companionStyle else { return }
    sidebarPreferences.companionStyle = style
    sidebarState.companionStyle = style
    sidebarState.companion?.setStyle(style)
    if savesSidebar { SidebarPreferences.save(companionStyle: style, for: window.instance) }
  }

  func setCompanionMotion(_ enabled: Bool) {
    guard enabled != companionMotion else { return }
    companion.dismissNotice()
    sidebarState.companionMotion = enabled
    sidebarPreferences.companionMotion = enabled
    if savesSidebar { SidebarPreferences.save(companionMotion: enabled) }
    onCompanionMotionChanged?(enabled)
    companion.updateFlow()
  }

  func setSystemMetrics(_ enabled: Bool) {
    guard showsSystemMetrics != enabled else { return }
    sidebarPreferences.systemMetrics = enabled
    titleBarState.showSystemMetrics = enabled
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

  var isComposing: Bool {
    findBar.composing || historyPopover?.composing == true
      || launchPopover?.state.composing() == true || terminal?.hasMarkedText() == true
  }

  var canOpenDirectoryPanel: Bool {
    !isComposing && window.attachedSheet == nil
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
      let git = selectedGitProject?.git
      let tree = git?.matches(directory) == true ? git?.worktree : nil
      item.toolTip = WorkspaceDirectory.display(
        action == .changes ? tree ?? directory.path : directory.path)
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
      add("查看工作树改动", "square.stack.3d.up", .changes)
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
      copyDirectoryPath(directory)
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
    revealDirectory(path) { $0.titleContent.directory?.hasSameDestination(as: directory) == true }
  }

  func copyDirectoryPath(_ directory: WorkspaceDirectory, fromProject name: String? = nil) {
    clearCopyConfirmation()
    guard writePathToPasteboard(directory.path) else { return }
    // Animate success and expiry, never cancellation alongside a new path.
    let animation = MotionTokens.animation(.confirmation, reduceMotion: MotionTokens.reduceMotion)
    let label: String
    if titleContent.directory?.hasSameDestination(as: directory) == true {
      withAnimation(animation) { titleBarState.copiedDirectory = directory }
      label = WorkspaceTitleBarState.copyLabel
    } else if let name {
      withAnimation(animation) { sidebarState.copiedRoot = directory }
      label = "已拷贝「\(name)」的项目根路径"
    } else {
      return
    }
    NSAccessibility.post(
      element: window, notification: .announcementRequested,
      userInfo: [
        .announcement: label, .priority: NSAccessibilityPriorityLevel.medium.rawValue,
      ])
    copyNoticeTask = Task { @MainActor [weak self] in
      do { try await Task.sleep(for: MotionTokens.confirmationDwell) } catch { return }
      guard !Task.isCancelled else { return }
      withAnimation(animation) { self?.clearCopyConfirmation() }
    }
  }

  private func clearCopyConfirmation() {
    guard let task = copyNoticeTask else { return }
    task.cancel()
    copyNoticeTask = nil
    titleBarState.copiedDirectory = nil
    sidebarState.copiedRoot = nil
  }

  func revealDirectory(_ path: String, whileCurrent: @escaping (MainWindow) -> Bool) {
    Task { [weak self] in
      let url = await onUtility { Self.existingDirectory(path) }
      guard let self, whileCurrent(self), self.window.isVisible,
        self.window.attachedSheet == nil
      else { return }
      guard let url else {
        self.showCommandError("无法显示工作目录", "目录已移动或不可访问。")
        return
      }
      NSWorkspace.shared.activateFileViewerSelecting([url])
    }
  }

  func updateTitle() {
    let now = clock()
    let project = currentProject
    let subscriptions = quotaContent(now: now)
    let content = WorkspaceTitleBarContent(
      project: project, session: selectedSession, rootAliases: directoryChecks.rootAliases,
      subscriptions: subscriptions,
      launchDirectory: project.flatMap { launchDirectory(for: $0.id) },
      positionHint: selection.flatMap { sidebarState.content.positionHint(for: $0) })
    if copyNoticeTask != nil, let previous = titleContent.directory,
      content.directory?.hasSameDestination(as: previous) != true
    {
      clearCopyConfirmation()
    }
    if titleBarState.content != content { titleBarState.content = content }
    let balances = subscriptions.lowBalances(
      in: snapshotValue?.sessions ?? [], excluding: selection)
    if sidebarState.lowBalances != balances { sidebarState.lowBalances = balances }
    let back = returnSession.map { session in
      let name = snapshotValue?.projects.first(where: { $0.id == session.projectID })?.name
      return [name, WorkspacePresentation.title(session)].compactMap { $0 }.joined(separator: " › ")
    }
    if titleBarState.backTitle != back { titleBarState.backTitle = back }
    let issue: String? = if case .unavailable(let message) = activityOrigin { message } else { nil }
    if titleBarState.backIssue != issue { titleBarState.backIssue = issue }
    quotaPopover?.receive(subscriptions)
    if let companionPopover, let snapshotValue {
      companionPopover.receive(overview(snapshotValue, now: now))
    }
    if let expiry = sidebarState.notice?.quotaExpiresAt, expiry <= now { companion.dismissNotice() }
    scheduleExpiration()
  }

  private func quotaContent(now: Date) -> WorkspaceQuotaContent {
    WorkspaceQuotaContent(
      session: selectedSession, quotas: snapshotValue?.quotas ?? [], now: now,
      display: quotaPreferences, sessions: snapshotValue?.sessions ?? [])
  }

  func showPicker(
    _ picker: LaunchPickerState, at rect: NSRect, in anchor: NSView, edge: NSRectEdge,
    project: Int64? = nil
  ) {
    guard !isComposing, window.attachedSheet == nil else { return }
    advanceSelectionRevision()
    panels.closeConflicts(with: .launch)
    findBar.dismiss(restoreFocus: true)
    picker.onValidate = { [weak self, weak picker] path, revision in
      self?.workspace?.submit(.validateDirectory(projectID: project ?? 0, cwd: path)) {
        [weak picker] result in
        picker?.receiveDirectory(result, revision: revision)
      }
    }
    if let cwd = picker.directory, workspace != nil { picker.chooseDirectory(cwd) }
    let panel = LaunchPopover(picker, owner: window)
    sidebarState.launchProject = project
    panels.present(panel, as: .launch) { [weak self] in self?.sidebarState.launchProject = nil }
    panel.show(at: rect, in: anchor, edge: edge)
  }

  var pickingProfile: Bool { launchPopover != nil }
  func closePicker() { panels.close(.launch) }

  func openSettings(_ destination: SettingsDestination) {
    guard !isComposing, window.attachedSheet == nil else { return }
    advanceSelectionRevision()
    panels.closeAll()
    findBar.dismiss(restoreFocus: true)
    companion.dismissNotice()
    onOpenSettings?(destination)
  }

  func toggleShortcutGuide() {
    guard !isComposing else { return }
    findBar.dismiss(restoreFocus: true)
    panels.close(.activity)
    if shortcutGuide != nil {
      panels.close(.shortcuts)
      return
    }
    guard workspace != nil, isWindowVisible, window.attachedSheet == nil else { return }
    panels.closeConflicts(with: .shortcuts)
    advanceSelectionRevision()
    let guide = WorkspaceShortcutPopover()
    panels.present(guide, as: .shortcuts)
    if let guideButton, guideButton.window === window, !sidebar.isCollapsed,
      !guideButton.isHiddenOrHasHiddenAncestor, !guideButton.visibleRect.isEmpty
    {
      guide.show(from: guideButton, edge: .maxX)
    } else {
      guide.show(from: toggle, edge: .minY)
    }
  }

  @objc func toggleQuotas() {
    guard !isComposing else { return }
    findBar.dismiss(restoreFocus: true)
    panels.close(.activity)
    closePicker()
    panels.close(.shortcuts)
    panels.close(.companion)
    if quotaPopover != nil {
      panels.close(.quota)
      return
    }
    panels.closeConflicts(with: .quota)
    let now = clock()
    guard window.attachedSheet == nil, isWindowVisible else { return }
    advanceSelectionRevision()
    let panel = WorkspaceQuotaPopover(quotaContent(now: now))
    // The read-only popover never takes the workspace's first responder.
    // An outside click can also have focused a different control already.
    panels.present(panel, as: .quota) { [weak self] in self?.scheduleExpiration() }
    panel.show(in: titleBar, button: quotaAnchor)
    scheduleExpiration()
  }

  func scheduleExpiration() {
    let sidebarRefresh = sidebarState.lowBalances.values.compactMap(\.expiresAt).min()
    guard !isPreview, mainWindowVisible,
      let refresh = [
        titleContent.nextExpiration, sidebarRefresh, quotaPopover?.nextExpiration,
        companionPopover?.nextExpiration, sidebarState.notice?.quotaExpiresAt,
      ]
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
    launchPopover?.state.tools = state
  }

  var localTools: WelcomeState { welcome.rootView.state }

  func snapshotPNG() -> Data? {
    guard let view = window.contentView else { return nil }
    return UISnapshot.png(for: view)
  }

  func snapshotSidebarPNG(width: CGFloat, contrast: ColorSchemeContrast? = nil) -> Data? {
    let previousSidebar = sidebarHost.rootView.previewContrast
    let previousTheme = Theme.previewContrast
    sidebarHost.rootView.previewContrast = contrast
    if let contrast { Theme.previewContrast = contrast }
    defer {
      sidebarHost.rootView.previewContrast = previousSidebar
      Theme.previewContrast = previousTheme
    }
    sidebarPreferences.width = width
    sidebarCollapse.restoreWidth()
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
    clock = { now }
    isPreview = true
    sidebarState.expandedSubcalls = expandedSubcalls
    welcome.rootView.canAdd = true
    selection = selected
    updateWorkspace(snapshot)
    if let preview { terminalPane.install(preview) }
    if let find {
      titleBarState.searching = true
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
    sidebarState.companionStyle = preferences.companionStyle
    if titleBarState.showSystemMetrics != preferences.systemMetrics {
      titleBarState.showSystemMetrics = preferences.systemMetrics
    }
    sidebarCollapse.restoreWidth()
    updateSidebar()
    updateTitle()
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
    companion.dismissNotice()
    companion.updateFlow()
  }

  @objc nonisolated private func companionAvailabilityChanged(_ notification: Notification) {
    let name = notification.name
    DispatchQueue.main.async { [weak self] in self?.companion.availabilityChanged(name) }
  }

  @objc nonisolated private func powerChanged() {
    Task { @MainActor [weak self] in
      guard let self else { return }
      sidebarState.lowPower = ProcessInfo.processInfo.isLowPowerModeEnabled
      companion.dismissNotice()
      companion.updateFlow()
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
    terminal.onReadingFocusChanged = { [weak self] in
      self?.updateReading()
      self?.companion.updateFlow()
    }
    workspace.onDaemonCompatibilityChanged = { [weak self] in self?.updateSessionBanner() }
    workspace.onLaunchReview = { [weak self] review, reply in
      guard let self, self.window.isVisible, self.canOpenDirectoryPanel,
        review.recovery == nil || review.recovery == self.selection
      else {
        reply(false)
        return
      }
      let revision = self.selectionRevision
      let alert = Self.launchAlert(review, instance: self.window.instance)
      alert.beginCancelFirstSheet(for: self.window) { [weak self] response in
        reply(
          response == .alertSecondButtonReturn && self?.selectionRevision == revision
            && self?.window.isVisible == true)
      }
    }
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
    if let previous, previous.sessions.count < snapshot.sessions.count,
      isWindowVisible, window.isKeyWindow, !sidebar.isCollapsed, !sidebarState.lowPower,
      !MotionTokens.reduceMotion, !isPreview
    {
      let known = Set(previous.sessions.map(\.id))
      for row in snapshot.sessions where !known.contains(row.id) {
        sidebarState.noteArrival(row.id)
      }
    }
    let preferredProject = selectedSession?.projectID
    snapshotValue = snapshot
    if let copied = sidebarState.copiedRoot,
      !snapshot.projects.contains(where: {
        $0.id == copied.projectID && $0.root.utf8.elementsEqual(copied.root.utf8)
      })
    {
      clearCopyConfirmation()
    }
    if let picked = sidebarState.pickedDirectory,
      !snapshot.projects.contains(where: {
        $0.id == picked.project && $0.root.utf8.elementsEqual(picked.root.utf8)
      })
    {
      sidebarState.pickedDirectory = nil
    }
    terminalPane.retainReplayDismissals(in: snapshot.sessions)
    if case .run(let origin, _) = activityOrigin, returnSession == nil {
      let old = snapshot.sessions.first { $0.id == origin.id }
      let reason =
        if old == nil { "原会话已关闭。" } else if old?.displaced == true { "原会话已在别处打开。" } else {
          "原来的进程已结束或发生变化，未重新启动。"
        }
      activityOrigin = .unavailable(reason)
    }
    if workspace != nil { checkDirectoryAliases(in: snapshot) }
    updateSystemMetrics(snapshot.system)
    if let changes = changesPopover, !changes.state.matchesProject(in: snapshot) {
      panels.close(.changes)
    }
    reconcileFileReading(in: snapshot)
    if selection != nil, selectedSession == nil {
      selection = nil
      focusFailure = nil
      terminal?.bind(to: nil)
    }
    let oldSidebar = previous == nil ? nil : sidebarState.content
    updateWorkspacePresentation()
    companion.updateFlow()
    companion.update(snapshot, previous: oldSidebar)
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
    if let source = drawer.source {
      guard let current = WorkspaceSubcallDrawer.Source(drawer.call.session, in: snapshot),
        current.run == source.run
      else {
        closeSubcallDrawer(restoreFocus: subcallDrawerHasFocus)
        return
      }
      drawer.source = current
    }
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
    if drawer.timeline == nil, drawer.stream != stream { drawers.followLog(stream) }
    updateTimeRefresh()
  }

  static func daemonRestartAlert(
    aliveSessions: Int, instance: WorkspaceInstance = .standard
  ) -> NSAlert {
    let alert = NSAlert()
    alert.messageText = instance.title("更新守护进程？")
    alert.informativeText = "将结束 \(aliveSessions) 个运行中的会话。点开会话时会检查能否继续原对话，部分会话需要重新选择预设。"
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
    alert.beginCancelFirstSheet(for: window) { [weak self] response in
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
    guard sidebarPreferences.subcalls.autoOpen, subcallDrawer == nil, fileReading == nil,
      let terminal, terminal.inputSession?.id == selectedSession?.coreID
    else { return }
    let reading = drawers.revision
    let selected = selectionRevision
    terminal.whenSafeToPresent { [weak self] in
      guard let self, self.drawers.revision == reading, self.selectionRevision == selected,
        self.sidebarPreferences.subcalls.autoOpen, self.subcallDrawer == nil,
        self.fileReading == nil,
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

  private func withdrawNotification() {
    guard let request = notificationVisit else { return }
    notificationVisit = nil
    workspace?.withdrawNotification(request)
  }

  func visitNotification(
    _ target: WorkspaceNotificationTarget,
    completion: @escaping @MainActor (Bool) -> Void
  ) {
    withdrawNotification()
    guard let workspace, canOpenDirectoryPanel,
      target.runUS > 0, target.subcall != 0
    else {
      completion(false)
      return
    }
    let selected = selectionRevision
    // Already queued writes and focus reports keep their original binding.
    // User input arriving after this point cancels the visit at the window.
    notificationVisit = workspace.visitNotification(target) {
      [weak self, weak workspace, weak drawer = subcallDrawer] id, valid in
      guard let self, self.notificationVisit == id else {
        completion(false)
        return
      }
      self.notificationVisit = nil
      guard valid else {
        completion(false)
        return
      }
      guard self.workspace === workspace,
        self.subcallDrawer == nil || self.subcallDrawer === drawer,
        self.selectionRevision == selected,
        self.revealNotification(target, coreFocused: target.subcall == nil)
      else {
        workspace?.withdrawNotification(id)
        completion(false)
        return
      }
      completion(true)
    }
    if notificationVisit == nil { completion(false) }
  }

  @discardableResult
  func revealNotification(_ target: WorkspaceNotificationTarget, coreFocused: Bool = false) -> Bool
  {
    guard canOpenDirectoryPanel, let snapshot = snapshotValue, target.runUS > 0,
      let session = snapshot.sessions.first(where: { $0.id == target.session }),
      session.runUS == target.runUS, WorkspacePresentation.canVisitActivity(session),
      // Cold recovery publishes Starting with the previous timestamp before dispatch.
      session.lifecycle != AnyoneStarting.rawValue || session.coreID != nil
    else { return false }
    if let id = target.subcall {
      guard
        let call = snapshot.subcallsBySession[session.id]?.first(where: {
          $0.session == session.id && $0.id == id
        })
      else { return false }
      visitActivityDetail(call)
    } else {
      guard !coreFocused || snapshot.focused == session.id else { return false }
      revealProject(session.projectID)
      selectSession(session.id, from: coreFocused ? .focusedNotification : .activity)
    }
    return true
  }

  func openSubcall(_ requested: WorkspaceSnapshot.Subcall) {
    presentSubcall(requested, focus: true)
  }

  private func presentSubcall(_ requested: WorkspaceSnapshot.Subcall, focus: Bool) {
    guard let snapshot = snapshotValue,
      let call = snapshot.subcallsBySession[requested.session]?.first(where: {
        $0.id == requested.id
      })
    else { return }
    let source =
      call.session == selection ? nil : WorkspaceSubcallDrawer.Source(call.session, in: snapshot)
    guard !isComposing, call.session == selection || source != nil else { return }
    closeFile(returnToList: false)
    if let activityDetail, activityDetail != call.id { closeSubcallDrawer(restoreFocus: false) }
    findBar.dismiss(restoreFocus: false)
    if subcallDrawer?.call.id == call.id && subcallDrawer?.call.session == call.session {
      if focus {
        subcallDrawer?.focus()
        updateReading()
      }
      return
    }
    let drawer = WorkspaceSubcallDrawer(
      call: call, now: sidebarState.subcallNow, source: source,
      parentLabel: call.parentLabel(in: snapshot.subcallsBySession[call.session] ?? []))
    if let run = source?.run {
      drawer.onLocateParent = { [weak self, weak drawer] in
        guard let self, let drawer, self.subcallDrawer === drawer, self.canOpenDirectoryPanel,
          let current = self.snapshotValue?.sessions.first(where: { $0.id == run.id }),
          WorkspaceSidebarContent.Run(current) == run,
          WorkspacePresentation.canVisitActivity(current)
        else { return }
        self.revealProject(current.projectID)
        self.selectSession(
          current.id, from: self.activityDetail == drawer.call.id ? .activity : .direct)
      }
    }
    drawer.onClose = { [weak self] in self?.closeSubcallDrawer() }
    drawer.onStream = { [weak self] stream in self?.drawers.followLog(stream) }
    drawer.onTimeline = { [weak self] in self?.drawers.followTimeline() }
    drawer.onNewSession = { [weak self] sender in
      guard let self, self.window.attachedSheet == nil, let call = self.subcallDrawer?.call,
        let picker = self.profilePicker(for: call)
      else { return }
      self.showPicker(picker, at: sender.bounds, in: sender, edge: .minY)
    }
    drawers.attach(drawer)
    sidebarState.viewedSubcallID = call.id
    // The drawer can become first responder while the entry animation is
    // still hiding its evidence. Recheck the same drawer after presentation.
    CATransaction.begin()
    CATransaction.setCompletionBlock { [weak self, weak drawer] in
      DispatchQueue.main.async {
        guard let self, let drawer, self.subcallDrawer === drawer else { return }
        self.updateReading()
      }
    }
    terminalPane.showDrawer(drawer, animated: true)
    CATransaction.commit()
    if focus ? call.hasTimeline : call.timelineCandidate {
      drawers.followTimeline()
    } else {
      drawers.followLog(focus ? drawer.streams.first : call.automaticLog)
    }
    updateTimeRefresh()
    if focus { drawer.focus() }
    updateReading()
  }

  var subcallDrawerHasFocus: Bool {
    guard let drawer = subcallDrawer, let responder = window.firstResponder as? NSView else {
      return false
    }
    return responder === drawer || responder.isDescendant(of: drawer)
  }

  func readVisibleSubcallWarning() {
    guard let drawer = subcallDrawer, drawer.window === window, subcallDrawerHasFocus,
      window.isKeyWindow, isWindowVisible, window.attachedSheet == nil, panels.open.isEmpty,
      let snapshot = snapshotValue, snapshot.appActive, let send = logCommandSender
    else { return }
    let call = drawer.call
    let version = call.pendingWarning
    guard version != 0, drawer.submittedWarning != version,
      let parent = snapshot.sessions.first(where: { $0.id == call.session }),
      parent.runUS > 0, WorkspacePresentation.canVisitActivity(parent),
      snapshot.subcallsBySession[parent.id]?.contains(where: {
        $0.id == call.id && $0.pendingWarning == version
      }) == true, drawer.showsWarning
    else { return }
    drawer.displayIfNeeded()
    drawer.submittedWarning = version
    send(.readSubcallWarning(parent: parent.id, run: parent.runUS, call: call.id, version: version))
    {
      [weak drawer] result in
      if case .failure = result, drawer?.submittedWarning == version {
        drawer?.submittedWarning = nil
      }
    }
  }

  func dismissFocusedSubcallDrawer() -> Bool {
    guard let drawer = subcallDrawer, drawer.window === window, isWindowVisible,
      !drawer.isHiddenOrHasHiddenAncestor, !drawer.visibleRect.isEmpty, subcallDrawerHasFocus
    else { return false }
    closeSubcallDrawer()
    return true
  }

  private func closeSubcallDrawer(restoreFocus: Bool = true) {
    guard subcallDrawer != nil else { return }
    if activityDetail != nil {
      activityDetail = nil
      if case .run(_, nil) = activityOrigin, let origin = returnSession, origin.id == selection {
        activityOrigin = nil
        updateTitle()
      }
    }
    if launchPopover?.state.fromSubcall == true { closePicker() }
    drawers.close()
    sidebarState.viewedSubcallID = nil
    terminalPane.showDrawer(nil)
    if restoreFocus { restoreTerminalFocusIfNeeded() }
    updateTimeRefresh()
  }

  @discardableResult
  func advanceSelectionRevision() -> UInt64 {
    withdrawNotification()
    selectionRevision &+= 1
    return selectionRevision
  }

  var returnSession: WorkspaceSnapshot.Session? {
    guard case .run(let origin, _) = activityOrigin,
      let session = snapshotValue?.sessions.first(where: { $0.id == origin.id }),
      WorkspaceSidebarContent.Run(session) == origin,
      WorkspacePresentation.canVisitActivity(session)
    else { return nil }
    return session
  }

  private func rememberActivityOrigin() {
    guard activityOrigin == nil,
      let current = selectedSession, current.coreID != nil || current.finishedRunUS > 0,
      WorkspacePresentation.canVisitActivity(current)
    else { return }
    activityOrigin = .run(.init(current), file: fileReading?.point)
  }

  var canReturnFromActivity: Bool {
    activityOrigin != nil && canOpenDirectoryPanel
      && terminal?.hasPendingInput != true
  }

  func returnFromActivity() {
    guard canReturnFromActivity else { return }
    if case .unavailable(let issue) = activityOrigin {
      activityOrigin = nil
      updateTitle()
      showCommandError("无法返回原会话", issue)
      return
    }
    guard case .run(_, let point) = activityOrigin, let session = returnSession else { return }
    revealProject(session.projectID)
    selectSession(session.id)
    if let point, selection == session.id { restoreFile(point) }
  }

  enum SelectionSource {
    case direct, confirmedRecovery, activity, focusedNotification, launchResult
  }

  func selectSession(_ id: UUID, from source: SelectionSource = .direct) {
    guard !isComposing,
      let session = snapshotValue?.sessions.first(where: { $0.id == id })
    else { return }
    findBar.dismiss(restoreFocus: false)
    // A numbered shortcut can select a terminal without an outside click.
    // Never leave a search field covering the terminal that now owns input.
    panels.close(.history, .excerpt)
    // The launch already recorded the user's selection before the async request.
    let userInitiated = source != .launchResult
    if userInitiated { advanceSelectionRevision() }
    if (source == .activity || source == .focusedNotification) && id != returnSession?.id {
      if selection != id || fileReading != nil { rememberActivityOrigin() }
    } else if activityOrigin != nil {
      activityOrigin = nil
      if selection == id { updateTitle() }
    }
    closeFile(returnToList: false)
    if selection != id || activityDetail != nil {
      if selection != id {
        closePicker()
        panels.close(.changes)
        companion.dismissNotice()
      }
      activityDetail = nil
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
        switch source {
        case .focusedNotification: .alreadyFocused
        case .confirmedRecovery: .confirmed
        default:
          session.lifecycle == AnyoneDormant.rawValue && !session.adopted ? .ifNeeded : .never
        }
      terminal?.bind(to: id, recovery: recovery)
      updateWorkspacePresentation()
    }
    if let terminal, !terminal.failed {
      window.makeFirstResponder(terminal.isHidden ? window : terminal)
    }
  }

  func revealProject(_ id: Int64) {
    if sidebarPreferences.collapsed.contains(id) { toggleProject(id) }
  }

  func updateWelcome() {
    let hidden = selectedSession != nil
    if welcome.isHidden != hidden { welcome.isHidden = hidden }
    guard !hidden else { return }
    let project = currentProject.flatMap { current -> WorkspaceWelcome.Project? in
      guard let snapshotValue,
        let group = sidebarState.content.groups.first(where: { $0.id == current.id })
      else { return nil }
      return WorkspaceWelcome.Project(
        group, in: snapshotValue, activity: sidebarState.content.activity,
        directory: launchDirectory(for: group.id))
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

  func updateSessionBanner() {
    let session = selectedSession
    let calls = session.flatMap { snapshotValue?.subcallsBySession[$0.id] } ?? []
    if let session, session.agentKind != "shell", !session.adopted,
      let run = session.finishedRun, let workspace
    {
      if endReview?.run != run {
        let token = UUID()
        endReview = (run, token, .checking)
        workspace.submit(.inspectRecovery(run)) { [weak self] result in
          guard let self, endReview?.token == token, selectedSession?.finishedRun == run else {
            return
          }
          if case .success(.recovery(let plan)) = result {
            endReview = (run, token, plan)
          } else {
            endReview = (run, token, .unavailable("未能检查原对话，请重试。"))
          }
          updateSessionBanner()
        }
      }
    } else {
      endReview = nil
    }
    let plan = endReview?.plan ?? (isPreview ? .resume : .checking)
    let end = session.flatMap { AgentEnd($0, calls: calls, recovery: plan) }
    let hideTerminal = session == nil || end?.showsPage == true
    let attached =
      terminal?.hasUsableWorkspaceBinding ?? (isPreview && session?.coreID != nil)
    let searchable = !hideTerminal && attached
    if titleBarState.hasTerminal != searchable { titleBarState.hasTerminal = searchable }
    updateExcerptAvailability(session, searchable: searchable)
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
          closeAction: banner?.closeAction, recovery: banner?.recovery))
    } else {
      terminalPane.show(banner)
    }
    updateReading()
  }

  private var readingTarget: WorkspaceSnapshot.Reading? {
    guard mainWindowVisible, window.isKeyWindow, NSApp.isActive, isWindowVisible,
      window.attachedSheet == nil, panels.open.isEmpty, !subcallDrawerHasFocus, fileReading == nil,
      snapshotValue?.appActive == true, let session = selectedSession,
      snapshotValue?.focused == session.id, let target = session.reading
    else { return nil }
    if agentEnd?.showsPage == true || target.coreID == nil {
      guard let run = session.finishedRun, run.startedUS == target.runUS,
        agentEnd?.run == run || (session.agentKind == "shell" && terminal?.workspaceFailure == nil),
        terminalPane.exitMessageVisible,
        window.firstResponder === window || window.firstResponder === terminal
          || terminalPane.containsEndControl(window.firstResponder)
      else { return nil }
    } else {
      guard let terminal, window.firstResponder === terminal, terminal.inputFocused,
        session.visible, let core = target.coreID, terminal.inputSession?.id == core,
        !terminal.coveredByDetails, !terminal.isHiddenOrHasHiddenAncestor,
        terminal.cursor?.atLiveEdge != false
      else { return nil }
    }
    return target
  }

  // AppKit can report a key-window or responder change before the view's
  // observers run. Revoke immediately, then re-evaluate after the handoff.
  private func updateReading() {
    guard workspace != nil, !isPreview else { return }
    if readingTarget == nil { stopReading() }
    guard !readingScheduled else { return }
    readingScheduled = true
    DispatchQueue.main.async { [weak self] in
      guard let self else { return }
      self.readingScheduled = false
      if self.mainWindowVisible && NSApp.isActive && self.subcallDrawerHasFocus {
        self.stopReading()
        self.readVisibleSubcallWarning()
        return
      }
      guard let target = self.readingTarget else {
        self.stopReading()
        return
      }
      guard self.reader?.target != target else { return }
      if self.agentEnd?.showsPage == true || target.coreID == nil {
        self.terminalPane.displayIfNeeded()
        self.didPresent(target)
      } else if let core = target.coreID {
        self.terminal?.requestReadingFrame(coreID: core, version: target.version) { [weak self] in
          self?.didPresent(target)
        }
      }
    }
  }

  func fileReadingChanged() {
    updateReading()
    companion.updateFlow()
  }

  func copyPreviewPath(_ path: String) -> Bool { writePathToPasteboard(path) }

  private func didPresent(_ target: WorkspaceSnapshot.Reading) {
    guard readingTarget == target, reader?.target != target, let workspace else { return }
    let attempt = UUID()
    reader = (target, attempt)
    workspace.submit(.setReader(target)) { [weak self] result in
      guard let self, self.reader?.attempt == attempt, case .failure = result else { return }
      if self.readingTarget == target {
        self.stopReading()
      } else {
        // A stale failure must not cancel a newer presentation in flight.
        self.updateReading()
      }
    }
  }

  private func stopReading() {
    terminal?.cancelReadingFrame()
    if reader != nil {
      reader = nil
      workspace?.submit(.setReader(nil))
    }
  }

  func stop() async {
    panels.close(.excerpt)
    closeFile(returnToList: false)
    withdrawNotification()
    companion.dismissNotice()
    companion.stopFlow()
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
      var added = expanded.filter { !expandedGitProjects.contains($0) }
      expandedGitProjects = Set(expanded)
      if gitSelection != selection {
        gitSelection = selection
        if let id = selectedSession?.projectID, !added.contains(id) { added.insert(id, at: 0) }
      }
      if !added.isEmpty { workspace.submit(.refreshGit(added)) }
    }
  }

  // Pressing Return on a row can move the first responder synchronously.
  // Its repeats and release still belong to the sidebar, never to the new PTY.
  private func holdSidebarActivation() {
    guard let key = NSApp.currentEvent, key.window === window, key.type == .keyDown,
      [36, 49, 53, 76].contains(key.keyCode)
    else { return }
    window.holdPopoverKey(key.keyCode)
  }

  private func toggleProject(_ id: Int64) {
    companion.dismissNotice()
    if sidebarPreferences.collapsed.remove(id) == nil {
      sidebarPreferences.collapsed.insert(id)
    }
    if savesSidebar { SidebarPreferences.save(collapsed: sidebarPreferences.collapsed) }
    updateSidebar()
    updateTitle()
  }

  func visitBridge(_ point: BridgePoint) {
    guard showsCompanion, canOpenDirectoryPanel,
      sidebarState.content.bridge.contains(where: {
        $0.id == point.id && $0.root.utf8.elementsEqual(point.root.utf8)
      })
    else { return }
    companion.dismissNotice()
    revealProject(point.id)
    sidebarState.revealProject(point.id)
    companion.point(to: point.id)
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
    companion.dismissNotice()
    let quota = quotaPreferences
    workspace?.submit(
      .setCompanion(
        showsCompanion, quota.colorsLowBalance ? UInt8(clamping: quota.threshold) : 0,
        companionReminders))
  }

  var hasVisibleCompanion: Bool {
    showsCompanion && isWindowVisible && !sidebar.isCollapsed
  }

  private func overview(_ snapshot: WorkspaceSnapshot, now: Date) -> CompanionOverview {
    CompanionOverview(
      activity: sidebarState.content.activity, snapshot: snapshot,
      display: quotaPreferences, recap: companionReminders.recap, now: now)
  }

  func showCompanion() {
    guard showsCompanion, !isComposing, terminal?.hasPendingInput != true,
      let snapshot = snapshotValue, let dock = sidebarState.companion, dock.window === window,
      window.attachedSheet == nil, isWindowVisible, !sidebar.isCollapsed, sidebarTarget == nil
    else { return }
    if companionPopover != nil {
      panels.close(.companion)
      return
    }
    companion.dismissNotice()
    findBar.dismiss(restoreFocus: true)
    panels.closeConflicts(with: .companion)
    let content = overview(snapshot, now: clock())
    let panel = CompanionPopover(
      CompanionOverviewView(content: content) { [weak self] action in
        self?.performCompanionAction(action)
      })
    panels.present(panel, as: .companion) { [weak self] in self?.scheduleExpiration() }
    panel.show(from: dock)
    scheduleExpiration()
  }

  func performCompanionAction(_ action: CompanionOverviewView.Action) {
    panels.close(.companion)
    guard showsCompanion, terminal?.hasMarkedText() != true, terminal?.hasPendingInput != true
    else { return }
    switch action {
    case .waiting, .running:
      jumpToActivity(action == .waiting ? .waiting : .working)
    case .quotas: toggleQuotas()
    case .locate: companion.locate()
    }
  }

  func snapshotCompanionPNG(_ event: CompanionEvent) -> Data? {
    guard let snapshotValue,
      let notice = CompanionNotice(event, in: snapshotValue, now: clock())
    else { return nil }
    window.contentView?.layoutSubtreeIfNeeded()
    companion.present(notice, preview: true)
    defer { companion.dismissNotice() }
    return snapshotPNG()
  }

  func closeContext(for id: UUID) -> String {
    sidebarState.content.closeContext(for: id)
  }

  var nextActivity: UUID? {
    guard !isComposing else { return nil }
    let activity = sidebarState.content.activity
    if let drawer = subcallDrawer, activityDetail == drawer.call.id {
      return activity.next(after: drawer.call.session)
    }
    return activity.next
  }

  private func updateActivity() {
    let content = sidebarState.content
    if titleBarState.sidebarHidden != sidebar.isCollapsed {
      titleBarState.sidebarHidden = sidebar.isCollapsed
    }
    let activity = sidebar.isCollapsed ? content.activity.badges.first : nil
    if titleBarState.activity != activity { titleBarState.activity = activity }
    activityPopover?.receive(content)
  }

  private func toggleActivity(_ filter: WorkspaceSidebarContent.Activity.Kind? = nil) {
    if let activityPopover, activityPopover.filter == filter {
      panels.close(.activity)
      return
    }
    guard sidebarTarget == nil, isWindowVisible,
      let anchor = sidebar.isCollapsed ? activityAnchor : sidebarActivityAnchor,
      anchor.window === window, window.attachedSheet == nil,
      !isComposing, !sidebarState.content.activity.ordered.isEmpty,
      terminal?.hasPendingInput != true
    else { return }
    findBar.dismiss(restoreFocus: true)
    panels.closeConflicts(with: .activity)
    if let filter, sidebarState.content.activity[filter].isEmpty { return }
    advanceSelectionRevision()
    let panel = WorkspaceActivityPopover(
      content: sidebarState.content, owner: window, filter: filter)
    panels.present(panel, as: .activity)
    panel.onVisit = { [weak self, weak panel] id in
      // Closing can enqueue a terminal focus report. Check pending input first.
      guard let self, let panel, self.activityPopover === panel, self.sidebarTarget == nil,
        self.terminal?.hasPendingInput != true, self.canOpenDirectoryPanel,
        let item = panel.item(id)
      else { return }
      let filter = panel.filter
      if let filter, !self.sidebarState.content.activity[filter].contains(id) { return }
      self.panels.close(.activity)
      self.visitActivity(id, expected: item.target, filter: filter)
    }
    panel.show(in: sidebar.isCollapsed ? titleBar : sidebarHost.view, from: anchor)
  }

  func jumpToActivity(_ kind: WorkspaceSidebarContent.Activity.Kind? = nil) {
    let activity = sidebarState.content.activity
    let target: UUID?
    if let kind {
      target = WorkspacePresentation.cycle(activity[kind], from: selection, by: 1)
    } else {
      target = nextActivity
    }
    guard let target else { return }
    visitActivity(target, filter: kind)
  }

  func visitActivity(
    _ target: UUID, expected: WorkspaceSidebarContent.Activity.Target? = nil,
    filter: WorkspaceSidebarContent.Activity.Kind? = nil
  ) {
    let content = sidebarState.content
    guard canOpenDirectoryPanel, content.activity.contains(target),
      let session = snapshotValue?.sessions.first(where: { $0.id == target }),
      WorkspacePresentation.canVisitActivity(session),
      let group = content.groups.first(where: { $0.id == session.projectID }),
      let row = group.sessions.first(where: { $0.id == target }),
      row.run == WorkspaceSidebarContent.Run(session)
    else { return }
    if let filter, !content.activity[filter].contains(target) { return }
    let matched = row.activityTarget(in: filter)
    if let expected, expected != matched { return }
    if let subcall = matched.subcall {
      guard let call = row.subcalls.first(where: { $0.id == subcall && $0.session == target })
      else { return }
      visitActivityDetail(call)
      return
    }
    revealProject(session.projectID)
    if selection == target { sidebarState.revealSelection() }
    selectSession(target, from: .activity)
  }

  private func visitActivityDetail(_ call: WorkspaceSnapshot.Subcall) {
    if selection != call.session || fileReading != nil {
      rememberActivityOrigin()
      activityDetail = call.id
      updateTitle()
    }
    openSubcall(call)
  }

  @objc func toggleSidebar(_ sender: Any?) {
    closePicker()
    panels.close(.activity)
    panels.close(.companion)
    companion.dismissNotice()
    companion.stopFlow()
    panels.close(.shortcuts)
    sidebarFocusIntent =
      sender == nil && sidebar.isCollapsed && !isComposing && findBar.isHidden
      ? (selectionRevision, window.lastTerminalInput) : nil
    sidebarCollapse.toggle(
      animated: isWindowVisible && !window.inLiveResize
        && !NSWorkspace.shared.accessibilityDisplayShouldReduceMotion)
  }

  var sidebarWidth: CGFloat { sidebarPreferences.width }

  func sidebarDidSettle(expanded: Bool) {
    if expanded {
      sidebarState.revealSelection()
      if let intent = sidebarFocusIntent, intent.revision == selectionRevision,
        intent.input == window.lastTerminalInput, window.isKeyWindow, !isComposing,
        terminal?.hasPendingInput != true, panels.open.isEmpty, findBar.isHidden
      {
        sidebarState.focusRequest &+= 1
      }
    }
    sidebarFocusIntent = nil
    companion.updateFlow()
    companion.retryRecap()
  }

  @objc private func sidebarResized() {
    companion.dismissNotice()
    guard !sidebarCollapse.isMovingDivider, sidebarTarget == nil, !sidebar.isCollapsed,
      window.isVisible
    else {
      return
    }
    let width = sidebarHost.view.frame.width
    guard (240...420).contains(width), width != sidebarPreferences.width else { return }
    sidebarPreferences.width = width
    if savesSidebar { SidebarPreferences.save(width: width) }
  }

  func windowDidBecomeKey(_ notification: Notification) {
    updateReading()
    updateSubcallObservation()
    companion.updateFlow()
    companion.retryRecap()
  }

  func windowDidResignKey(_ notification: Notification) {
    panels.close(.excerpt)
    withdrawNotification()
    stopReading()
    window.draggingSelection = false
    clearCopyConfirmation()
    companion.dismissNotice()
    companion.stopFlow()
    sidebarState.watchSubcalls(of: nil)
  }
  func windowWillStartLiveResize(_ notification: Notification) {
    companion.dismissNotice()
    companion.stopFlow()
  }
  func windowDidEndLiveResize(_ notification: Notification) { companion.updateFlow() }
  func windowWillBeginSheet(_ notification: Notification) {
    companion.dismissNotice()
    withdrawNotification()
    stopReading()
    companion.stopFlow()
  }
  func windowDidEndSheet(_ notification: Notification) {
    updateReading()
    companion.updateFlow()
  }
  func windowDidChangeOcclusionState(_ notification: Notification) { updateWindowVisibility() }
  func windowDidMiniaturize(_ notification: Notification) { updateWindowVisibility() }
  func windowDidDeminiaturize(_ notification: Notification) { updateWindowVisibility() }

  func windowWillClose(_ notification: Notification) {
    closeFile(returnToList: false)
    clearCopyConfirmation()
    advanceSelectionRevision()
    findBar.dismiss(restoreFocus: false)
    panels.close(.activity)
    companion.dismissNotice()
    companion.stopFlow()
    setWindowVisibility(false)
    panels.closeAll()
    closeSubcallDrawer(restoreFocus: false)
    sidebarState.stopTimeRefresh()
  }

  func updateWindowVisibility() {
    if !isWindowVisible {
      panels.close(.excerpt)
      companion.dismissNotice()
    }
    setWindowVisibility(isWindowVisible)
    if isWindowVisible { companion.retryRecap() }
    updateSubcallObservation()
    updateTimeRefresh()
  }

  private func setWindowVisibility(_ visible: Bool) {
    guard visible != mainWindowVisible else { return }
    mainWindowVisible = visible
    if !visible { stopReading() }
    workspace?.submit(.setWindowVisible(visible))
    if visible {
      updateReading()
      updateTitle()
    } else {
      if let metrics = snapshotValue?.system { updateSystemMetrics(metrics) }
      scheduleExpiration()
    }
  }

  private func updateTimeRefresh() {
    companion.updateFlow()
    sidebarState.updateTimeRefresh(
      windowVisible: isWindowVisible, sidebarVisible: !sidebar.isCollapsed,
      runningDrawer: subcallDrawer?.call.isRunning == true)
  }

  var isWindowVisible: Bool {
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
    guard let workspace, window.isVisible, !window.isMiniaturized else {
      return
    }
    var visible = sidebarState.content.groups.filter {
      !$0.collapsed && visibleProjectAnchor($0.id) != nil
    }
    .map(\.id)
    if let id = selectedSession?.projectID, !visible.contains(id) { visible.insert(id, at: 0) }
    if !visible.isEmpty { workspace.submit(.refreshGit(visible)) }
  }

  func restoreTerminalFocusIfNeeded() {
    guard panels.open.isEmpty, !isComposing, window.attachedSheet == nil else { return }
    if let fileReading {
      fileReading.view.focusReading()
      return
    }
    // A transient panel has its own responder. Keep the underlying reader
    // and selection intact until the user explicitly returns to the terminal.
    guard subcallDrawer == nil, findBar.isHidden, let terminal, window.firstResponder !== terminal,
      !terminal.isHidden, !terminal.failed
    else { return }
    window.makeFirstResponder(terminal)
  }

  func openChanges(_ id: Int64, returning: WorkspaceFileReading.Location? = nil) {
    guard canOpenDirectoryPanel else { return }
    panels.close(.activity)
    guard let workspace, let container = window.contentView,
      let project = snapshotValue?.projects.first(where: { $0.id == id }),
      project.git.state != AnyoneGitNotRepository.rawValue
    else { return }
    if changesPopover?.state.project.id == id { return }
    advanceSelectionRevision()
    closeFile(returnToList: false)
    findBar.dismiss(restoreFocus: true)
    panels.closeConflicts(with: .changes)
    let session = selectedSession.flatMap { $0.projectID == id ? $0 : nil }
    let changes = WorkspaceChangesPopover(project: project, owner: window, session: session)
    if let location = returning ?? selection.flatMap({ recentFiles[$0] }),
      location.project == id, location.matches(window: self)
    {
      changes.state.preferredFile = (location.tree, location.branch, location.file.id)
    }
    changes.state.onPreview = { [weak self, weak changes] file in
      guard let self, let changes, self.changesPopover === changes, self.canOpenDirectoryPanel,
        self.terminal?.hasPendingInput != true, let snapshot = self.snapshotValue,
        changes.state.matchesProject(in: snapshot), let list = changes.state.list,
        let tree = list.worktree, list.revision != 0
      else { return }
      let location = WorkspaceFileReading.Location(
        project: id, root: project.root, cwd: changes.state.cwd, tree: tree,
        branch: list.branch, file: file,
        run: self.selectedSession.map(WorkspaceSidebarContent.Run.init))
      self.closeSubcallDrawer(restoreFocus: false)
      self.findBar.dismiss(restoreFocus: false)
      self.panels.close(.changes)
      self.showFile(location, revision: list.revision)
    }
    panels.present(changes, as: .changes) { [weak self] in self?.restoreTerminalFocusIfNeeded() }
    changes.state.onOpen = { [weak self, weak changes] file in
      guard let self, let changes, self.changesPopover === changes,
        let snapshot = self.snapshotValue, changes.state.matchesProject(in: snapshot),
        let list = changes.state.list, let tree = list.worktree
      else { return }
      changes.state.opening = true
      workspace.submit(.checkChange(id, list.revision, file.path)) {
        [weak self, weak changes] result in
        guard let self, let changes, self.changesPopover === changes,
          let snapshot = self.snapshotValue, changes.state.matchesProject(in: snapshot)
        else { return }
        changes.state.opening = false
        guard case .success(.done) = result, changes.state.list?.revision == list.revision else {
          changes.invalidate("文件或工作树已变化，请重新打开改动清单")
          workspace.submit(.refreshGit([id]))
          return
        }
        guard let url = file.url(in: tree) else {
          changes.invalidate("文件名无法无损转换，无法在外部打开")
          return
        }
        self.panels.close(.changes)
        Task { [weak self] in
          let opened = await onUtility { NSWorkspace.shared.open(url) }
          if !opened {
            self?.showCommandError("无法打开文件", "\(project.name) · \(file.displayPath)")
          }
        }
      }
    }

    if let anchor = visibleProjectAnchor(id) {
      changes.show(relativeTo: anchor.visibleRect, of: anchor)
    } else {
      let top = NSRect(x: 12, y: container.bounds.maxY - 86, width: 1, height: 28)
      changes.show(relativeTo: top, of: container)
    }
    workspace.submit(.cachedChanges(id)) { [weak self, weak changes] result in
      guard let changes, self?.changesPopover === changes else { return }
      if case .success(.changes(let project, let list)) = result, project == id {
        changes.receive(list, finished: false)
      }
    }
    workspace.submit(.listChanges(id)) { [weak self, weak changes] result in
      guard let changes, self?.changesPopover === changes else { return }
      if case .success(.changes(let project, let list)) = result, project == id {
        changes.receive(list, finished: true)
      } else {
        changes.receive(nil, finished: true)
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
    guard let workspace, !isComposing, window.attachedSheet == nil else { return }
    panels.close(.activity)
    findBar.dismiss(restoreFocus: true)
    advanceSelectionRevision()
    closePicker()
    panels.close(.shortcuts)
    if let historyPopover {
      historyPopover.focusSearch()
      return
    }
    panels.closeConflicts(with: .history)
    let history = WorkspaceHistoryPopover()
    panels.present(history, as: .history) { [weak self] in
      self?.restoreTerminalFocusIfNeeded()
    }
    history.state.onQuery = { [weak self, weak workspace] filter, completion in
      workspace?.submit(
        .listHistory(preferredProject: self?.selectedSession?.projectID, filter: filter),
        completion: completion)
    }
    history.state.onOpen = { [weak self] id in self?.reopenSession(id) }
    history.show(from: titleBar)
    history.state.search("")
  }

  func reopenSession(_ id: UUID?) {
    guard let workspace, !historyReopening, !isComposing else { return }
    if let id, let history = historyPopover?.state,
      let item = history.rows.first(where: { $0.id == id }), item.recovery.needsReview
    {
      guard !history.loading else { return }
      let filter = history.filter
      panels.close(.history)
      if item.recovery == .choosePreset {
        showProfiles(for: item.projectID, cwd: item.cwd)
      } else {
        showRecoveryOptions(item.recovery.detail, project: item.projectID, cwd: item.cwd) {
          [weak self] in
          self?.openHistory()
          if !filter.isEmpty { self?.historyPopover?.setFilter(filter) }
        }
      }
      return
    }
    historyReopening = true
    historyPopover?.state.setReopenError(nil)
    let revision = advanceSelectionRevision()
    let source = historyPopover
    source?.state.opening = true
    let filterRevision = source?.state.filterRevision
    workspace.submit(.reopenSession(id)) { [weak self] result in
      guard let self else { return }
      self.historyReopening = false
      source?.state.opening = false
      // Unarchiving and focusing are separate. A later action can take
      // focus while the core is checking the original transcript. Keep
      // the returned row dormant and leave the newer interaction intact.
      guard self.selectionRevision == revision, self.window.isVisible,
        self.window.attachedSheet == nil, self.historyPopover === source,
        source?.composing != true, source?.state.filterRevision == filterRevision
      else { return }
      switch result {
      case .success(.session(let id)):
        guard let project = self.snapshotValue?.sessions.first(where: { $0.id == id })?.projectID
        else { return }
        self.panels.close(.history)
        self.revealProject(project)
        self.selectSession(id)
      case .failure(let error):
        if let history = self.historyPopover?.state {
          history.search(history.filter)
        } else {
          self.openHistory()
        }
        self.historyPopover?.state.setReopenError(error)
      default: break
      }
    }
  }

  func snapshotHistoryPNG(_ rows: [WorkspaceHistoryRow], now: Date) -> Data? {
    guard let container = window.contentView else { return nil }
    let panel = WorkspaceHistoryPopover(now: now)
    panel.state.receive(rows)
    container.layoutSubtreeIfNeeded()
    panel.show(from: titleBar)
    defer { panel.close() }
    return snapshotPNG()
  }

  func snapshotChangesPNG(project: Int64, list: WorkspaceGitChanges) -> Data? {
    guard let container = window.contentView,
      let source = snapshotValue?.projects.first(where: { $0.id == project })
    else { return nil }
    let state = WorkspaceChangesState(project: source)
    state.onPreview = { _ in }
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
