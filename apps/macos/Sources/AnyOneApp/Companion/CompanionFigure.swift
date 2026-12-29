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
  private var from = 0.0
  private var target: Double?
  var isPlaying: Bool { timer?.isValid == true }

  private var highContrast = false
  private var style = CompanionStyle()
  private var paintedSize = CGSize.zero
  var open: (() -> Void)?
  override var isFlipped: Bool { true }

  override init(frame frameRect: NSRect) {
    super.init(frame: frameRect)
    wantsLayer = true
    layerContentsRedrawPolicy = .onSetNeedsDisplay
    setAccessibilityElement(true)
    setAccessibilityRole(.button)
    setAccessibilityLabel("小卷，查看此刻")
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

  private func paint() {
    guard bounds.width > 0, bounds.height > 0 else { return }
    let art = CompanionArtwork(
      size: bounds.size, night: Theme.isDark(effectiveAppearance), contrast: highContrast,
      style: style)
    if let action {
      let t = Double(frameIndex) / MotionTokens.companionFPS
      if let crossing {
        art.cross(crossing, toward: action, at: t)
      } else {
        art.perform(action, at: t, from: from, target: target, lane: lane)
      }
    } else {
      art.landscape(behindNotice: lane != nil)
      let x = lane?.center(in: art) ?? art.center + (pose == .working ? -4 : 4)
      let heading = pose == .low ? 1 : lane?.direction ?? 1
      let gaze = lookingRight.map { ($0 ? 1.0 : -1.0) * heading } ?? 0
      art.resting(pose, x: x, facing: heading, gaze: gaze)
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

  func advance(to instant: Double) {
    guard let action else { return }
    let elapsed = max(0, instant - started)
    if let path = crossing, elapsed >= path.duration {
      crossing = nil
      from = path.to
      started = instant
      frameIndex = 0
      paint()
      return
    }
    if crossing == nil && elapsed >= action.timing.duration {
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
    isWandering = false
    action = nil
    target = nil
    frameIndex = -1
  }

  func cancelPlayback() {
    guard action != nil else { return }
    reset()
    paint()
  }

  override func viewWillMove(toWindow newWindow: NSWindow?) {
    if newWindow == nil { reset() }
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

  override func hitTest(_ point: NSPoint) -> NSView? {
    guard let artwork, open != nil, !isHiddenOrHasHiddenAncestor else { return nil }
    let p = convert(point, from: superview)
    return bounds.contains(p) && artwork.footprint.contains(p) ? self : nil
  }

  override func mouseDown(with event: NSEvent) {}

  override func mouseUp(with event: NSEvent) {
    if artwork?.footprint.contains(convert(event.locationInWindow, from: nil)) == true { open?() }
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
