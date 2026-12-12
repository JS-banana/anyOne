import AppKit
import Testing

@testable import AnyOneApp

struct WorkspaceInstanceTests {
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
    #expect(WorkspaceNotifications(instance: instance) { _ in } == nil)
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
