import AppKit
import SwiftUI

/// The popover is anchored to the stationary stage. Only the pixels and
/// the character's hit rectangle change while it crosses the sidebar.
@MainActor
final class CompanionView: NSView {
  private var picture: CGImage?
  private(set) var artwork: CompanionArtwork?
  private(set) var lookingRight: Bool?
  private(set) var pose: CompanionArtwork.Pose = .idle
  private var reserved = false
  private var highContrast = false
  private var paintedSize = CGSize.zero
  var open: (() -> Void)?
  override var isFlipped: Bool { true }

  static func noticeInset(_ width: CGFloat) -> CGFloat { min(124, round(width * 0.4)) }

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
    if paintedSize != bounds.size || artwork?.night != Theme.isDark(effectiveAppearance) {
      paint()
    }
  }

  func display(_ value: CompanionArtwork.Pose, notice: Bool = false, contrast: Bool = false) {
    guard pose != value || reserved != notice || highContrast != contrast || artwork == nil else {
      return
    }
    pose = value
    reserved = notice
    highContrast = contrast
    setAccessibilityValue(pose.rawValue)
    paint()
  }

  private func paint() {
    guard bounds.width > 0, bounds.height > 0 else { return }
    let art = CompanionArtwork(
      size: bounds.size, night: Theme.isDark(effectiveAppearance), contrast: highContrast)
    art.landscape()
    let x = reserved ? Self.noticeInset(bounds.width) / 4 : art.center + (pose == .working ? -4 : 4)
    art.resting(pose, x: x, gaze: lookingRight.map { $0 ? 1 : -1 } ?? 0)
    artwork = art
    paintedSize = bounds.size
    picture = art.image()
    needsDisplay = true
  }

  override func draw(_ dirtyRect: NSRect) {
    guard let context = NSGraphicsContext.current?.cgContext, let picture else { return }
    CompanionArtwork.draw(picture, at: .zero, in: context)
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
  let notice: Bool
  let contrast: Bool
  let open: (() -> Void)?
  let register: (CompanionView) -> Void

  func makeNSView(context: Context) -> CompanionView { CompanionView(frame: .zero) }

  func updateNSView(_ view: CompanionView, context: Context) {
    register(view)
    view.open = open
    view.display(mood, notice: notice, contrast: contrast)
  }

  static func dismantleNSView(_ view: CompanionView, coordinator: ()) {
    view.open = nil
    view.stop()
  }
}
