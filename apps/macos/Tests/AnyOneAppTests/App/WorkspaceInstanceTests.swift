import AppKit
import Testing

@testable import AnyOneApp

struct WorkspaceInstanceTests {
  @MainActor @Test func isolatedWorkspaceOnlyOffersReleaseHistory() {
    _ = NSApplication.shared
    let menu = NSMenu()
    let updates = UpdateMenu()
    updates.install(in: menu, instance: .isolated(12345))
    #expect(menu.items.map(\.title) == ["版本记录…"])
    #expect(menu.items.first?.target === updates)
  }

  @Test func onlyTheUniqueMatchingInstanceCanBeActivated() {
    let instance = WorkspaceInstance.standard
    let pids: [pid_t] = [42, -1, 20, 36]
    #expect(instance.activationTarget(ownPID: 42, candidates: pids) { $0 == 36 } == 36)
    #expect(instance.activationTarget(ownPID: 42, candidates: pids) { $0 <= 0 || $0 == 42 } == nil)
    #expect(instance.activationTarget(ownPID: 42, candidates: pids) { _ in true } == nil)
    #expect(instance.activationTarget(ownPID: 42, candidates: pids) { _ in false } == nil)
  }

  @Test func isolatedLaunchDoesNotInspectOtherProcesses() {
    var inspected: [pid_t] = []
    let target = WorkspaceInstance.isolated(100).activationTarget(ownPID: 100, candidates: [2, 4]) {
      inspected.append($0)
      return true
    }
    #expect(target == nil)
    #expect(inspected.isEmpty)
  }

  @MainActor @Test func isolatedStartupUsesFreshPreferencesAndSkipsNotifications() {
    let instance = WorkspaceInstance.isolated(12345)
    let preferences = SidebarPreferences.load(for: instance)
    #expect(preferences.width == SidebarPreferences().width)
    #expect(preferences.collapsed.isEmpty)
    #expect(!preferences.autoArchive)
    SidebarPreferences.save(autoArchive: true, for: instance)
    #expect(!SidebarPreferences.load(for: instance).autoArchive)
    #expect(preferences.showsCompanion && preferences.companionMotion)
    #expect(!preferences.reminders.breaks && !preferences.reminders.recap)
    SidebarPreferences.save(reminders: .init(breaks: true, recap: true), for: instance)
    #expect(SidebarPreferences.load(for: instance).reminders == CompanionReminders())
    #expect(preferences.subcalls == .init(autoOpen: false, alerts: false))
    SidebarPreferences.save(subcalls: .init(autoOpen: true, alerts: true), for: instance)
    #expect(SidebarPreferences.load(for: instance).subcalls == SubcallPreferences())
    TerminalFont(18).save(for: instance)
    #expect(TerminalFont.load(for: instance) == .standard)
    #expect(WorkspaceNotifications(instance: instance) { _ in } == nil)
  }

  @MainActor @Test func directoryEntryUsesAMarkedSheetOnlyWhenIsolated() throws {
    _ = NSApplication.shared
    let root = URL(filePath: "/tmp/example", directoryHint: .isDirectory)
    #expect(
      MainWindow.isolatedDirectoryPrompt(
        prompt: "添加项目", directory: root, instance: .standard) == nil)
    let empty = try #require(
      MainWindow.isolatedDirectoryPrompt(
        prompt: "添加项目", directory: nil, instance: .isolated(12345)))
    #expect(empty.alert.messageText == "测试实例 12345 · 添加项目")
    #expect(empty.field.stringValue.isEmpty)
    #expect(empty.alert.accessoryView === empty.field)
    #expect(empty.alert.window.initialFirstResponder === empty.field)
    #expect(empty.alert.buttons.last?.keyEquivalent == "\u{1b}")
    let worktree = try #require(
      MainWindow.isolatedDirectoryPrompt(
        prompt: "选择工作目录", directory: root, instance: .isolated(12345)))
    #expect(worktree.field.stringValue == root.path)
    #expect(worktree.alert.buttons.first?.title == "选择工作目录")
  }

  @Test func isolatedDirectoryEntryRejectsFilesAndRelativePaths() throws {
    let root = URL(filePath: "/tmp/目录 \(UUID().uuidString)", directoryHint: .isDirectory)
    let file = root.appending(path: "sample")
    try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false)
    defer { try? FileManager.default.removeItem(at: root) }
    try Data().write(to: file)
    #expect(MainWindow.existingDirectory(root.path)?.path == root.path)
    for path in [
      "", "relative", "~/Documents", file.path, root.path + "/missing", root.path + "\0suffix",
    ] {
      #expect(MainWindow.existingDirectory(path) == nil)
    }
  }

  @MainActor @Test func markerUsesTheSamePIDAcrossWindowsAndDestructiveSheets() {
    _ = NSApplication.shared
    let instance = WorkspaceInstance.isolated(12345)
    let main = MainWindow(size: NSSize(width: 720, height: 440), instance: instance)
    let settings = ProfileSettingsWindow(instance: instance)
    #expect(main.window.title == "测试实例 12345 · anyOne")
    #expect(settings.window.title == "测试实例 12345 · 设置")
    let alerts = [
      MainWindow.daemonRestartAlert(aliveSessions: 1, instance: instance),
      MainWindow.projectRemovalAlert("项目", instance: instance),
    ]
    for alert in alerts {
      #expect(alert.messageText.hasPrefix("测试实例 12345 · "))
      #expect(alert.buttons.first?.title == "取消")
      #expect(alert.buttons.last?.hasDestructiveAction == true)
    }
    #expect(WorkspaceInstance.standard.marker == nil)
    #expect(WorkspaceInstance.standard.title("anyOne") == "anyOne")
    #expect(ProfileSettingsWindow().window.title == "设置")
  }
}
