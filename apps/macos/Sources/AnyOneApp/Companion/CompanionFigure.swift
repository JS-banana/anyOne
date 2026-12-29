import AppKit
import QuartzCore
import SwiftUI

/// The popover is anchored to the stationary stage. Only the pixels and
/// the character's hit rectangle change while it crosses the sidebar.
@MainActor
final class CompanionView: NSView {
  private var picture: CGImage?
  private(set) var artwork: CompanionArtwork?
  private(set) var lookingRight: Bool?
  private(set) var pose: CompanionArtwork.Pose = .idle
  private var lane: CompanionLane?
  private var timer: Timer?
  private var walk = CompanionWalk()
  private var crossing: CompanionCrossing?
  private(set) var isWandering = false {
    didSet { if oldValue != isWandering { wanderChanged?(isWandering) } }
  }
  var wanderChanged: ((Bool) -> Void)?
  private(set) var action: CompanionAction?
  private(set) var started = 0.0
  private var frameIndex = -1
  private(set) var touch: CompanionTouch?
  private var press: CompanionPress?
  private var tracking: NSTrackingArea?
  private var gaze = 0.0
  private var greeted = false
  private var strokeX: CGFloat?
  private var strokeTime = -Double.infinity
  private var strokeDirection = 0
  private var reversals = 0
  private var pats = 0
  var canInteract: () -> Bool = { false }
  private var from = 0.0
  private var target: Double?
  var isPlaying: Bool { timer?.isValid == true }

  private var highContrast = false
  private var style = CompanionStyle()
  private var paintedSize = CGSize.zero
  var open: (() -> Void)? {
    didSet {
      // SwiftUI can finish the initial layout before the workspace connects.
      // Installing the action does not itself trigger updateTrackingAreas.
      if (oldValue == nil) != (open == nil) { refreshTracking() }
    }
  }
  var menuProvider: () -> NSMenu? = { nil }
  override var isFlipped: Bool { true }

  override init(frame frameRect: NSRect) {
    super.init(frame: frameRect)
    wantsLayer = true
    layerContentsRedrawPolicy = .onSetNeedsDisplay
    setAccessibilityElement(true)
    setAccessibilityRole(.button)
    setAccessibilityLabel("小卷，查看此刻")
    setAccessibilityHelp("显示菜单可定位当前会话或关闭动效")
  }

  required init?(coder: NSCoder) { nil }

  override func viewDidChangeEffectiveAppearance() {
    super.viewDidChangeEffectiveAppearance()
    needsLayout = true
  }

  override func layout() {
    super.layout()
    if paintedSize != bounds.size || artwork?.railIsDark != Theme.isDark(effectiveAppearance) {
      reset()
      paint()
    }
  }

  func setStyle(_ style: CompanionStyle) {
    guard self.style != style else { return }
    reset()
    self.style = style
    paint()
  }

  func display(_ value: CompanionArtwork.Pose, lane: CompanionLane? = nil, contrast: Bool = false) {
    guard pose != value || self.lane != lane || highContrast != contrast || artwork == nil else {
      return
    }
    pose = value
    self.lane = lane
    highContrast = contrast
    setAccessibilityValue(pose.rawValue)
    paint()
  }

  private var interactive: Bool { open != nil && lane == nil && canInteract() }
  private var restingX: Double {
    guard let artwork else { return bounds.width / 4 }
    return lane?.center(in: artwork) ?? artwork.center + (pose == .working ? -4 : 4)
  }

  private func paint() {
    guard bounds.width > 0, bounds.height > 0 else { return }
    let art = CompanionArtwork(
      size: bounds.size, night: Theme.isDark(effectiveAppearance), contrast: highContrast,
      style: style)
    let t = Double(max(0, frameIndex)) / MotionTokens.companionFPS
    if let touch {
      if let path = crossing {
        art.cross(path, toward: .meadow, at: t)
      } else {
        art.react(touch, at: t, from: from)
      }
    } else if let action {
      if let crossing {
        art.cross(crossing, toward: action.field, at: t)
      } else {
        art.perform(action, at: t, from: from, target: target, lane: lane)
      }
    } else {
      art.landscape(behindNotice: lane != nil)
      let x = lane?.center(in: art) ?? art.center + (pose == .working ? -4 : 4)
      let heading = pose == .low ? 1 : lane?.direction ?? 1
      let eyes = lookingRight.map { ($0 ? 1.0 : -1.0) * heading } ?? gaze
      art.resting(pose, x: x, facing: heading, gaze: eyes)
    }
    artwork = art
    paintedSize = bounds.size
    picture = art.image()
    needsDisplay = true
  }

  override func draw(_ dirtyRect: NSRect) {
    guard let context = NSGraphicsContext.current?.cgContext, let picture else { return }
    CompanionArtwork.draw(picture, at: .zero, in: context)
  }

