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
    let color = SidebarAppearance.color
    ZStack {
      if highContrast || contrast == .increased || reduceTransparency {
        color(area == .sidebar ? 0x151720 : 0x1a1c27)
      } else {
        switch area {
        case .toolbar:
          LinearGradient(
            colors: [color(0x222736), color(0x1e2130), color(0x222333)],
            startPoint: .leading, endPoint: .trailing)
        case .sidebar:
          LinearGradient(
            colors: [color(0x1b2030), color(0x171924), color(0x181823)],
            startPoint: .top, endPoint: .bottom)
          RadialGradient(
            colors: [color(0x759aff).opacity(0.085), .clear],
            center: .topLeading, startRadius: 0, endRadius: 320)
        case .welcome:
          color(0x181a25)
          RadialGradient(
            colors: [color(0x637fee).opacity(0.14), .clear],
            center: UnitPoint(x: 0.45, y: 0.12), startRadius: 0, endRadius: 430)
          RadialGradient(
            colors: [color(0x764fcf).opacity(0.07), .clear],
            center: .bottomTrailing, startRadius: 0, endRadius: 410)
        }
      }
    }
    .allowsHitTesting(false)
    .accessibilityHidden(true)
  }
}
