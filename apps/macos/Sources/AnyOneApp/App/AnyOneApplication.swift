import AppKit
import CAnyoneCore
import QuartzCore

@MainActor
public enum AnyOneApplication {
  public static func run() {
    Log.receiveCoreDiagnostics()
    let args = CommandLine.arguments.dropFirst()
    let launchArgs = args.drop(while: { $0.hasPrefix("-psn_") })
    // Do not strip arguments belonging to the spawned program.
    let options: LaunchOptions
    do {
      options = try LaunchOptions(
        launchArgs.first == "--run" ? Array(launchArgs) : args.filter { !$0.hasPrefix("-psn_") })
    } catch {
      FileHandle.standardError.write(Data(error.diagnostic.utf8))
      exit(EX_USAGE)
    }
    if case .sessions = options.mode {
      Task { await printSessions() }
      dispatchMain()  // No NSApplication, window or Dock entry for this mode.
    }
    let app = NSApplication.shared
    let delegate = ApplicationDelegate(mode: options.mode)
    app.delegate = delegate
    switch options.mode {
    case .snapshot, .fixture: app.setActivationPolicy(.prohibited)
    default: app.setActivationPolicy(.regular)
    }
    withExtendedLifetime(delegate) { app.run() }
  }

  private static func printSessions() async -> Never {
    let result = await listSessions()
    let status = await onUtility {
      do {
        let sessions = try result.get()
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys]
        var json = try encoder.encode(sessions)
        json.append(0x0a)
        try FileHandle.standardOutput.write(contentsOf: json)
        return EXIT_SUCCESS
      } catch {
        let reason =
          switch error as? TerminalSessionError {
          case .list(UInt32(AnyoneDaemonIncompatible.rawValue)): "守护进程版本不兼容"
          case .list(let status): "无法列出会话（状态码 \(status)）"
          default: "无法列出会话"
          }
        FileHandle.standardError.write(Data("anyOne: \(reason)\n".utf8))
        return EXIT_FAILURE
      }
    }
    exit(status)
  }

  private static func listSessions() async -> Result<[DaemonSessionInfo], TerminalSessionError> {
    let (results, completion) = AsyncStream.makeStream(
      of: Result<[DaemonSessionInfo], TerminalSessionError>.self,
      bufferingPolicy: .bufferingOldest(1))
    let runtime = await onUtility {
      try? TerminalRuntime(events: TerminalEvents(sessions: { completion.yield($0) }))
    }
    guard let runtime else { return .failure(.runtime) }
    defer { withExtendedLifetime(runtime) {} }
    do {
      try runtime.listSessions()
    } catch {
      return .failure(error as? TerminalSessionError ?? .runtime)
    }
    var iterator = results.makeAsyncIterator()
    return await iterator.next() ?? .failure(.runtime)
  }
}

@MainActor
private final class ApplicationDelegate: NSObject, NSApplicationDelegate {
  private let mode: LaunchOptions.Mode
  private let instance = WorkspaceInstance.current
  private var mainWindow: MainWindow?
  private var terminal: TerminalView?
  private var workspace: WorkspaceRuntime?
  private var storeRebuiltPending = false
  private let updates = UpdateMenu()
  private var profileSettings: ProfileSettingsWindow?
  private var openingWorkspace: Task<Void, Never>?
  private var welcomeObserver: UUID?
  private var terminating = false
  private var notifications: WorkspaceNotifications?
  private var notificationSelection: WorkspaceNotificationTarget?
  private var subcallPreferences = SubcallPreferences()
  private let sleepAssertion = WorkspaceSleepAssertion()
  private var state = WelcomeState()
  private var displayLink: CADisplayLink?
  private var submittedAt: CFTimeInterval = 0
  private var firstFrameAt: TimeInterval?

  init(mode: LaunchOptions.Mode) {
    self.mode = mode
  }

  func applicationWillFinishLaunching(_ notification: Notification) {
    switch mode {
    case .sessions, .fixture, .snapshot, .run, .attach: return
    case .window, .report: makeWindow()
    }
  }

