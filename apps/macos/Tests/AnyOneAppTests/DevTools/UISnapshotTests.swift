import Foundation
import ImageIO
import Testing
import UniformTypeIdentifiers

struct UISnapshotTests {
  private final class TestBundle {}

  @Test func snapshotCommandWritesRetinaPNGsIncludingHistory() throws {
    let temporary = URL(filePath: "/tmp", directoryHint: .isDirectory)
      .appending(path: "ao-ui-\(UUID().uuidString)")
    let fm = FileManager.default
    try fm.createDirectory(at: temporary, withIntermediateDirectories: false)
    defer { try? fm.removeItem(at: temporary) }

    let products = Bundle(for: TestBundle.self).bundleURL.deletingLastPathComponent()
    let binary = products.appending(path: "anyOne")
    let output = temporary.appending(path: "workspace.png")
    let process = Process()
    process.executableURL = binary
    process.arguments = ["--snapshot-ui", "--out", output.path]
    var environment = ProcessInfo.processInfo.environment
    environment["ANYONE_HOME"] = temporary.path
    process.environment = environment
    try process.run()
    process.waitUntilExit()
    try #require(process.terminationStatus == EXIT_SUCCESS)

    for name in [
      "workspace-recent.png", "workspace-prompts.png", "workspace-question.png",
      "workspace-excerpt-empty.png", "workspace-excerpt-denied.png",
      "workspace-excerpt-changed.png",
      "workspace-menu.png", "workspace-hover.png", "workspace-edited.png",
      "workspace-second-hover.png", "workspace-search.png", "workspace-history-project.png",
      "workspace-idle.png", "workspace-busy.png", "workspace-busy-narrow.png",
      "workspace-busy-wide.png", "workspace-launch-project.png",
      "workspace.png", "workspace-empty.png", "workspace-empty-compact.png",
      "workspace-connecting.png", "workspace-adopted.png", "workspace-recovery.png",
      "workspace-ended.png",
      "workspace-ended-narrow.png", "workspace-replay.png",
      "workspace-ended-output.png", "workspace-ended-output-narrow.png",
      "workspace-project-empty.png", "workspace-subcalls-expanded.png", "workspace-subcall-log.png",
      "workspace-project-recent.png", "workspace-project-recent-narrow.png",
      "workspace-picked-directory.png",
      "workspace-subcall-log-stopped.png", "workspace-mixed.png", "workspace-companion.png",
      "workspace-companion-art.png", "workspace-companion-now.png", "workspace-companion-done.png",
      "workspace-companion-quota.png", "workspace-companion-stalled.png",
      "workspace-companion-rest.png", "workspace-companion-recap.png",
      "workspace-subcall-timeline.png", "workspace-subcall-conflict.png",
      "workspace-subcall-agy.png",
      "workspace-shell-agent.png", "workspace-shell-agent-narrow.png",
      "workspace-git-changes.png", "workspace-history.png", "workspace-telemetry-claude.png",
      "workspace-activity.png", "workspace-activity-toolbar.png", "workspace-activity-empty.png",
      "workspace-terminal-find.png", "workspace-activity-return.png",
      "workspace-activity-stale.png", "workspace-activity-return-unavailable.png",
      "workspace-activity-subcall.png",
      "workspace-telemetry-agy.png", "workspace-telemetry-codex.png", "workspace-quotas.png",
      "workspace-remaining-details.png", "workspace-remaining.png",
      "workspace-remaining-compact.png",
      "workspace-remaining-narrow.png", "workspace-remaining-accounts.png",
      "workspace-shortcuts.png", "workspace-quota-used-bar.png",
      "workspace-quota-used-bar-narrow.png",
      "workspace-quota-text.png",
      "workspace-quota-ring.png", "workspace-quota-session.png",
      "workspace-quota-codex-narrow.png", "workspace-quota-pi.png",
      "workspace-quota-configurations.png",
      "workspace-telemetry-expired.png", "workspace-telemetry-terminal.png",
      "workspace-telemetry-system.png", "workspace-telemetry-narrow.png",
      "workspace-telemetry-long.png", "workspace-isolated.png",
      "workspace-isolated-settings.png", "workspace-isolated-confirmation.png",
      "workspace-isolated-close.png",
      "workspace-isolated-launch-risk.png",
      "workspace-isolated-rebuilt.png",
      "workspace-paste-warning.png",
      "workspace-isolated-directory.png", "workspace-settings.png", "workspace-settings-error.png",
      "workspace-settings-long.png", "workspace-settings-general.png",
      "workspace-settings-appearance.png", "workspace-settings-general-narrow.png",
      "workspace-settings-shortcuts-narrow.png", "workspace-settings-subcalls-narrow.png",
      "workspace-settings-terminal.png", "workspace-settings-companion.png",
      "workspace-settings-companion-narrow.png",
      "workspace-settings-shortcuts.png",
      "workspace-settings-subcalls.png", "workspace-settings-about.png",
      "workspace-settings-about-narrow.png",
      "workspace-settings-quotas.png",
      "workspace-settings-appearance-narrow.png", "workspace-settings-terminal-narrow.png",
      "workspace-settings-quotas-narrow.png", "workspace-settings-profiles-narrow.png",
      "workspace-launch.png", "workspace-launch-claude.png",
      "workspace-launch-agy.png", "workspace-launch-first.png", "workspace-launch-missing.png",
      "workspace-launch-unknown.png", "workspace-launch-node.png",
      "workspace-launch-empty.png", "workspace-launch-invalid.png", "workspace-launch-shell.png",
      "workspace-launch-many.png", "workspace-launch-search.png",
      "workspace-sidebar-cards.png", "workspace-sidebar-narrow.png", "workspace-sidebar-wide.png",
      "workspace-sidebar-unselected.png", "workspace-sidebar-single.png",
      "workspace-sidebar-bridge-dense.png", "workspace-sidebar-bridge-grouped.png",
      "workspace-sidebar-bridge-individual.png",
      "workspace-sidebar-bridge-hidden.png",
      "workspace-sidebar-standard.png", "workspace-sidebar-idle.png",
      "workspace-sidebar-expanded.png", "workspace-sidebar-499.png", "workspace-sidebar-500.png",
      "workspace-sidebar-collapsed.png", "workspace-sidebar-overflow.png",
      "workspace-sidebar-contrast.png", "workspace-sidebar-deep.png",
      "workspace-sidebar-deep-narrow.png", "workspace-sidebar-repeated.png",
      "workspace-repeated-title.png",
    ] {
      let url = temporary.appending(path: name)
      let data = try Data(contentsOf: url)
      #expect(!data.isEmpty)
      let source = try #require(CGImageSourceCreateWithData(data as CFData, nil))
      #expect(CGImageSourceGetType(source) as String? == UTType.png.identifier)
      let image = try #require(CGImageSourceCreateImageAtIndex(source, 0, nil))
      if name == "workspace-companion-now.png" {
        #expect(image.width == 306 * 2 && (336...800).contains(image.height))
        continue
      }
      if ["workspace-activity.png", "workspace-activity-stale.png", "workspace-activity-empty.png"]
        .contains(name)
      {
        #expect(image.width == 398 * 2 && image.height == 396 * 2)
        continue
      }
      if ["workspace-sidebar-499.png", "workspace-sidebar-500.png"].contains(name) {
        #expect(image.width == 300 * 2)
        #expect(image.height == (name.contains("499") ? 499 : 500) * 2)
        continue
      }
      if name == "workspace-companion-art.png" {
        #expect(image.width == 980 * 2 && image.height == 1040 * 2)
        continue
      }
      if name.hasPrefix("workspace-launch") {
        let simple = [
          "workspace-launch-empty.png", "workspace-launch-shell.png",
          "workspace-launch-project.png",
        ].contains(name)
        #expect(image.width == (simple ? 289 : 533) * 2, "\(name)")
        let height =
          name == "workspace-launch-empty.png"
          ? 172 : name == "workspace-launch-many.png" ? 361 : 320
        #expect(image.height == height * 2, "\(name)")
        continue
      }
      if name.hasPrefix("workspace-settings") || name == "workspace-isolated-settings.png" {
        let compact = name.hasSuffix("-narrow.png")
        #expect(image.width == (compact ? 760 : 866) * 2)
        #expect(image.height == (compact ? 568 : 598) * 2)
        continue
      }
      if name == "workspace-shell-agent-narrow.png" {
        #expect(image.width == 240 * 2)
        #expect(image.height == (900 - 44) * 2)
        continue
      }
      if [
        "workspace-sidebar-cards.png", "workspace-sidebar-unselected.png",
        "workspace-sidebar-single.png",
      ].contains(name) {
        #expect(image.width == 336 * 2 && image.height == 812 * 2)
        continue
      }
      if name == "workspace-shortcuts.png" {
        #expect(image.width == 498 * 2 && (480...960).contains(image.height))
        continue
      }
      if [
        "workspace-quotas.png", "workspace-remaining-details.png",
        "workspace-quota-configurations.png",
      ].contains(name) {
        #expect(image.width == 398 * 2 && (500...1150).contains(image.height))
        continue
      }
      if [
        "workspace-empty-compact.png", "workspace-project-empty.png",
        "workspace-project-recent-narrow.png",
        "workspace-ended-narrow.png", "workspace-ended-output-narrow.png",
      ].contains(name) {
        #expect(image.width == 1440 && image.height == 880)
        continue
      }
      if name == "workspace-paste-warning.png" {
        // This is the native warning sheet, not the full workspace.
        #expect((480...1024).contains(image.width) && (280...800).contains(image.height))
        continue
      }
      if name.hasPrefix("workspace-isolated-") {
        #expect(image.width > 0 && image.height > 0)
        continue
      }
      let width =
        switch name {
        case "workspace-remaining-compact.png": 940
        case "workspace-quota-codex-narrow.png": 888
        case "workspace-quota-used-bar-narrow.png", "workspace-remaining-narrow.png",
          "workspace-remaining-accounts.png", "workspace-repeated-title.png":
          720
        case "workspace-telemetry-narrow.png": 900
        case "workspace-telemetry-long.png", "workspace-isolated.png",
          "workspace-companion-quota.png":
          720
        case "workspace-sidebar-bridge-dense.png", "workspace-sidebar-bridge-grouped.png",
          "workspace-sidebar-narrow.png", "workspace-sidebar-collapsed.png",
          "workspace-sidebar-deep-narrow.png", "workspace-sidebar-repeated.png":
          240
        case "workspace-sidebar-expanded.png": 390
        case "workspace-sidebar-wide.png", "workspace-sidebar-deep.png",
          "workspace-sidebar-bridge-individual.png":
          420
        case "workspace-sidebar-bridge-hidden.png", "workspace-sidebar-standard.png",
          "workspace-sidebar-idle.png",
          "workspace-sidebar-overflow.png", "workspace-sidebar-contrast.png":
          300
        default: 1440
        }
      #expect(image.width == width * 2)
      let height = name.hasPrefix("workspace-sidebar-") ? 870 : 900
      #expect(image.height == height * 2)
    }
    #expect(!fm.fileExists(atPath: temporary.appending(path: "run").path))
  }
}
