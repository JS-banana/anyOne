import AppKit
import CAnyoneCore
import QuartzCore

/// A visual hint about an existing session. It never creates a session,
/// changes focus, or reads the terminal's contents.
struct CompanionCue: Equatable {
  let id: UUID
  let project: Int64
  let mood: CompanionMood
  var locateInput = false

  static func next(in snapshot: WorkspaceSnapshot, after previous: WorkspaceSnapshot?) -> Self? {
    guard let previous, previous.appActive, snapshot.appActive else { return nil }
    let prior = Dictionary(uniqueKeysWithValues: previous.sessions.map { ($0.id, $0) })
    var finished: Self?
    var waiting = false
    for session in snapshot.sessions where !session.displaced && session.coreID != nil {
      let status = WorkspaceSessionStatus(session.displayedStatus)
      waiting = waiting || status.needsInput
      guard let old = prior[session.id], old.coreID == session.coreID, !old.displaced else {
        continue
      }
      if status.needsInput && !WorkspaceSessionStatus(old.displayedStatus).needsInput {
        return Self(id: session.id, project: session.projectID, mood: .waiting)
      }
      // A complete turn can fit between two published snapshots.
      if finished == nil, session.agentKind != "shell",
        session.displayedStatus == AnyoneReady.rawValue,
        session.unread,
        snapshot.focused != session.id,
        old.displayedStatus == AnyoneRunning.rawValue
          || (old.displayedStatus == AnyoneReady.rawValue && !old.unread)
      {
        finished = Self(id: session.id, project: session.projectID, mood: .finished)
      }
    }
    return waiting ? nil : finished
  }
}

@MainActor
final class CompanionGuide {
  private var flight: CompanionFlight?
  private var dismiss: Task<Void, Never>?
  private weak var home: CompanionView?
  private var lastTrip: CFTimeInterval?
  private(set) var current: CompanionCue?

  func cancel() {
    dismiss?.cancel()
    dismiss = nil
    flight?.removeFromSuperview()
    flight = nil
    home?.away = false
    home = nil
    current = nil
  }

  func update(
    snapshot: WorkspaceSnapshot, previous: WorkspaceSnapshot?, window: WorkspaceWindow,
    sidebar: SidebarState, terminal: TerminalView?, selected: UUID?, canPresent: Bool
  ) {
    guard canPresent, snapshot.appActive, sidebar.companionMotion,
      !NSWorkspace.shared.accessibilityDisplayShouldReduceMotion,
      terminal?.hasMarkedText() != true, !window.inLiveResize, window.attachedSheet == nil
    else {
      cancel()
      return
    }
    if let current, current.locateInput {
      if selected != current.id { cancel() }
    } else if let current {
      let retained =
        current.mood == .waiting
        ? sidebar.content.activity.waiting : sidebar.content.activity.completed
      if !retained.contains(current.id) { cancel() }
    }
    guard let cue = CompanionCue.next(in: snapshot, after: previous) else { return }
    let now = CACurrentMediaTime()
    guard now - window.lastTerminalInput > 1,
      now - (lastTrip ?? -.infinity) >= 3 || current?.locateInput == true
        || (current?.mood == .finished && cue.mood == .waiting)
    else { return }
    present(cue, in: window, sidebar: sidebar, terminal: terminal, selected: selected)
  }

  @discardableResult
  func present(
    _ cue: CompanionCue, in window: NSWindow, sidebar: SidebarState, terminal: TerminalView?,
    selected: UUID?, preview: Bool = false
  ) -> Bool {
    guard let host = window.contentView, let dock = sidebar.companion, dock.window === window,
      !dock.isHiddenOrHasHiddenAncestor, !dock.visibleRect.isEmpty
    else { return false }
    let view = CompanionFlight(frame: host.bounds)
    let anchor: NSView?
    if sidebar.content.groups.first(where: { $0.id == cue.project })?.collapsed == true {
      // SwiftUI may still hold the previous row while the project is collapsing.
      anchor =
        cue.locateInput ? nil : sidebar.projectAnchors.object(forKey: NSNumber(value: cue.project))
    } else {
      anchor = sidebar.sessionAnchors.object(forKey: cue.id as NSUUID)
    }
    let origin = view.convertFromHost(dock, in: host)
    let destination: CGPoint
    let bend: CGPoint
    if selected == cue.id, let terminal, terminal.window === window,
      !terminal.isWorkspaceFrameCovered, terminal.acceptsWrites,
      !terminal.isHiddenOrHasHiddenAncestor, let cursor = terminal.cursor, cursor.visible
    {
      // Only a deliberate click may send the figure across the terminal.
      // Automatic notifications stay just outside the left edge of the grid.
      let cell = cursor.rect(in: terminal.bounds, flipped: terminal.isFlipped)
      let position = view.convertFromHost(
        terminal, in: host, local: CGPoint(x: cue.locateInput ? cell.minX : 0, y: cell.midY))
      destination = CGPoint(
        x: position.x - 20, y: max(54, min(host.bounds.height - 18, position.y)))
      bend = CGPoint(
        x: cue.locateInput ? origin.x + (destination.x - origin.x) * 0.53 : destination.x,
        y: origin.y + 24)
    } else if let anchor, anchor.window === window, !anchor.isHiddenOrHasHiddenAncestor,
      anchor.visibleRect.contains(CGPoint(x: anchor.bounds.midX, y: anchor.bounds.midY))
    {
      let row = view.convertFromHost(anchor, in: host)
      destination = CGPoint(x: 22, y: row.y + 3)
      bend = CGPoint(x: 20, y: origin.y + (row.y - origin.y) * 0.43)
    } else {
      return false
    }

    cancel()
    home = dock
    current = cue
    if !cue.locateInput { lastTrip = CACurrentMediaTime() }
    flight = view
    dock.away = true
    host.addSubview(view, positioned: .above, relativeTo: nil)
    view.show(cue.mood, origin: origin, via: bend, destination: destination, preview: preview)
    guard !preview else { return true }
    dismiss = Task { @MainActor [weak self] in
      do { try await Task.sleep(for: .seconds(CompanionFigure.duration)) } catch { return }
      self?.cancel()
    }
    return true
  }
}

@MainActor
final class CompanionFlight: NSView {
  private let figure = CompanionFigure()
  override var isFlipped: Bool { true }
  override func hitTest(_ point: NSPoint) -> NSView? { nil }

  override init(frame: CGRect) {
    super.init(frame: frame)
    wantsLayer = true
    setAccessibilityElement(false)
    layer?.addSublayer(figure.root)
  }

  required init?(coder: NSCoder) { nil }

  func convertFromHost(_ view: NSView, in host: NSView, local: CGPoint? = nil) -> CGPoint {
    let p = local ?? CGPoint(x: view.bounds.midX, y: view.bounds.midY)
    let position = view.convert(p, to: host)
    return CGPoint(
      x: position.x - host.bounds.minX,
      y: host.isFlipped ? position.y : host.bounds.maxY - position.y)
  }

  func show(
    _ mood: CompanionMood, origin: CGPoint, via bend: CGPoint, destination: CGPoint, preview: Bool
  ) {
    CATransaction.begin()
    defer { CATransaction.commit() }
    CATransaction.setDisableActions(true)
    let scale: CGFloat = preview ? 0.41 : 0.575
    figure.update(mood, pointing: preview)
    figure.root.position = preview ? destination : origin
    figure.root.setAffineTransform(CGAffineTransform(scaleX: scale, y: scale))
    if !preview { figure.run(from: origin, via: bend, to: destination) }
  }
}