  /// Sample the current instant, skipping late frames. There is no timer
  /// when the character is parked, nor a queue to drain after an interruption.
  func play(_ next: CompanionAction, targetX: CGFloat? = nil) {
    guard let artwork, bounds.width > 0 else { return }
    reset()
    action = next
    started = CACurrentMediaTime()
    from = artwork.position.x / CompanionArtwork.cell
    target = targetX.map { $0 / CompanionArtwork.cell }
    advance(to: started)
    startClock()
  }

  func wander() {
    guard artwork != nil, lane == nil else { return }
    reset()
    isWandering = true
    nextLeg(at: CACurrentMediaTime())
    startClock()
  }

  private func nextLeg(at instant: Double) {
    guard let art = artwork else { return }
    var generator = SystemRandomNumberGenerator()
    let next = walk.next(using: &generator)
    from = art.position.x / CompanionArtwork.cell
    crossing = CompanionCrossing(
      previous: action, from: from, to: next.origin(width: art.width), width: art.width)
    action = next
    started = instant
    frameIndex = -1
    advance(to: instant)
  }

  private func startClock() {
    let timer = Timer(
      timeInterval: 1 / MotionTokens.companionFPS, repeats: true
    ) { [weak self] timer in
      guard let self else {
        timer.invalidate()
        return
      }
      // This timer is registered exclusively on RunLoop.main.
      MainActor.assumeIsolated { self.advance(to: CACurrentMediaTime()) }
    }
    self.timer = timer
    RunLoop.main.add(timer, forMode: .common)
  }

  private func react(_ value: CompanionTouch, from x: Double) {
    reset()
    touch = value
    from = x
    started = CACurrentMediaTime()
    frameIndex = 0
    paint()
    if value.duration > 0 { startClock() }
  }

  func advance(to instant: Double) {
    guard action != nil || touch != nil else { return }
    let elapsed = max(0, instant - started)
    if let path = crossing, elapsed >= path.duration {
      if touch != nil {
        cancelPlayback()
        return
      }
      crossing = nil
      from = path.to
      started = instant
      frameIndex = 0
      paint()
      return
    }
    if crossing == nil, let touch, elapsed >= touch.duration {
      if let x = touch.landing, abs(x - restingX) > 3, let artwork {
        crossing = CompanionCrossing(previous: nil, from: x, to: restingX, width: artwork.width)
        started = instant
        frameIndex = 0
        paint()
      } else {
        cancelPlayback()
      }
      return
    }
    if crossing == nil, let action, elapsed >= action.timing.duration {
      if isWandering { nextLeg(at: instant) } else { cancelPlayback() }
      return
    }
    // Small variations on either side of a tick must still sample the same
    // nominal instant. Truncating would alternate duplicate and skipped frames.
    let frame = Int((elapsed * MotionTokens.companionFPS).rounded())
    guard frame > frameIndex else { return }
    frameIndex = frame
    paint()
  }

  private func reset() {
    timer?.invalidate()
    timer = nil
    crossing = nil
    touch = nil
    gaze = 0
    releasePress()
    isWandering = false
    action = nil
    target = nil
    frameIndex = -1
  }

  func cancelPlayback() {
    guard action != nil || touch != nil || press != nil || gaze != 0 else { return }
    reset()
    paint()
  }

  override func viewWillMove(toWindow newWindow: NSWindow?) {
    if newWindow == nil {
      reset()
      clearHover()
      paintedSize = .zero
    }
    super.viewWillMove(toWindow: newWindow)
  }

  func turn(right: Bool) {
    lookingRight = right
    paint()
  }

  func stop() {
    guard lookingRight != nil else { return }
    lookingRight = nil
    paint()
  }

  // Leave the entire lamp strip (including overflow) to SwiftUI. Neither a
  // transparent corner nor a flying prop should act like a click on the pet.
  private func inSky(_ p: CGPoint) -> Bool {
    bounds.contains(p) && p.y < bounds.height - 28
  }

  override func hitTest(_ point: NSPoint) -> NSView? {
    guard let artwork, open != nil, !isHiddenOrHasHiddenAncestor else { return nil }
    let p = convert(point, from: superview)
    guard inSky(p), lane == nil || artwork.hitRect.contains(p) else { return nil }
    return self
  }

  override func viewDidMoveToWindow() {
    super.viewDidMoveToWindow()
    refreshTracking()
    if window != nil { needsLayout = true }
  }

  private func refreshTracking() {
    if open != nil && window != nil {
      guard tracking == nil else { return }
      let area = NSTrackingArea(
        rect: .zero,
        options: [.activeInKeyWindow, .mouseEnteredAndExited, .mouseMoved, .inVisibleRect],
        owner: self)
      tracking = area
      addTrackingArea(area)
    } else if let tracking {
      removeTrackingArea(tracking)
      self.tracking = nil
    }
  }

  private func clearHover() {
    greeted = false
    strokeX = nil
    reversals = 0
    strokeDirection = 0
    if gaze != 0 {
      gaze = 0
      if !isPlaying && press == nil { paint() }
    }
  }

