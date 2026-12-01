import AppKit
import QuartzCore

@MainActor
public enum AnyOneApplication {
  public static func run() {
    let args = CommandLine.arguments.dropFirst()
    let launchArgs = args.drop(while: { $0.hasPrefix("-psn_") })
    // Do not strip arguments belonging to the spawned program.
    let options =
      launchArgs.first == "--run"
      ? LaunchOptions(Array(launchArgs)) : LaunchOptions(args.filter { !$0.hasPrefix("-psn_") })
    guard let options else { exit(EX_USAGE) }
    let app = NSApplication.shared
    let delegate = ApplicationDelegate(mode: options.mode)
    app.delegate = delegate
    switch options.mode {
    case .snapshot, .fixture: app.setActivationPolicy(.prohibited)
    default: app.setActivationPolicy(.regular)
    }
    withExtendedLifetime(delegate) { app.run() }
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
    if case .fixture = mode { return }
    if case .run(let argv, let cwd) = mode { terminal = TerminalView(argv: argv, cwd: cwd) }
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
    case .snapshot: break
    case .window, .report, .run:
      NSApp.activate()
      installMenu()
    }
    if case .run = mode { return }
    Task { await loadEnvironment() }
  }

  func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { true }

  func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
    guard let terminal else { return .terminateNow }
    // Stop rendering and disconnect, including in --run; anyoned keeps the session.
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
    case .window, .run, .fixture: break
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
