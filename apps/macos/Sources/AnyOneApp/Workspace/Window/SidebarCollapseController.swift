import AppKit

/// Collapses and expands the workspace sidebar. A toggle during the animation
/// only flips the pending target; the finished animation reverses once if the
/// target changed meanwhile, and an expansion restores the saved width.
@MainActor
final class SidebarCollapseController {
  private unowned let main: MainWindow
  private let split: NSSplitViewController
  private var item: NSSplitViewItem { split.splitViewItems[0] }
  /// The collapsed state a running animation is heading toward.
  private(set) var target: Bool?
  /// The window is moving the divider itself; the resize is not the user's width.
  private(set) var isMovingDivider = false

  init(main: MainWindow, split: NSSplitViewController) {
    self.main = main
    self.split = split
  }

  func toggle(animated: Bool) {
    if let target {
      self.target = !target
      return
    }
    let target = !item.isCollapsed
    isMovingDivider = true
    guard animated else {
      item.isCollapsed = target
      finish()
      return
    }

    self.target = target
    NSAnimationContext.runAnimationGroup { context in
      context.duration = MotionTokens.duration(.panel)
      context.timingFunction = MotionTokens.timingFunction(.panel)
      item.animator().isCollapsed = target
    } completionHandler: { [weak self] in
      MainActor.assumeIsolated {
        guard let self else { return }
        let requested = self.target
        self.target = nil
        if requested != target && self.item.isCollapsed == target {
          self.main.toggleSidebar(nil)
        } else {
          self.finish()
        }
      }
    }
  }

  func restoreWidth() {
    isMovingDivider = true
    defer { isMovingDivider = false }
    split.view.layoutSubtreeIfNeeded()
    split.splitView.setPosition(main.sidebarWidth, ofDividerAt: 0)
  }

  private func finish() {
    let expanded = !item.isCollapsed
    if expanded { restoreWidth() }
    isMovingDivider = false
    main.sidebarDidSettle(expanded: expanded)
  }
}
