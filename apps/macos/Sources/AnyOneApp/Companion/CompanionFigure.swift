import AppKit
import QuartzCore
import SwiftUI

/// The figure stays at the crown. Only the face turns toward a guide light.
@MainActor
final class CompanionView: NSView {
  private(set) var artwork: CompanionArtwork?
  private var pose: CompanionArtwork.Pose = .idle
  private var allowsMotion = true
  private var dark: Bool?
  private var small = false
  override var isFlipped: Bool { true }
  override func hitTest(_ point: NSPoint) -> NSView? { nil }

  override init(frame frameRect: NSRect) {
    super.init(frame: frameRect)
    wantsLayer = true
    setAccessibilityElement(false)
  }

  required init?(coder: NSCoder) { nil }

  override func viewDidChangeEffectiveAppearance() {
    super.viewDidChangeEffectiveAppearance()
    needsLayout = true
  }

  override func layout() {
    super.layout()
    display(pose, allowsMotion: allowsMotion)
  }

  func display(_ value: CompanionArtwork.Pose, allowsMotion: Bool = true) {
    self.allowsMotion = allowsMotion
    let side = min(bounds.width, bounds.height)
    let night = Theme.isDark(effectiveAppearance)
    CATransaction.begin()
    defer { CATransaction.commit() }
    CATransaction.setDisableActions(true)
    if !allowsMotion {
      layer?.removeAnimation(forKey: "poseCrossfade")
    }
    if pose != value || night != dark || small != (side <= 32) || artwork == nil {
      let shouldCrossfade =
        allowsMotion && artwork != nil && pose != value && !MotionTokens.reduceMotion
        && window?.isVisible == true
      pose = value
      dark = night
      small = side <= 32
      // SwiftUI may deliver a new pose just after the guide starts.
      let turn = artwork?.face.animation(forKey: "look")
      artwork?.root.removeFromSuperlayer()
      let parts = CompanionArtwork(pose, dark: night, size: side)
      artwork = parts
      layer?.addSublayer(parts.root)
      if let turn { parts.face.add(turn, forKey: "look") }
      if shouldCrossfade {
        let fade = CATransition()
        fade.type = .fade
        fade.duration = MotionTokens.poseCrossfadeDuration
        fade.timingFunction = MotionTokens.timingFunction(.selection)
        layer?.add(fade, forKey: "poseCrossfade")
      }
    }
    guard let root = artwork?.root else { return }
    root.position = CGPoint(x: bounds.midX, y: bounds.midY)
    root.setAffineTransform(
      CGAffineTransform(scaleX: side / root.bounds.width, y: side / root.bounds.height))
  }

  func turn(right: Bool) {
    guard let face = artwork?.face else { return }
    let look = CAKeyframeAnimation(keyPath: "transform.translation.x")
    let distance: CGFloat = right ? 3.5 : -3.5
    look.values = [0, distance, distance, 0]
    look.keyTimes = [0, 0.19, 0.76, 1]
    look.beginTime = face.convertTime(CACurrentMediaTime(), from: nil)
    look.duration = SidebarFlowView.hintDuration
    look.preferredFrameRateRange = SidebarFlowView.ambientRate
    face.add(look, forKey: "look")
  }

  func stop() {
    artwork?.face.removeAnimation(forKey: "look")
    layer?.removeAnimation(forKey: "poseCrossfade")
  }
}

struct CompanionBadge: NSViewRepresentable {
  let mood: CompanionArtwork.Pose
  var allowsMotion = true
  let register: (CompanionView) -> Void

  func makeNSView(context: Context) -> CompanionView { CompanionView(frame: .zero) }

  func updateNSView(_ view: CompanionView, context: Context) {
    register(view)
    view.display(mood, allowsMotion: allowsMotion)
  }

  static func dismantleNSView(_ view: CompanionView, coordinator: ()) { view.stop() }
}
