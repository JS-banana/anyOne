import Foundation
import IOKit.pwr_mgt
import UserNotifications

extension WorkspaceNotificationTarget {
  init?(userInfo: [AnyHashable: Any], launch: UUID) {
    guard let info = userInfo as? [String: String],
      let text = info["session"], let session = UUID(uuidString: text),
      let run = info["runUS"], let runUS = Int64(run), runUS > 0
    else { return nil }
    let subcall = info["subcall"].flatMap { UInt64($0) }
    self.init(session: session, runUS: runUS, subcall: subcall)
    // Only accept an exact payload we could have sent. In particular, a broken
    // or previous-launch subcall must never fall back to a session visit.
    guard subcall != 0, info == self.userInfo(launch: launch) else { return nil }
  }

  func userInfo(launch: UUID) -> [String: String] {
    var result = ["session": session.uuidString, "runUS": String(runUS)]
    if let subcall {
      result["subcall"] = String(subcall)
      result["launch"] = launch.uuidString
    }
    return result
  }
}

extension WorkspaceNotification {
  func content(launch: UUID) -> UNMutableNotificationContent {
    let content = UNMutableNotificationContent()
    content.title = title
    content.body = body
    content.userInfo = target.userInfo(launch: launch)
    return content
  }
}

@MainActor
final class WorkspaceNotifications: NSObject, UNUserNotificationCenterDelegate {
  private let center: UNUserNotificationCenter
  private let select: @MainActor (WorkspaceNotificationTarget) -> Void
  private let launch = UUID()
  private var authorization: Task<Bool, Never>?
  var companionVisible: () -> Bool = { false }

  init?(
    instance: WorkspaceInstance, select: @escaping @MainActor (WorkspaceNotificationTarget) -> Void
  ) {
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
    Task { [center, launch] in
      guard await authorization.value else { return }
      let request = UNNotificationRequest(
        identifier: UUID().uuidString, content: notification.content(launch: launch), trigger: nil)
      try? await center.add(request)
    }
  }

  nonisolated func userNotificationCenter(
    _ center: UNUserNotificationCenter, willPresent notification: UNNotification
  ) async -> UNNotificationPresentationOptions {
    // The App may have returned to the foreground while macOS was asking
    // for notification permission. Don't interrupt its active terminal.
    if notification.request.content.userInfo["subcall"] != nil { return [] }
    // The system still records background-session notifications. While the
    // companion is visible it owns the transient UI, including quiet input.
    return await MainActor.run { companionVisible() ? [.list] : [.banner, .list] }
  }

  nonisolated func userNotificationCenter(
    _ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse
  ) async {
    guard response.actionIdentifier == UNNotificationDefaultActionIdentifier,
      let target = WorkspaceNotificationTarget(
        userInfo: response.notification.request.content.userInfo, launch: launch)
    else { return }
    await select(target)
  }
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
