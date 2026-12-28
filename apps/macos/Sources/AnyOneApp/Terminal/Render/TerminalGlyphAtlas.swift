import CAnyoneCore
import CoreGraphics
import Foundation
import Metal

struct TerminalGrid: Equatable, Sendable {
  let cols: UInt16
  let rows: UInt16
}

struct CellMetrics: Equatable, Sendable {
  static let insetPoints = SIMD2<Int>(8, 6)
  let pointSize: CGFloat
  let width: Int
  let height: Int
  let baseline: Int  // from the bottom, in pixels
  let inset: SIMD2<Int>  // each side, in pixels
  let stroke: Int
  let underlineY: Int  // top-aligned, from the top of a cell
  let strikeY: Int

  init(
    advance: CGFloat, pointSize: CGFloat, ascent: CGFloat, descent: CGFloat, leading: CGFloat,
    underlinePosition: CGFloat, underlineThickness: CGFloat, xHeight: CGFloat, scale: CGFloat
  ) {
    self.pointSize = pointSize
    width = max(1, Int(ceil(advance * scale)))
    let naturalHeight = Int(ceil((ascent + descent + leading) * scale))
    height = max(1, naturalHeight, Int((pointSize * 1.3 * scale).rounded()))
    let baselineY = Int(ceil((ascent + leading / 2) * scale)) + (height - naturalHeight) / 2
    baseline = height - baselineY
    inset = SIMD2(
      Int((CGFloat(Self.insetPoints.x) * scale).rounded()),
      Int((CGFloat(Self.insetPoints.y) * scale).rounded()))
    stroke = min(height, max(1, Int(ceil(max(1, underlineThickness) * scale))))
    let fontLine = Int(
      (CGFloat(baselineY) - underlinePosition * scale - CGFloat(stroke) / 2).rounded())
    let descenders = baselineY + Int(ceil(descent * scale))
    underlineY = min(height - stroke, max(fontLine, descenders))
    strikeY = max(
      0,
      min(
        height - stroke,
        Int((CGFloat(baselineY) - (xHeight / 2) * scale - CGFloat(stroke) / 2).rounded())))
  }

  func grid(pixelWidth: Int, pixelHeight: Int) -> TerminalGrid {
    TerminalGrid(
      cols: UInt16(clamping: max(1, min(pixelWidth - 2 * inset.x, Int(UInt16.max)) / width)),
      rows: UInt16(clamping: max(1, min(pixelHeight - 2 * inset.y, Int(UInt16.max)) / height)))
  }

  func surfaceSize(_ grid: TerminalGrid) -> SIMD2<Int> {
    SIMD2(Int(grid.cols) * width + 2 * inset.x, Int(grid.rows) * height + 2 * inset.y)
  }
}

struct GlyphSlots {
  let columns: Int
  let rows: Int
  let metrics: CellMetrics

  func region(slot: UInt32, wide: Bool) -> MTLRegion? {
    guard slot > 0, Int(slot) <= columns * rows else { return nil }
    let index = Int(slot) - 1
    let columnsUsed = wide ? 2 : 1
    let x = index % columns
    guard x + columnsUsed <= columns else { return nil }
    return MTLRegionMake2D(
      x * metrics.width, index / columns * metrics.height,
      columnsUsed * metrics.width, metrics.height)
  }
}

// Queue confined. The renderer waits for previous reads to complete before
// writing new regions or flags in the shared atlas.
final class TerminalGlyphAtlas {
  let edge: Int
  let slots: GlyphSlots
  let texture: any MTLTexture
  let colorFlags: any MTLBuffer
  private let colorSpace = CGColorSpace(name: CGColorSpace.sRGB)!
  private var bitmap: [UInt8]

  init(
    device: any MTLDevice, metrics: CellMetrics,
    edge: Int = TerminalRenderer.AtlasLimits.standard.initial
  ) throws {
    self.edge = edge
    slots = GlyphSlots(columns: edge / metrics.width, rows: edge / metrics.height, metrics: metrics)
    guard slots.columns >= 2, slots.rows >= 1 else { throw TerminalRenderError.resource }
    let descriptor = MTLTextureDescriptor.texture2DDescriptor(
      pixelFormat: .rgba8Unorm, width: slots.columns * metrics.width,
      height: slots.rows * metrics.height, mipmapped: false)
    descriptor.storageMode = .shared
    descriptor.usage = .shaderRead
    guard let texture = device.makeTexture(descriptor: descriptor),
      let flags = device.makeBuffer(
        length: slots.columns * slots.rows + 1, options: .storageModeShared)
    else { throw TerminalRenderError.resource }
    self.texture = texture
    colorFlags = flags
    bitmap = [UInt8](repeating: 0, count: 2 * metrics.width * metrics.height * 4)
  }

  func upload(_ glyph: AnyoneMissingGlyph, fonts: TerminalFonts) throws {
    let wide = Int(glyph.flags) & Int(ANYONE_CELL_WIDE) != 0
    guard let region = slots.region(slot: glyph.slot, wide: wide) else {
      throw TerminalRenderError.frame
    }
    let width = region.size.width
    let height = region.size.height
    let row = width * 4
    let text = String(
      decoding: UnsafeBufferPointer(start: glyph.text.ptr, count: glyph.text.len), as: UTF8.self)
    let colorful = try bitmap.withUnsafeMutableBufferPointer { pixels in
      memset(pixels.baseAddress!, 0, row * height)
      if let scalar = text.unicodeScalars.first, text.unicodeScalars.count == 1,
        TerminalSymbols.draw(scalar.value, width: width, height: height, into: pixels)
      {
        texture.replace(
          region: region, mipmapLevel: 0, withBytes: pixels.baseAddress!, bytesPerRow: row)
        return false
      }
      let rgba = CGImageAlphaInfo.premultipliedLast.rawValue | CGBitmapInfo.byteOrder32Big.rawValue
      guard
        let context = CGContext(
          data: pixels.baseAddress, width: width, height: height, bitsPerComponent: 8,
          bytesPerRow: row, space: colorSpace, bitmapInfo: rgba)
      else { throw TerminalRenderError.resource }
      let color = fonts.draw(text, flags: glyph.flags, in: context, pixelWidth: width)
      context.flush()
      texture.replace(
        region: region, mipmapLevel: 0, withBytes: pixels.baseAddress!, bytesPerRow: row)
      return color
    }
    let flags = colorFlags.contents().assumingMemoryBound(to: UInt8.self)
    flags[Int(glyph.slot)] = colorful ? 1 : 0
    if wide { flags[Int(glyph.slot) + 1] = flags[Int(glyph.slot)] }
  }
}