  private func makeWindow() {
    // Submit the first window as early as AppKit allows; do not await the core.
    let main = MainWindow(
      size: NSSize(width: 1080, height: 720), terminal: terminal, instance: instance)
    mainWindow = main
    main.onTerminalFontChanged = { [weak self, instance] size in
      size.save(for: instance)
      if let state = self?.profileSettings?.state, state.fontSize != size { state.fontSize = size }
    }
    main.onCompanionMotionChanged = { [weak self] enabled in
      if let state = self?.profileSettings?.state, state.motion != enabled {
        state.motion = enabled
      }
    }
    main.onOpenSettings = { [weak self] in self?.presentSettings($0) }
    main.window.contentMinSize = NSSize(width: 720, height: 440)
    main.window.animationBehavior = .none
    main.window.center()
    // Don't order or activate a second normal window while checking the lock.
    if case .window = mode {
      notifications = WorkspaceNotifications(instance: instance) { [weak self] id in
        guard let self, !self.terminating else { return }
        self.notificationSelection = id
        self.selectNotifiedSession()
      }
      notifications?.companionVisible = { [weak main] in main?.hasVisibleCompanion == true }
      return
    }
    showWindow()
    if case .report = mode {
      submittedAt = CACurrentMediaTime()
      let link = main.window.displayLink(target: self, selector: #selector(displayTick(_:)))
      displayLink = link
      link.add(to: .main, forMode: .common)
    }
  }

  func applicationDidFinishLaunching(_ notification: Notification) {
    switch mode {
    case .fixture(let fixture):
      Task {
        let success = await onUtility {
          do {
            try fixture.render()
            return true
          } catch {
            FileHandle.standardError.write(
              Data("anyOne: fixture rendering failed (\(error))\n".utf8))
            return false
          }
        }
        if success { NSApp.terminate(nil) } else { exit(EXIT_FAILURE) }
      }
      return
    case .sessions: return
    case .snapshot(let snapshot):
      Task {
        do {
          try await snapshot.render()
          NSApp.terminate(nil)
        } catch {
          await onUtility {
            FileHandle.standardError.write(Data("anyOne: 无法输出界面截图（\(error)）\n".utf8))
          }
          exit(EXIT_FAILURE)
        }
      }
      return
    case .run, .attach:
      Task {
        let (size, appearance) = await onUtility { [instance] in
          (TerminalFont.load(for: instance), AppearancePreferences.load(for: instance))
        }
        guard !terminating else { return }
        NSApp.appearance = appearance.mode.native
        switch mode {
        case .run(let argv, let cwd): terminal = TerminalView(launch: .spawn(argv, cwd: cwd))
        case .attach(let uuid): terminal = TerminalView(launch: .attach(uuid))
        default: return
        }
        // Set defaults before attachment can trigger the first PTY query.
        terminal?.setFontSize(size)
        terminal?.setTerminalStyle(appearance.style(for: NSApp.effectiveAppearance))
        makeWindow()
        mainWindow?.setAppearance(appearance, persist: false)
        mainWindow?.configureStandaloneFont(size)
        NSApp.activate(ignoringOtherApps: true)
        installMenu()
        await onUtility {
          FileHandle.standardError.write(
            Data("窗口已打开；如果没看到，按 ⌘Tab 切换到 anyOne\n".utf8))
        }
      }
      return
    case .window:
      openingWorkspace = Task { await openWorkspace() }
      return
    case .report:
      NSApp.activate()
      installMenu()
    }
    Task { await loadEnvironment() }
  }

  private func showWindow() {
    mainWindow?.window.makeKeyAndOrderFront(nil)
    mainWindow?.window.displayIfNeeded()
    mainWindow?.updateWindowVisibility()
    showStoreNoticeIfNeeded()
  }

  private func showStoreNoticeIfNeeded() {
    guard storeRebuiltPending, !terminating, let window = mainWindow?.window, window.isVisible
    else { return }
    storeRebuiltPending = false
    MainWindow.storeRebuiltAlert(instance: instance).beginSheetModal(for: window)
  }

  private func openWorkspace() async {
    do {
      let (preferences, fontSize, appearance) = await onUtility { [instance] in
        (
          SidebarPreferences.load(for: instance), TerminalFont.load(for: instance),
          AppearancePreferences.load(for: instance)
        )
      }
      mainWindow?.setAppearance(appearance, persist: false)
      let workspace = try await WorkspaceRuntime.open(
        autoArchive: preferences.autoArchive,
        terminalStyle: appearance.style(for: NSApp.effectiveAppearance),
        onDiagnostic: { [weak self] diagnostic in
          guard let self, case .storeRebuilt = diagnostic else { return }
          // Opening can finish after this event. Present on the first visible window.
          self.storeRebuiltPending = true
          self.showStoreNoticeIfNeeded()
        },
        onNotification: { [weak self] notification in
          if let self, !self.terminating { self.notifications?.deliver(notification) }
        })
      self.workspace = workspace
      openingWorkspace = nil
      guard !terminating else { return }
      subcallPreferences = preferences.subcalls
      mainWindow?.setSidebarPreferences(preferences, persist: true)
      mainWindow?.connect(workspace, fontSize: fontSize)
      _ = workspace.observe { [weak self] snapshot in self?.updateSystemIntegration(snapshot) }
      if let snapshot = workspace.snapshot { updateSystemIntegration(snapshot) }
      showWindow()
      NSApp.activate()
      installMenu()
      workspace.submit(.setAppActive(NSApp.isActive))
      if subcallPreferences.alerts { workspace.submit(.setSubcallAlerts(true)) }
      await loadWorkspaceWelcome(workspace)
    } catch {
      openingWorkspace = nil
      guard !terminating else { return }
      if error == .alreadyRunning {
        if instance == .standard, let bundleID = Bundle.main.bundleIdentifier {
          let candidates = NSRunningApplication.runningApplications(withBundleIdentifier: bundleID)
            .filter { !$0.isTerminated }
          let pids = candidates.map(\.processIdentifier)
          let target = await onUtility { [instance] in
            instance.activationTarget(
              ownPID: getpid(), candidates: pids, hasOpenLock: anyone_has_open_app_lock)
          }
          if let existing = candidates.first(where: { $0.processIdentifier == target }),
            !existing.isTerminated
          {
            // Hand off LaunchServices' activation without ordering this window.
            NSApp.yieldActivation(to: existing)
            existing.activate(from: .current, options: [])
          }
        }
        NSApp.terminate(nil)
      } else {
        NSApp.activate()
        let alert = NSAlert()
        alert.alertStyle = .critical
        alert.messageText = instance.title("无法打开工作区")
        alert.informativeText = "\(error.message)（状态码 \(error.status)）"
        alert.addButton(withTitle: "退出")
        alert.runModal()
        exit(EXIT_FAILURE)
      }
    }
  }

  private func updateSystemIntegration(_ snapshot: WorkspaceSnapshot) {
    guard !terminating else { return }
    sleepAssertion.update(snapshot.preventSleep)
    if notificationSelection != nil {
      // The window and the system integration receive the same snapshot.
      Task { selectNotifiedSession() }
    }
  }

  private func selectNotifiedSession() {
    guard !terminating, let target = notificationSelection, let mainWindow,
      mainWindow.workspace != nil, mainWindow.snapshotValue != nil
    else { return }
    notificationSelection = nil
    mainWindow.visitNotification(target) { [weak self] opened in
      guard opened, let self, !self.terminating else { return }
      self.showWindow()
      NSApp.activate()
    }
  }

  private func loadWorkspaceWelcome(_ workspace: WorkspaceRuntime) async {
    let cache = await onUtility { Core.readCache() }
    guard !terminating else { return }
    state.read(cache)
    state.beginRefresh()
    mainWindow?.update(state)
    // The workspace refreshes the same cache. Don't run a second login shell
    // just for the existing welcome page.
    let finish: (WorkspaceSnapshot) -> Void = { [weak self] snapshot in
      guard let self, let observer = self.welcomeObserver,
        let refresh = snapshot.environmentRefresh
      else { return }
      self.workspace?.removeObserver(observer)
      self.welcomeObserver = nil
      Task {
        let detection = refresh.ok ? await onUtility { Core.readCache() } : nil
        guard !self.terminating else { return }
        self.state.finish(detection, ms: Double(refresh.ms))
        self.mainWindow?.update(self.state)
      }
    }
    welcomeObserver = workspace.observe(finish)
    if let snapshot = workspace.snapshot { finish(snapshot) }
  }

  func applicationDidBecomeActive(_ notification: Notification) {
    workspace?.submit(.setAppActive(true))
    mainWindow?.updateSubcallObservation()
    mainWindow?.refreshVisibleGitProjects()
  }

  func applicationDidResignActive(_ notification: Notification) {
    mainWindow?.panels.close(.excerpt)
    workspace?.submit(.setAppActive(false))
    mainWindow?.updateSubcallObservation()
  }

  func applicationDidHide(_ notification: Notification) {
    mainWindow?.updateWindowVisibility()
  }

  func applicationDidUnhide(_ notification: Notification) {
    mainWindow?.updateWindowVisibility()
  }

  func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows _: Bool) -> Bool {
    guard !terminating, let window = mainWindow?.window else { return false }
    // Normal startup must still acquire the workspace lock before showing a window.
    if case .window = mode, workspace == nil { return false }
    guard !window.isVisible else { return true }
    if window.isMiniaturized { window.deminiaturize(nil) }
    showWindow()
    return false
  }

