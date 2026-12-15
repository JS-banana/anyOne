import AppKit
import Combine

#if ANYONE_DISTRIBUTION
  import Sparkle
#endif

/// Owned by the workspace, never by a terminal or a background session.
@MainActor
final class UpdateMenu: NSObject, ObservableObject {
  #if ANYONE_DISTRIBUTION
    private var controller: SPUStandardUpdaterController?
    @Published private(set) var canCheck = true
    @Published private(set) var lastCheck: Date?
    @Published private(set) var automatic = false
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
        let item = menu.addItem(
          withTitle: "自动检查更新", action: #selector(toggleChecks(_:)), keyEquivalent: "")
        item.target = self
        // Sparkle owns the preference and the background check schedule.
        let updater = controller.updater
        updater.publisher(for: \.automaticallyChecksForUpdates)
          .handleEvents(receiveOutput: { [weak item] enabled in
            item?.state = enabled ? .on : .off
          })
          .assign(to: &$automatic)
        updater.publisher(for: \.canCheckForUpdates).assign(to: &$canCheck)
        updater.publisher(for: \.lastUpdateCheckDate).assign(to: &$lastCheck)
      }
    #endif
    menu.addItem(
      withTitle: "版本记录…", action: #selector(showReleases), keyEquivalent: ""
    ).target = self
  }

  #if ANYONE_DISTRIBUTION
    func check() {
      guard let controller, controller.updater.canCheckForUpdates else { return }
      controller.checkForUpdates(nil)
    }

    func setAutomatic(_ enabled: Bool) {
      controller?.updater.automaticallyChecksForUpdates = enabled
    }

    @objc private func toggleChecks(_ sender: NSMenuItem) { setAutomatic(!automatic) }
  #endif

  @objc func showReleases() {
    guard let url = URL(string: "https://github.com/JS-banana/anyOne/releases") else { return }
    DispatchQueue.global(qos: .userInitiated).async { NSWorkspace.shared.open(url) }
  }
}
