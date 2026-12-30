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
        DesignTokens.Surface.toolbar.color
        if !flat {
          LinearGradient(
            colors: [DesignTokens.Semantic.action.color.opacity(0.01), .clear],
            startPoint: .topLeading, endPoint: .bottomTrailing)
        }
      case .sidebar:
        DesignTokens.Surface.chrome.color
        if !flat {
          RadialGradient(
            colors: [
              DesignTokens.Semantic.action.color.opacity(colorScheme == .dark ? 0.07 : 0.035),
              .clear,
            ],
            center: UnitPoint(x: 0.5, y: 0.0), startRadius: 0, endRadius: 438)
        }
      case .welcome:
        DesignTokens.Surface.canvas.color
        if !flat {
          RadialGradient(
            colors: [DesignTokens.Semantic.action.color.opacity(0.065), .clear],
            center: UnitPoint(x: 0.5, y: 0.12), startRadius: 0, endRadius: 360)
          horizon
        }
      }
    }
    .allowsHitTesting(false)
    .accessibilityHidden(true)
  }

  // Confine the landscape to the margins of non-terminal pages. No clock or
  // bitmap assets scale with a resize. The companion has its own pixel grid.
  private var horizon: some View {
    let tint = DesignTokens.Semantic.action.color
    return Canvas { context, size in
      let width = size.width
      let height = size.height
      let rise = min(height * 0.12, 94)
      for levels: [CGFloat] in [
        [
          0.08, 0.10, 0.07, 0.14, 0.13, 0.21, 0.18, 0.28, 0.23, 0.36, 0.31, 0.49, 0.42, 0.65, 0.82,
          0.7, 1,
        ],
        [
          0, 0.03, 0.02, 0.10, 0.06, 0.14, 0.09, 0.18, 0.17, 0.25, 0.20, 0.32, 0.29, 0.39, 0.32,
          0.5, 0.36,
        ],
      ] {
        var ridge = Path()
        ridge.move(to: CGPoint(x: 0, y: height))
        for (index, level) in levels.enumerated() {
          ridge.addLine(
            to: CGPoint(
              x: width * CGFloat(index) / CGFloat(levels.count - 1),
              y: height - rise * level))
        }
        ridge.addLine(to: CGPoint(x: width, y: height))
        ridge.closeSubpath()
        context.fill(
          ridge,
          with: .linearGradient(
            Gradient(colors: [tint.opacity(0.02), tint.opacity(0.095)]),
            startPoint: CGPoint(x: 0, y: height - rise), endPoint: CGPoint(x: width, y: height)))
      }
      guard width > 490, height > 340 else { return }
      let path = [
        CGPoint(x: width - 166, y: 54), CGPoint(x: width - 132, y: 62),
        CGPoint(x: width - 122, y: 81), CGPoint(x: width - 93, y: 85),
        CGPoint(x: width - 71, y: 69), CGPoint(x: width - 45, y: 80),
        CGPoint(x: width - 56, y: 100),
        CGPoint(x: width - 93, y: 85),
      ]
      var trace = Path()
      trace.addLines(path)
      context.stroke(trace, with: .color(tint.opacity(0.19)), lineWidth: 0.75)
      for (i, p) in path.dropLast().enumerated() {
        let radius: CGFloat = i == 4 ? 2.6 : 1.4
        context.fill(
          Path(
            ellipseIn: CGRect(
              x: p.x - radius, y: p.y - radius, width: 2 * radius, height: 2 * radius)),
          with: .color(tint.opacity(0.42)))
      }
    }
  }
}
