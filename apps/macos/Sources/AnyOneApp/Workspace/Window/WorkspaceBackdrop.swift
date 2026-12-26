import SwiftUI

/// Drawn by the window chrome only. The Metal terminal keeps its opaque
/// surface, explicit colors, selection and cursor.
struct WorkspaceBackdrop: View {
  enum Area { case sidebar, toolbar, welcome }
  let area: Area
  var highContrast = false
  @Environment(\.colorScheme) private var colorScheme
  @Environment(\.colorSchemeContrast) private var contrast
  @Environment(\.accessibilityReduceTransparency) private var reduceTransparency

  var body: some View {
    let flat = highContrast || Theme.contrast(contrast) == .increased || reduceTransparency
    ZStack {
      switch area {
      case .toolbar:
        DesignTokens.Surface.chrome.color
      case .sidebar:
        DesignTokens.Surface.chrome.color
        if !flat && colorScheme == .dark {
          RadialGradient(
            colors: [DesignTokens.Semantic.accent.color.opacity(0.055), .clear],
            center: UnitPoint(x: 0.5, y: 0.0), startRadius: 0, endRadius: 128)
        }
      case .welcome:
        DesignTokens.Surface.canvas.color
        if !flat && colorScheme == .dark {
          RadialGradient(
            colors: [DesignTokens.Semantic.accent.color.opacity(0.035), .clear],
            center: UnitPoint(x: 0.5, y: 0.12), startRadius: 0, endRadius: 360)
        }
      }
    }
    .allowsHitTesting(false)
    .accessibilityHidden(true)
  }
}
