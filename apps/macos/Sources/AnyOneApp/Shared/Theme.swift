import AppKit
import SwiftUI

/// Compatibility facade backed by `DesignTokens` for AppKit, SwiftUI, and CALayer chrome.
enum Theme {
  typealias Tone = DesignTokens.Tone

  static func solid(_ rgb: UInt32) -> NSColor {
    DesignTokens.rgba(rgb)
  }

  static func isDark(_ appearance: NSAppearance) -> Bool {
    appearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua
  }

  // Offscreen AppKit normalizes the high-contrast appearance names to
  // Aqua/Dark Aqua. Only the snapshot process overrides contrast.
  @MainActor static var previewContrast: ColorSchemeContrast? {
    didSet { DesignTokens.setPreviewContrast(previewContrast) }
  }

  @MainActor static func contrast(_ environment: ColorSchemeContrast) -> ColorSchemeContrast {
    previewContrast ?? environment
  }

  static let surface = DesignTokens.Surface.canvas
  static let panel = DesignTokens.Surface.elevated
  static let banner = DesignTokens.Surface.banner
  static let separator = DesignTokens.Stroke.hairline
  static let popover = DesignTokens.Surface.elevated
  static let pickerSide = DesignTokens.Surface.elevatedSide
  static let pickerBody = DesignTokens.Surface.elevated
  static let settingsSide = DesignTokens.Surface.elevatedSide
  static let settingsBody = DesignTokens.Surface.canvas
  static let settingsCard = DesignTokens.Surface.card
  static let settingsField = DesignTokens.Surface.field
  static let settingsSelection = DesignTokens.Fill.rowSelected
  static let rowSelection = DesignTokens.Fill.rowSelected
  static let projectCard = DesignTokens.Surface.card
  static let iconTile = DesignTokens.Surface.iconTile

  static let neutral = DesignTokens.Text.secondary
  static let muted = DesignTokens.Text.tertiary
  static let amber = DesignTokens.Semantic.waiting
  static let warning = DesignTokens.Semantic.warning
  static let running = DesignTokens.Semantic.accent
  static let ready = DesignTokens.Semantic.gitAdded
  static let error = DesignTokens.Semantic.error
  static let highlight = DesignTokens.Semantic.running
  static let success = DesignTokens.Semantic.success
  static let link = DesignTokens.Text.accent
  static let connector = DesignTokens.Stroke.tree
  static let trail = DesignTokens.Semantic.trail
  static let tip = DesignTokens.Semantic.tip
  static let branch = DesignTokens.Semantic.gitBranch
  static let removal = DesignTokens.Semantic.gitRemoved
  static let claude = DesignTokens.Semantic.claude
  static let codex = DesignTokens.Semantic.codex
  static let agy = DesignTokens.Semantic.agy
  static let pi = DesignTokens.Semantic.pi
  static let shell = DesignTokens.Semantic.shell
  static let testMarker = DesignTokens.Semantic.testMarker
  static let cpu = DesignTokens.Semantic.cpu
  static let memory = DesignTokens.Semantic.memory
  static let metricsLabel = DesignTokens.Text.secondary

  static let flatSidebar = DesignTokens.Surface.chrome
  static let flatContent = DesignTokens.Surface.canvas
  static let signalBase = DesignTokens.Surface.signalBase
  static let welcome = DesignTokens.Surface.canvas
}

/// A CGColor captures one appearance. Refresh only when AppKit changes it.
@MainActor
class ThemePane: NSView {
  private let fill: Theme.Tone
  private let border: Theme.Tone?
  private let borderWidth: CGFloat
  var appearanceChanged: (() -> Void)?

  init(
    _ fill: Theme.Tone, border: Theme.Tone? = nil, borderWidth: CGFloat = 0.5, frame: NSRect = .zero
  ) {
    self.fill = fill
    self.border = border
    self.borderWidth = borderWidth
    super.init(frame: frame)
    wantsLayer = true
    layer?.cornerCurve = .continuous
    updateColors()
  }

  required init?(coder: NSCoder) { nil }

  override func viewDidChangeEffectiveAppearance() {
    super.viewDidChangeEffectiveAppearance()
    updateColors()
    appearanceChanged?()
  }

  private func updateColors() {
    effectiveAppearance.performAsCurrentDrawingAppearance {
      layer?.backgroundColor = fill.native.cgColor
      if let border {
        layer?.borderColor = border.native.cgColor
        layer?.borderWidth = borderWidth
      }
    }
  }
}
