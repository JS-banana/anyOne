import AppKit

#if ANYONE_DISTRIBUTION
  import Sparkle
#endif

/// Owned by the workspace, never by a terminal or a background session.
@MainActor
final class UpdateMenu: NSObject {
  #if ANYONE_DISTRIBUTION
    private var controller: SPUStandardUpdaterController?
  #endif

  func install(in menu: NSMenu, instance: WorkspaceInstance) {
    #if ANYONE_DISTRIBUTION
      // Sparkle stores preferences in the app domain and can relaunch the app.
      // Never start it for a temporary ANYONE_HOME.
      if instance == .standard {
        let controller = SPUStandardUpdaterController(
          startingUpdater: true, updaterDelegate: nil, userDriverDelegate: nil)
        self.controller = controller
        menu.addItem(
          withTitle: "检查更新…",
          action: #selector(SPUStandardUpdaterController.checkForUpdates(_:)), keyEquivalent: ""
        ).target = controller
        let automatic = menu.addItem(
          withTitle: "自动检查更新", action: #selector(toggleChecks(_:)), keyEquivalent: "")
        automatic.target = self
        automatic.state = controller.updater.automaticallyChecksForUpdates ? .on : .off
      }
    #endif
    menu.addItem(
      withTitle: "版本记录…", action: #selector(showReleases), keyEquivalent: ""
    ).target = self
  }

  #if ANYONE_DISTRIBUTION
    @objc private func toggleChecks(_ sender: NSMenuItem) {
      guard let updater = controller?.updater else { return }
      updater.automaticallyChecksForUpdates.toggle()
      sender.state = updater.automaticallyChecksForUpdates ? .on : .off
    }
  #endif

  @objc private func showReleases() {
    guard let url = URL(string: "https://github.com/JS-banana/anyOne/releases") else { return }
    DispatchQueue.global(qos: .userInitiated).async { NSWorkspace.shared.open(url) }
  }
}
