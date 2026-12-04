import AppKit
import SwiftUI

@MainActor
final class MainWindow: NSObject, NSWindowDelegate {
  let window: NSWindow
  private let split = NSSplitViewController()
  private let sidebarState = SidebarState()
  private lazy var sidebarHost = NSHostingController(
    rootView: WorkspaceSidebar(state: sidebarState))
  private var sidebar: NSSplitViewItem { split.splitViewItems[0] }
  private var sidebarPreferences = SidebarPreferences()
  private var restoringSidebar = false
  private var timeRefresh: Timer?
  private(set) var snapshotValue: WorkspaceSnapshot?
  private(set) var selection: UUID?
  private(set) var workspace: WorkspaceRuntime?
  var projectContext: Int64?
  private let addButton = NSButton(title: "添加项目", target: nil, action: nil)
  private var savesSidebar = false
  private let titleBar = NSHostingView(rootView: WorkspaceTitleBar())
  private let rowLabels: [NSTextField]
  private let status: NSTextField

  init(size: NSSize, terminal: TerminalView? = nil) {
    window = NSWindow(
      contentRect: NSRect(origin: .zero, size: size),
      styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView],
      backing: .buffered, defer: false)
    status = Self.label("", size: 13, color: .secondaryLabelColor)
    rowLabels = WelcomeState.kinds.map { _ in Self.label("", size: 14) }
    super.init()
    window.delegate = self
    sidebarHost.sizingOptions = []
    titleBar.sizingOptions = []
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
    sidebar.holdingPriority = .defaultHigh
    sidebar.preferredThicknessFraction = 300 / size.width
    split.addSplitViewItem(sidebar)

    let welcome = NSViewController()
    welcome.view = Self.pane(color: NSColor(srgbRed: 0.09, green: 0.10, blue: 0.13, alpha: 1))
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
    welcome.view.addSubview(panel)
    NSLayoutConstraint.activate(
      [
        panel.topAnchor.constraint(equalTo: welcome.view.topAnchor, constant: 48),
        panel.leadingAnchor.constraint(equalTo: welcome.view.leadingAnchor, constant: 36),
        panel.trailingAnchor.constraint(equalTo: welcome.view.trailingAnchor, constant: -36),
        // Let all rows use the available width so long paths truncate rather than disappear.
      ] + rows.map { $0.widthAnchor.constraint(equalTo: panel.widthAnchor) })
    if let terminal {
      let controller = NSViewController()
      controller.view = terminal
      split.addSplitViewItem(NSSplitViewItem(viewController: controller))
    } else {
      split.addSplitViewItem(NSSplitViewItem(viewController: welcome))
    }

