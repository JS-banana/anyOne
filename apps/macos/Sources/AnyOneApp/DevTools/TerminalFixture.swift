import CoreGraphics
import CoreText
import CryptoKit
import Foundation
import ImageIO
import UniformTypeIdentifiers

struct TerminalFixture: Sendable {
  let source: URL
  let output: URL
  let grid: TerminalGrid
  let scale: CGFloat
  var fontSize: TerminalFont = .standard
  var style = TerminalStyle()

  // Called on a utility thread; fixture output never requires a window.
  func render() throws {
    let bytes = try Data(contentsOf: source, options: .mappedIfSafe)
    let image = try Self.image(bytes, grid: grid, scale: scale, fontSize: fontSize, style: style)
    guard
      let destination = CGImageDestinationCreateWithURL(
        output as CFURL, UTType.png.identifier as CFString, 1, nil)
    else { throw TerminalRenderError.resource }
    let properties = [
      kCGImagePropertyPNGDictionary: [
        kCGImagePropertyPNGDescription: try conditions(bytes, grid: grid, scale: scale)
      ]
    ]
    CGImageDestinationAddImage(destination, image, properties as CFDictionary)
    guard CGImageDestinationFinalize(destination) else { throw TerminalRenderError.resource }
  }

  /// What the image depends on besides the code, stored in the PNG so two
  /// renders can be compared under the same input, grid, font, and scale.
  func conditions(_ bytes: Data, grid: TerminalGrid, scale: CGFloat) throws -> String {
    let font = TerminalFonts(scale: scale, size: fontSize).textFace.regular
    let fields: [String: Any] = [
      "input_sha256": SHA256.hash(data: bytes).map { String(format: "%02x", $0) }.joined(),
      "input_bytes": bytes.count,
      "cols": Int(grid.cols), "rows": Int(grid.rows), "scale": Double(scale),
      "font_points": fontSize.points, "font": CTFontCopyPostScriptName(font) as String,
      "palette": String(describing: style.palette),
      "increased_contrast": style.increasedContrast,
    ]
    let json = try JSONSerialization.data(withJSONObject: fields, options: .sortedKeys)
    return String(decoding: json, as: UTF8.self)
  }

  static func image(
    _ bytes: Data, grid: TerminalGrid, scale: CGFloat, fontSize: TerminalFont = .standard,
    style: TerminalStyle = TerminalStyle()
  ) throws -> CGImage {
    let fonts = TerminalFonts(scale: scale, size: fontSize)
    let runtime = try TerminalRuntime()
    guard style.apply(to: runtime) else { throw TerminalRenderError.resource }
    let id = try runtime.replay(bytes, grid: grid, metrics: fonts.metrics)
    let renderer = try TerminalRenderer()
    return try renderer.image(runtime: runtime.raw, id: id, grid: grid, fonts: fonts)
  }
}