  func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { true }

  func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
    guard terminal != nil || workspace != nil || openingWorkspace != nil else {
      return .terminateNow
    }
    guard !terminating else { return .terminateLater }
    terminating = true
    sleepAssertion.update(false)
    Task {
      await openingWorkspace?.value
      let unfinished = await profileSettings?.finishEditingForTermination() ?? []
      if !unfinished.isEmpty {
        let fields = unfinished.joined(separator: "、")
        Log.profileSettings.warning(
          "退出时等待预设命令超时（\(fields, privacy: .public)）")
      }
      await mainWindow?.stop()
      await workspace?.shutdown()
      NSApp.reply(toApplicationShouldTerminate: true)
    }
    return .terminateLater
  }

  @objc private func displayTick(_ link: CADisplayLink) {
    // CADisplayLink.timestamp is the previous refresh, not the upcoming target.
    // Require a visible window and a refresh after AppKit submitted its drawing.
    guard link.timestamp >= submittedAt,
      mainWindow?.window.occlusionState.contains(.visible) == true
    else { return }
    firstFrameAt = Date().timeIntervalSince1970 + (link.timestamp - CACurrentMediaTime())
    link.invalidate()
    displayLink = nil
  }

  private func loadEnvironment() async {
    let cache = await onUtility { Core.readCache() }
    state.read(cache)
    mainWindow?.update(state)
    state.beginRefresh()
    mainWindow?.update(state)
    let (detection, ms) = await onUtility {
      let start = DispatchTime.now()
      let detection = Core.refresh(budgetMS: 0)
      return (
        detection, Double(DispatchTime.now().uptimeNanoseconds - start.uptimeNanoseconds) / 1e6
      )
    }
    state.finish(detection, ms: ms)
    mainWindow?.update(state)

    switch mode {
    case .window, .run, .fixture, .sessions, .attach, .snapshot: break
    case .report(let url):
      let (start, selfcheck) = await onUtility { (StartupReport.processStart(), Core.selfcheck()) }
      // If the window never became visible (e.g. a locked display), report null,
      // rather than timing a window-order or run-loop callback as a displayed frame.
      let deadline = DispatchTime.now() + .seconds(1)
      while firstFrameAt == nil && DispatchTime.now() < deadline {
        try? await Task.sleep(for: .milliseconds(20))
      }
      displayLink?.invalidate()
      displayLink = nil
      let firstFrameMS = start.flatMap { start in firstFrameAt.map { ($0 - start) * 1000 } }
      let agents =
        state.detection?.agents
        ?? WelcomeState.kinds.map {
          Agent(kind: $0, path: nil, nodeOK: false)
        }
      let report = StartupReport(
        firstFrameMS: firstFrameMS, cacheHit: cache != nil, refreshMS: ms,
        refreshMode: detection?.mode, agents: agents, selfcheck: selfcheck)
      let data = await onUtility {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes]
        return try? encoder.encode(report)
      }
      await save(data, to: url)
    }
  }

  private func save(_ data: Data?, to url: URL) async {
    let success = await onUtility {
      guard let data else { return false }
      do {
        try data.write(to: url, options: .atomic)
        return true
      } catch {
        return false
      }
    }
    if success {
      NSApp.terminate(nil)
    } else {
      // No file paths, shell output or environment values in diagnostics.
      exit(EXIT_FAILURE)
    }
  }

  @objc private func showProfileSettings() { mainWindow?.openSettings(.lastPage) }

  private func presentSettings(_ destination: SettingsDestination) {
    guard !terminating, let workspace else { return }
    if profileSettings == nil {
      let settings = ProfileSettingsWindow(
        instance: instance, page: destination == .lastPage ? .general : .profiles, updates: updates
      ) {
        [weak workspace] command, completion in
        guard let workspace else {
          completion?(.failure(.stopped))
          return
        }
        workspace.submit(command, completion: completion)
      }
      if let mainWindow { settings.state.connect(to: mainWindow) }
      settings.subcallPreferences = subcallPreferences
      settings.onSubcallsChanged = { [weak self] value in
        guard let self, !self.terminating, let workspace = self.workspace else { return }
        if value.alerts != self.subcallPreferences.alerts {
          workspace.submit(.setSubcallAlerts(value.alerts))
        }
        self.subcallPreferences = value
        self.mainWindow?.setSubcallPreferences(value)
        SidebarPreferences.save(subcalls: value, for: self.instance)
      }
      _ = workspace.observe { [weak settings] snapshot in settings?.receive(snapshot.profiles) }
      if let snapshot = workspace.snapshot { settings.receive(snapshot.profiles) }
      profileSettings = settings
    }
    if case .profiles(let id) = destination {
      profileSettings?.state.page = .profiles
      if let id, workspace.snapshot?.profiles.contains(where: { $0.id == id }) == true {
        profileSettings?.select(id)
      }
    }
    profileSettings?.show()
  }

  @objc private func showAbout() {
    var options: [NSApplication.AboutPanelOptionKey: Any] = [
      .applicationName: instance.title("anyOne")
    ]
    if let revision = Bundle.main.object(forInfoDictionaryKey: "AnyOneSourceRevision") as? String {
      #if ANYONE_DISTRIBUTION
        let build = Bundle.main.object(forInfoDictionaryKey: "CFBundleVersion") as? String
        options[.version] = [build, revision].compactMap { $0 }.joined(separator: " · ")
      #else
        options[.version] = revision
      #endif
    }
    NSApp.orderFrontStandardAboutPanel(options: options)
  }

  private func installMenu() {
    let menu = NSMenu()
    let appItem = NSMenuItem()
    let appMenu = NSMenu(title: "anyOne")
    appItem.submenu = appMenu
    let about = NSMenuItem(title: "关于 anyOne", action: #selector(showAbout), keyEquivalent: "")
    about.target = self
    appMenu.addItem(about)
    if workspace != nil {
      updates.install(in: appMenu, instance: instance)
      appMenu.addItem(.separator())
      let settings = NSMenuItem(
        title: "设置…", action: #selector(showProfileSettings), keyEquivalent: ",")
      settings.target = self
      appMenu.addItem(settings)
    }
    appMenu.addItem(.separator())
    appMenu.addItem(
      withTitle: "退出 anyOne", action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q")
    menu.addItem(appItem)
    if let mainWindow, workspace != nil {
      for item in mainWindow.workspaceMenus() { menu.addItem(item) }
    } else {
      let file = NSMenuItem()
      file.submenu = NSMenu(title: "文件")
      file.submenu?.addItem(
        withTitle: "关闭窗口", action: #selector(NSWindow.performClose(_:)), keyEquivalent: "w")
      menu.addItem(file)
      if let mainWindow, terminal != nil { menu.addItem(mainWindow.terminalViewMenu()) }
    }
    let edit = NSMenuItem()
    edit.submenu = NSMenu(title: "编辑")
    edit.submenu?.addItem(
      withTitle: "拷贝", action: #selector(TerminalView.copy(_:)), keyEquivalent: "c")
    edit.submenu?.addItem(
      withTitle: "粘贴", action: #selector(TerminalView.paste(_:)), keyEquivalent: "v")
    edit.submenu?.addItem(
      withTitle: "全选", action: #selector(TerminalView.selectAll(_:)), keyEquivalent: "a")
    menu.addItem(edit)
    NSApp.mainMenu = menu
  }
}

func onUtility<T: Sendable>(_ work: @escaping @Sendable () -> T) async -> T {
  await withCheckedContinuation { continuation in
    DispatchQueue.global(qos: .utility).async { continuation.resume(returning: work()) }
  }
}
