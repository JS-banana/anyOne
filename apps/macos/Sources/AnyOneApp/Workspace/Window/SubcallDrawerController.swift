import AppKit
import CAnyoneCore

/// The open subcall drawer and its single log or timeline subscription. Every
/// change of subscription advances `revision`; a reply or a retried stop from
/// an older subscription is ignored.
@MainActor
final class SubcallDrawerController {
  typealias Send = (WorkspaceRuntime.Command, WorkspaceRuntime.Completion?) -> Void
  // The workspace can change while a drawer is open; look the sender up per command.
  private let sender: () -> Send?
  private(set) var drawer: WorkspaceSubcallDrawer?
  private(set) var revision: UInt64 = 0

  init(sender: @escaping () -> Send?) { self.sender = sender }

  /// Holds `drawer` as the open one. The caller installs it, then follows a log or the timeline.
  func attach(_ drawer: WorkspaceSubcallDrawer) { self.drawer = drawer }

  func followTimeline() {
    guard let drawer, drawer.call.hasTimeline else { return }
    revision &+= 1
    drawer.selectTimeline(subscription: revision)
    start(.followSubcallTimeline(drawer.call.id, revision))
  }

  func followLog(_ stream: WorkspaceSubcallStream?) {
    guard let drawer else { return }
    revision &+= 1
    drawer.select(stream)
    guard let stream else {
      stop(revision: revision)
      return
    }
    start(.followSubcallLog(drawer.call.id, stream))
  }

  /// Forgets the drawer and ends its subscription.
  func close() {
    drawer = nil
    revision &+= 1
    stop(revision: revision)
  }

  private func start(_ command: WorkspaceRuntime.Command) {
    let revision = revision
    sender()?(command) { [weak self] result in
      guard let self, self.revision == revision else { return }
      self.drawer?.followCompleted(result)
      if case .failure = result { self.stop(revision: revision) }
    }
  }

  private func stop(revision: UInt64) {
    sender()?(.stopSubcallLog) { [weak self] result in
      guard case .failure(let error) = result, error.status == AnyoneQueueFull.rawValue else {
        return
      }
      DispatchQueue.main.asyncAfter(deadline: .now() + .milliseconds(100)) { [weak self] in
        guard let self, self.revision == revision else { return }
        self.stop(revision: revision)
      }
    }
  }
}
