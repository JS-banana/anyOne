import Foundation
import IOKit.pwr_mgt
import UserNotifications

struct WorkspaceNotificationTarget: Equatable, Sendable {
  let session: UUID
  let subcall: UInt64?
  let isSubcall: Bool

  init(session: UUID, subcall: UInt64?) {
    self.session = session
    self.subcall = subcall
    isSubcall = subcall != nil
  }

  // Subcall numbers start over on launch. A stale notification can still
  // reveal its parent, but it must not open a different invocation.
  init?(userInfo: [AnyHashable: Any], launch: UUID) {
    guard let text = userInfo["session"] as? String, let id = UUID(uuidString: text) else {
      return nil
    }
    session = id
    isSubcall = userInfo["subcall"] != nil
    if userInfo["launch"] as? String == launch.uuidString,
      let value = userInfo["subcall"] as? String, let number = UInt64(value), number > 0
    {
      subcall = number
    } else {
      subcall = nil
    }
  }

  func userInfo(launch: UUID) -> [String: String] {
    var result = ["session": session.uuidString]
    if let subcall {
      result["subcall"] = String(subcall)
      result["launch"] = launch.uuidString
    }
    return result
  }

  func call(in snapshot: WorkspaceSnapshot) -> WorkspaceSnapshot.Subcall? {
    guard let subcall else { return nil }
    return snapshot.subcallsBySession[session]?.first { $0.id == subcall && $0.session == session }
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
      let content = UNMutableNotificationContent()
      content.title = notification.title
      content.body = notification.body
      content.userInfo = WorkspaceNotificationTarget(
        session: notification.session, subcall: notification.subcall
      ).userInfo(launch: launch)
      let request = UNNotificationRequest(
        identifier: UUID().uuidString, content: content, trigger: nil)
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
