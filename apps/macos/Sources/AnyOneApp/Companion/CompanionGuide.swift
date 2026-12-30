import AppKit
import CAnyoneCore
import QuartzCore

/// A visual hint about an existing session. It never creates a session,
/// changes focus, or reads the terminal's contents.
struct CompanionCue: Equatable {
  let id: UUID
  let project: Int64
  let mood: CompanionArtwork.Pose
  var locateInput = false
}

@MainActor
final class CompanionGuide {
  private var light: SidebarFlowView?
  private var dismiss: Task<Void, Never>?
  private weak var home: CompanionView?
  private weak var sidebar: SidebarState?
  private(set) var current: CompanionCue?

  func cancel() {
    dismiss?.cancel()
    dismiss = nil
    light?.removeFromSuperview()
    light = nil
    home?.stop()
    home = nil
    sidebar?.pointing = false
    sidebar = nil
    current = nil
  }

  @discardableResult
  func present(
    _ cue: CompanionCue, in window: NSWindow, sidebar: SidebarState, terminal: TerminalView?,
    selected: UUID?, drawer: NSView? = nil, preview: Bool = false
  ) -> Bool {
    guard sidebar.showsCompanion, sidebar.companionMotion, !sidebar.lowPower || preview,
      terminal?.hasMarkedText() != true, terminal?.hasPendingInput != true,
      let host = window.contentView,
      let dock = sidebar.companion, dock.window === window,
      !dock.isHiddenOrHasHiddenAncestor, !dock.visibleRect.isEmpty
    else { return false }

    func frame(_ view: NSView, _ rect: CGRect? = nil) -> CGRect {
      let bounds = view.convert(rect ?? view.bounds, to: host)
      let top = host.isFlipped ? bounds.minY - host.bounds.minY : host.bounds.maxY - bounds.maxY
      return CGRect(
        x: bounds.minX - host.bounds.minX, y: top, width: bounds.width, height: bounds.height)
    }
    let path = CGMutablePath()
    if cue.locateInput, selected == cue.id, let terminal, terminal.window === window,
      !terminal.isWorkspaceFrameCovered, !terminal.coveredByDetails, terminal.acceptsWrites,
      !terminal.isHiddenOrHasHiddenAncestor, let cursor = terminal.cursor, cursor.visible,
      terminal.visibleRect.intersects(
        cursor.rect(in: terminal.bounds, flipped: terminal.isFlipped)),
      drawer.map({
        $0.isHidden || cursor.cellFromTop.maxX <= $0.convert($0.bounds, to: terminal).minX
      }) ?? true
    {
      let cell = frame(terminal, cursor.rect(in: terminal.bounds, flipped: terminal.isFlipped))
      let pane = frame(terminal)
      // Stay inside the eight-point gutter, independent of the cursor column.
      let x = pane.minX + 3.5
      let y = cell.midY
      let start = y - pane.minY < 32 ? min(pane.maxY - 4, y + 64) : pane.minY + 4
      path.move(to: CGPoint(x: x, y: start))
      path.addLine(to: CGPoint(x: x, y: y))
    } else {
      let collapsed = sidebar.content.groups.first { $0.id == cue.project }?.collapsed == true
      let project = sidebar.projectAnchors.object(forKey: NSNumber(value: cue.project))
      if cue.locateInput && collapsed { return false }
      guard
        let target = collapsed ? project : sidebar.sessionAnchors.object(forKey: cue.id as NSUUID),
        target.window === window, !target.isHiddenOrHasHiddenAncestor
      else { return false }
      let bounds = frame(target)
      let y = collapsed ? bounds.minY + SidebarAppearance.projectHeader / 2 : bounds.midY
      let visible = frame(target, target.visibleRect)
      guard !visible.isEmpty, visible.minY <= y, y <= visible.maxY else { return false }
      if collapsed {
        let x = bounds.minX + 1
        path.move(to: CGPoint(x: x, y: max(visible.minY, y - 17)))
        path.addLine(to: CGPoint(x: x, y: y))
      } else {
        var top = bounds.minY
        if let project, project.window === window {
          top = frame(project).maxY
        }
        if let scroll = target.enclosingScrollView {
          top = max(top, frame(scroll.contentView).minY)
        }
        guard y > top else { return false }
        let track = CGRect(
          x: bounds.minX + SidebarTrack.Kind.session.inset,
          y: top, width: SidebarTrack.Kind.session.width, height: y - top)
        path.addPath(SidebarBranch(last: true, elbow: y).path(in: track).cgPath)
      }
    }
    cancel()
    let overlay = SidebarFlowView(frame: host.bounds)
    home = dock
    self.sidebar = sidebar
    sidebar.pointing = true
    current = cue
    light = overlay
    host.addSubview(overlay, positioned: .above, relativeTo: nil)
    let tint =
      cue.mood == .waiting ? Theme.amber : cue.mood == .finished ? Theme.success : Theme.highlight
    host.effectiveAppearance.performAsCurrentDrawingAppearance {
      overlay.point(along: path, color: tint.native, preview: preview)
    }
    guard !preview else { return true }
    let face = dock.artwork?.position ?? CGPoint(x: dock.bounds.midX, y: dock.bounds.midY)
    let source = dock.convert(face, to: host).x - host.bounds.minX
    dock.turn(right: path.currentPoint.x > source)
    dismiss = Task { @MainActor [weak self] in
      do { try await Task.sleep(for: .seconds(SidebarFlowView.hintDuration)) } catch { return }
      self?.cancel()
    }
    return true
  }
}
