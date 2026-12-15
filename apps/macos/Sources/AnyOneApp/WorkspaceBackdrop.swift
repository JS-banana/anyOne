import SwiftUI

/// Drawn by the window chrome only. The Metal terminal keeps its opaque
/// surface, explicit colors, selection and cursor.
struct WorkspaceBackdrop: View {
  enum Area { case sidebar, toolbar, welcome }
  let area: Area
  var highContrast = false
  @Environment(\.colorSchemeContrast) private var contrast
  @Environment(\.accessibilityReduceTransparency) private var reduceTransparency

  var body: some View {
    ZStack {
      if highContrast || Theme.contrast(contrast) == .increased || reduceTransparency {
        (area == .sidebar ? Theme.flatSidebar : Theme.flatContent).color
      } else {
        switch area {
        case .toolbar:
          LinearGradient(
            colors: Theme.toolbar,
            startPoint: .leading, endPoint: .trailing)
        case .sidebar:
          LinearGradient(
            colors: Theme.sidebar,
            startPoint: .top, endPoint: .bottom)
          RadialGradient(
            colors: [Theme.sidebarGlow.color.opacity(0.085), .clear],
            center: .topLeading, startRadius: 0, endRadius: 320)
        case .welcome:
          Theme.welcome.color
          RadialGradient(
            colors: [Theme.welcomeGlow.color.opacity(0.14), .clear],
            center: UnitPoint(x: 0.45, y: 0.12), startRadius: 0, endRadius: 430)
          RadialGradient(
            colors: [Theme.cornerGlow.color.opacity(0.07), .clear],
            center: .bottomTrailing, startRadius: 0, endRadius: 410)
        }
      }
    }
    .allowsHitTesting(false)
    .accessibilityHidden(true)
  }
}