  override func mouseEntered(with event: NSEvent) { mouseMoved(with: event) }
  override func mouseExited(with event: NSEvent) { clearHover() }

  override func mouseMoved(with event: NSEvent) {
    guard interactive, press == nil, let art = artwork else { return }
    let point = convert(event.locationInWindow, from: nil)
    guard inSky(point) else {
      clearHover()
      return
    }
    let offset = point.x - art.position.x
    if !isPlaying {
      let next = abs(offset) < 8 ? 0.0 : offset > 0 ? 1.0 : -1.0
      if gaze != next {
        gaze = next
        paint()
      }
    }
    guard abs(offset) <= 21, point.y >= art.footprint.minY - 5, point.y < art.position.y - 5,
      action == nil || isWandering
    else {
      strokeX = nil
      return
    }
    if !greeted && !isPlaying {
      greeted = true
      react(.wave, from: art.position.x / 2)
    }
    if strokeX == nil || event.timestamp - strokeTime > 0.65 {
      strokeX = point.x
      strokeTime = event.timestamp
      strokeDirection = 0
      reversals = 0
      return
    }
    guard let x = strokeX, abs(point.x - x) > 5 else { return }
    let direction = point.x > x ? 1 : -1
    if strokeDirection == -direction { reversals += 1 }
    strokeDirection = direction
    strokeX = point.x
    strokeTime = event.timestamp
    if reversals >= 2 {
      strokeX = nil
      pats = (pats + 1) % 3
      react(.pat(pats), from: art.safeX(art.position.x / 2))
    }
  }

  override func mouseDown(with event: NSEvent) {
    guard open != nil, let art = artwork else { return }
    let p = convert(event.locationInWindow, from: nil)
    guard inSky(p) else { return }
    let hold = CompanionPress(point: p, timestamp: event.timestamp, art: art)
    guard hold.body || interactive else { return }
    // Freeze the exact frame the user pressed. The pointer owns this
    // gesture until release, even if it leaves the small character.
    reset()
    press = hold
    (window as? WorkspaceWindow)?.companionPress = self
  }

  private func releasePress() {
    press = nil
    if let host = window as? WorkspaceWindow, host.companionPress === self {
      host.companionPress = nil
    }
  }

  override func mouseDragged(with event: NSEvent) {
    guard var hold = press, let art = artwork else { return }
    hold.move(to: convert(event.locationInWindow, from: nil), time: event.timestamp)
    press = hold
    guard hold.body, hold.dragged, interactive else { return }
    let grip = hold.held(in: art)
    let frame = CompanionTouch.carry(lift: round(grip.lift), facing: grip.heading)
    guard touch != frame || from != round(grip.x) else { return }
    touch = frame
    from = round(grip.x)
    paint()
  }

  override func mouseUp(with event: NSEvent) {
    guard var hold = press, let art = artwork else { return }
    let point = convert(event.locationInWindow, from: nil)
    hold.move(to: point, time: event.timestamp)
    releasePress()
    guard inSky(point) else {
      reset()
      paint()
      return
    }
    if !hold.dragged && hold.body {
      reset()
      paint()
      open?()
    } else if hold.dragged && hold.body && interactive {
      let grip = hold.held(in: art)
      let travel = min(art.width * 0.25, max(-art.width * 0.25, hold.velocity * 0.09))
      let to = art.safeX(grip.x + travel)
      react(.drop(lift: grip.lift, to: to, facing: grip.heading), from: grip.x)
    } else if !hold.dragged && !hold.body && interactive {
      react(
        .fetch(x: art.safeX(hold.start.x / 2), y: max(5, hold.start.y / 2)),
        from: art.safeX(art.position.x / 2))
    } else {
      reset()
      paint()
    }
  }

  override func menu(for event: NSEvent) -> NSMenu? {
    guard open != nil, inSky(convert(event.locationInWindow, from: nil)) else { return nil }
    return menuProvider()
  }

  override func accessibilityPerformShowMenu() -> Bool {
    guard open != nil, let menu = menuProvider() else { return false }
    return menu.popUp(positioning: nil, at: artwork?.position ?? .zero, in: self)
  }

  override func accessibilityPerformPress() -> Bool {
    guard let open else { return false }
    open()
    return true
  }
}

struct CompanionBadge: NSViewRepresentable {
  let mood: CompanionArtwork.Pose
  let lane: CompanionLane?
  let contrast: Bool
  var style = CompanionStyle()
  let open: (() -> Void)?
  let register: (CompanionView) -> Void

  func makeNSView(context: Context) -> CompanionView { CompanionView(frame: .zero) }

  func updateNSView(_ view: CompanionView, context: Context) {
    register(view)
    view.open = open
    view.setStyle(style)
    view.display(mood, lane: lane, contrast: contrast)
  }

  static func dismantleNSView(_ view: CompanionView, coordinator: ()) {
    view.open = nil
    view.wanderChanged = nil
    view.cancelPlayback()
    view.stop()
  }
}
