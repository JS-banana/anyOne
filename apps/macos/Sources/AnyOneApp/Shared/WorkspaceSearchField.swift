import AppKit

/// Keep the native search editor, clear button and IME. Drawing one surface
/// avoids stretching AppKit's fixed-height bezel to fit the panel.
@MainActor
final class WorkspaceSearchField: NSSearchField {
  private final class Cell: NSSearchFieldCell {
    override func draw(withFrame cellFrame: NSRect, in controlView: NSView) {
      drawInterior(withFrame: cellFrame, in: controlView)
    }
  }

  override class var cellClass: AnyClass? {
    get { Cell.self }
    set {}
  }

  override init(frame: NSRect) {
    super.init(frame: frame)
    font = .systemFont(ofSize: 13)
    textColor = DesignTokens.Text.primary.native
    wantsLayer = true
    layer?.cornerRadius = 8
    layer?.borderWidth = 1
    updateColors()
  }

  required init?(coder: NSCoder) { nil }

  func setHint(_ text: String) {
    placeholderAttributedString = NSAttributedString(
      string: text, attributes: [.foregroundColor: DesignTokens.Text.tertiary.native])
  }

  override func viewDidChangeEffectiveAppearance() {
    super.viewDidChangeEffectiveAppearance()
    updateColors()
  }

  private func updateColors() {
    effectiveAppearance.performAsCurrentDrawingAppearance {
      layer?.backgroundColor = DesignTokens.Surface.field.native.cgColor
      layer?.borderColor = DesignTokens.Stroke.control.native.cgColor
    }
  }

  override func drawFocusRingMask() {
    NSBezierPath(roundedRect: bounds, xRadius: 8, yRadius: 8).fill()
  }
}
