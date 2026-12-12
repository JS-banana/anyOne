import Foundation
import IOKit.pwr_mgt
import UserNotifications

@MainActor
final class WorkspaceNotifications: NSObject, UNUserNotificationCenterDelegate {
  private let center: UNUserNotificationCenter
  private let select: @MainActor (UUID) -> Void
  private var authorization: Task<Bool, Never>?

  init?(instance: WorkspaceInstance, select: @escaping @MainActor (UUID) -> Void) {
    guard instance == .standard, Bundle.main.bundleURL.pathExtension == "app",
      Bundle.main.bundleIdentifier != nil
    else {
      return nil
    }
    self.select = select
    center = .current()
    super.init()
    center.delegate = self
  }

  func deliver(_ notification: WorkspaceNotification) {
    if authorization == nil {
      authorization = Task { [center] in
        (try? await center.requestAuthorization(options: [.alert])) == true
      }
    }
    guard let authorization else { return }
    Task { [center] in
      guard await authorization.value else { return }
      let content = UNMutableNotificationContent()
      content.title = notification.title
      content.body = notification.body
      content.userInfo = ["session": notification.session.uuidString]
      let request = UNNotificationRequest(
        identifier: UUID().uuidString, content: content, trigger: nil)
      try? await center.add(request)
    }
  }

  nonisolated func userNotificationCenter(
    _ center: UNUserNotificationCenter, willPresent notification: UNNotification
  ) async -> UNNotificationPresentationOptions {
    [.banner, .list]
  }

  nonisolated func userNotificationCenter(
    _ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse
  ) async {
    guard response.actionIdentifier == UNNotificationDefaultActionIdentifier,
      let value = response.notification.request.content.userInfo["session"] as? String,
      let id = UUID(uuidString: value)
    else { return }
    await selectSession(id)
  }

  private func selectSession(_ id: UUID) { select(id) }
}

@MainActor
final class WorkspaceSleepAssertion {
  private var assertion: IOPMAssertionID = 0
  private var activity: NSObjectProtocol?

  func update(_ preventSleep: Bool) {
    if preventSleep {
      let reason = "anyOne 有会话正在运行"
      if assertion == 0 {
        _ = IOPMAssertionCreateWithName(
          kIOPMAssertionTypePreventUserIdleSystemSleep as CFString,
          IOPMAssertionLevel(kIOPMAssertionLevelOn), reason as CFString, &assertion)
      }
      if activity == nil {
        activity = ProcessInfo.processInfo.beginActivity(
          options: [.userInitiatedAllowingIdleSystemSleep], reason: reason)
      }
    } else {
      if assertion != 0 {
        IOPMAssertionRelease(assertion)
        assertion = 0
      }
      if let activity {
        ProcessInfo.processInfo.endActivity(activity)
        self.activity = nil
      }
    }
  }
}