    let topBar = Self.pane(color: NSColor(srgbRed: 0.12, green: 0.13, blue: 0.17, alpha: 1))
    let toggle = NSButton(
      image: NSImage(systemSymbolName: "sidebar.left", accessibilityDescription: "显示或隐藏边栏")!,
      target: self, action: #selector(toggleSidebar(_:)))
    toggle.isBordered = false
    toggle.contentTintColor = .secondaryLabelColor
    toggle.toolTip = "显示或隐藏边栏"
    titleBar.translatesAutoresizingMaskIntoConstraints = false
    toggle.translatesAutoresizingMaskIntoConstraints = false
    topBar.addSubview(titleBar)
    topBar.addSubview(toggle)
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
      split.view.topAnchor.constraint(equalTo: topBar.bottomAnchor),
      split.view.bottomAnchor.constraint(equalTo: root.bottomAnchor),
      split.view.leadingAnchor.constraint(equalTo: root.leadingAnchor),
      split.view.trailingAnchor.constraint(equalTo: root.trailingAnchor),
    ])

    window.title = "anyOne"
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
    sidebarHost.rootView.removeProject = { [weak self] id in self?.removeProject(id) }
    NotificationCenter.default.addObserver(
      self, selector: #selector(sidebarResized),
      name: NSSplitView.didResizeSubviewsNotification, object: split.splitView)
    update(WelcomeState())
  }

  func updateTitle(project: String?, session: WorkspaceSnapshot.Session?) {
    let updated = WorkspaceTitleBar(
      project: project, agent: session?.agentKind, model: session?.model, effort: session?.effort)
    if titleBar.rootView != updated { titleBar.rootView = updated }
  }

  func update(_ state: WelcomeState) {
    for (label, text) in zip(rowLabels, state.rows) {
      label.stringValue = text
    }
    status.stringValue = state.phase.text
  }

  func snapshot() -> Data? {
    guard let view = window.contentView else { return nil }
    view.layoutSubtreeIfNeeded()
    guard
      let bitmap = NSBitmapImageRep(
        bitmapDataPlanes: nil, pixelsWide: Int(view.bounds.width),
        pixelsHigh: Int(view.bounds.height),
        bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
        colorSpaceName: .deviceRGB,
        bytesPerRow: 0, bitsPerPixel: 0
      )
    else { return nil }
    bitmap.size = view.bounds.size
    view.cacheDisplay(in: view.bounds, to: bitmap)
    return bitmap.representation(using: .png, properties: [:])
  }

  func setVersion(_ version: String) {
    if sidebarState.version != version { sidebarState.version = version }
  }

  func setSidebarPreferences(_ preferences: SidebarPreferences, persist: Bool) {
    sidebarPreferences = preferences
    savesSidebar = persist
    restoreSidebarWidth()
    updateSidebar()
  }

  func connect(_ workspace: WorkspaceRuntime) {
    self.workspace = workspace
    sidebarState.canManage = true
    addButton.isHidden = false
    _ = workspace.observe { [weak self] snapshot in self?.updateWorkspace(snapshot) }
    if let snapshot = workspace.snapshot { updateWorkspace(snapshot) }
  }

  func updateWorkspace(_ snapshot: WorkspaceSnapshot) {
    snapshotValue = snapshot
    updateWorkspacePresentation()
  }

  func selectSession(_ id: UUID) {
    guard let session = snapshotValue?.sessions.first(where: { $0.id == id }) else { return }
    selection = id
    projectContext = session.projectID
    updateWorkspacePresentation()
  }

  func revealProject(_ id: Int64) {
    if sidebarPreferences.collapsed.contains(id) { toggleProject(id) }
  }

  private func updateWorkspacePresentation() {
    let session = selectedSession
    let project = snapshotValue?.projects.first { $0.id == session?.projectID }
    updateTitle(project: project?.name, session: session)
    updateSidebar()
  }

  private func updateSidebar() {
    let updated = WorkspaceSidebarContent(
      snapshot: snapshotValue, collapsed: sidebarPreferences.collapsed, selected: selection)
    if sidebarState.content != updated {
      sidebarState.content = updated
      updateTimeRefresh()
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
    if !sidebar.isCollapsed { restoreSidebarWidth() }
    restoringSidebar = false
    updateTimeRefresh()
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

  func windowDidChangeOcclusionState(_ notification: Notification) { updateTimeRefresh() }
  func windowDidMiniaturize(_ notification: Notification) { updateTimeRefresh() }
  func windowDidDeminiaturize(_ notification: Notification) { updateTimeRefresh() }
  func windowWillClose(_ notification: Notification) { stopTimeRefresh() }

  private func updateTimeRefresh() {
    guard !sidebar.isCollapsed, window.isVisible, !window.isMiniaturized,
      window.occlusionState.contains(.visible), !sidebarState.content.visibleSessions.isEmpty
    else {
      stopTimeRefresh()
      return
    }
    guard timeRefresh == nil else { return }
    refreshRelativeTime()
    let timer = Timer(
      timeInterval: 60, target: self, selector: #selector(refreshRelativeTime),
      userInfo: nil, repeats: true)
    timer.tolerance = 5
    timeRefresh = timer
    RunLoop.main.add(timer, forMode: .common)
  }

  @objc private func refreshRelativeTime() {
    sidebarState.now = Date()
  }

  private func stopTimeRefresh() {
    timeRefresh?.invalidate()
    timeRefresh = nil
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
