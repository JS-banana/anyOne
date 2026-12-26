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
            startPoint: .topLeading, endPoint: .bottomTrailing)
          RadialGradient(
            colors: [Theme.sidebarGlow.color.opacity(0.19), .clear],
            center: .top, startRadius: 0, endRadius: 152)
          RadialGradient(
            colors: [Theme.cornerGlow.color.opacity(0.075), .clear],
            center: .bottomLeading, startRadius: 0, endRadius: 295)
        case .welcome:
          Theme.welcome.color
          RadialGradient(
            colors: [Theme.welcomeGlow.color.opacity(0.17), .clear],
            center: UnitPoint(x: 0.33, y: 0.08), startRadius: 0, endRadius: 550)
          RadialGradient(
            colors: [Theme.cornerGlow.color.opacity(0.10), .clear],
            center: .bottomTrailing, startRadius: 0, endRadius: 510)
        }
      }
    }
    .allowsHitTesting(false)
    .accessibilityHidden(true)
  }
}
