import CoreGraphics
import Foundation
import ImageIO
import UniformTypeIdentifiers

struct TerminalFixture: Sendable {
  let source: URL
  let output: URL
  let grid: TerminalGrid
  let scale: CGFloat
  var fontSize: TerminalFontSize = .standard

  // Called on a utility thread; fixture output never requires a window.
  func render() throws {
    let bytes = try Data(contentsOf: source, options: .mappedIfSafe)
    let image = try Self.image(bytes, grid: grid, scale: scale, fontSize: fontSize)
    guard
      let destination = CGImageDestinationCreateWithURL(
        output as CFURL, UTType.png.identifier as CFString, 1, nil)
    else { throw TerminalRenderError.resource }
    CGImageDestinationAddImage(destination, image, nil)
    guard CGImageDestinationFinalize(destination) else { throw TerminalRenderError.resource }
  }

  static func image(
    _ bytes: Data, grid: TerminalGrid, scale: CGFloat, fontSize: TerminalFontSize = .standard
  ) throws -> CGImage {
    let fonts = TerminalFonts(scale: scale, size: fontSize)
    let runtime = try TerminalRuntime()
    let id = try runtime.replay(bytes, grid: grid, metrics: fonts.metrics)
    let renderer = try TerminalRenderer()
    return try renderer.image(runtime: runtime.raw, id: id, grid: grid, fonts: fonts)
  }
}
