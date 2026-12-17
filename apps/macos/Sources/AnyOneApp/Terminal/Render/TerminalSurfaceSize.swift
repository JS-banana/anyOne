import Foundation

struct TerminalSurfaceSize: Equatable, Sendable {
  let width: Int
  let height: Int
  let scale: CGFloat
  var fontSize: TerminalFont = .standard

  func grid(_ metrics: CellMetrics) -> TerminalGrid {
    metrics.grid(pixelWidth: width, pixelHeight: height)
  }
}
