import AppKit
import CAnyoneCore
import QuartzCore

@MainActor
public enum AnyOneApplication {
  public static func run() {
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
  private var mainWindow: MainWindow?
  private var terminal: TerminalView?
  private var state = WelcomeState()
  private var displayLink: CADisplayLink?
  private var submittedAt: CFTimeInterval = 0
  private var firstFrameAt: TimeInterval?

  init(mode: LaunchOptions.Mode) {
    self.mode = mode
  }

  func applicationWillFinishLaunching(_ notification: Notification) {
    switch mode {
    case .sessions, .fixture: return
    case .run(let argv, let cwd): terminal = TerminalView(launch: .spawn(argv, cwd: cwd))
    case .attach(let uuid): terminal = TerminalView(launch: .attach(uuid))
    default: break
    }
    // Submit the first window as early as AppKit allows; do not await the core.
    let size: NSSize
    if case .snapshot(_, let snapshotSize) = mode {
      size = snapshotSize
    } else {
      size = NSSize(width: 1080, height: 720)
    }
    let main = MainWindow(size: size, version: Core.version(), terminal: terminal)
    mainWindow = main
    if case .snapshot = mode { return }  // Never order the offscreen window.
    main.window.contentMinSize = NSSize(width: 720, height: 440)
    main.window.animationBehavior = .none
    main.window.center()
    main.window.makeKeyAndOrderFront(nil)
    main.window.displayIfNeeded()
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
    case .snapshot: break
    case .run, .attach:
      NSApp.activate(ignoringOtherApps: true)
      installMenu()
      DispatchQueue.global(qos: .utility).async {
        FileHandle.standardError.write(
          Data("窗口已打开；如果没看到，按 ⌘Tab 切换到 anyOne\n".utf8))
      }
      return
    case .window, .report:
      NSApp.activate()
      installMenu()
    }
    Task { await loadEnvironment() }
  }

  func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { true }

  func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
    guard let terminal else { return .terminateNow }
    // Stop rendering and disconnect; anyoned keeps the session.
    terminal.stop { NSApp.reply(toApplicationShouldTerminate: true) }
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
    let budget: UInt32 = if case .snapshot = mode { 9_700 } else { 0 }
    let (detection, ms) = await onUtility {
      let start = DispatchTime.now()
      let detection = Core.refresh(budgetMS: budget)
      return (
        detection, Double(DispatchTime.now().uptimeNanoseconds - start.uptimeNanoseconds) / 1e6
      )
    }
    state.finish(detection, ms: ms)
    mainWindow?.update(state)

    switch mode {
    case .window, .run, .fixture, .sessions, .attach: break
    case .snapshot(let url, _):
      await save(mainWindow?.snapshot(), to: url)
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

  private func installMenu() {
    let menu = NSMenu()
    let appItem = NSMenuItem()
    appItem.submenu = NSMenu(title: "anyOne")
    appItem.submenu?.addItem(
      withTitle: "退出 anyOne", action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q")
    menu.addItem(appItem)
    let file = NSMenuItem()
    file.submenu = NSMenu(title: "文件")
    file.submenu?.addItem(
      withTitle: "关闭窗口", action: #selector(NSWindow.performClose(_:)), keyEquivalent: "w")
    menu.addItem(file)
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

private func onUtility<T: Sendable>(_ work: @escaping @Sendable () -> T) async -> T {
  await withCheckedContinuation { continuation in
    DispatchQueue.global(qos: .utility).async { continuation.resume(returning: work()) }
  }
}
