import AppKit
import CAnyoneCore
import CoreText
import Metal

struct TerminalGrid: Equatable, Sendable {
  let cols: UInt16
  let rows: UInt16
}

struct CellMetrics: Equatable, Sendable {
  let width: Int
  let height: Int
  let baseline: Int  // from the bottom, in pixels

  init(advance: CGFloat, ascent: CGFloat, descent: CGFloat, leading: CGFloat, scale: CGFloat) {
    width = max(1, Int(ceil(advance * scale)))
    height = max(1, Int(ceil((ascent + descent + leading) * scale)))
    baseline = height - Int(ceil((ascent + leading / 2) * scale))
  }

  func grid(pixelWidth: Int, pixelHeight: Int) -> TerminalGrid {
    TerminalGrid(
      cols: UInt16(clamping: max(1, min(pixelWidth, Int(UInt16.max)) / width)),
      rows: UInt16(clamping: max(1, min(pixelHeight, Int(UInt16.max)) / height)))
  }
}

struct TerminalFonts {
  private static let pointSize: CGFloat = 14
  private let fonts: [CTFont]
  private let textFallbacks: [CTFont]
  let scale: CGFloat
  let metrics: CellMetrics

  init(scale: CGFloat) {
    self.scale = scale
    let regular = NSFont.monospacedSystemFont(ofSize: Self.pointSize, weight: .regular)
    let bold = NSFont.monospacedSystemFont(ofSize: Self.pointSize, weight: .bold)
    func italic(_ font: CTFont) -> CTFont {
      CTFontCreateCopyWithSymbolicTraits(font, 0, nil, .italicTrait, .italicTrait) ?? font
    }
    fonts = [regular, bold, italic(regular), italic(bold)]
    textFallbacks = [
      "Menlo", "STIX Two Math", "Apple Symbols", "Zapf Dingbats", "Hiragino Sans",
      "Arial Unicode MS",
    ].compactMap { NSFont(name: $0, size: Self.pointSize) }
    metrics = CellMetrics(
      advance: regular.advancement(forGlyph: regular.glyph(withName: "M")).width,
      ascent: CTFontGetAscent(regular), descent: CTFontGetDescent(regular),
      leading: CTFontGetLeading(regular), scale: scale)
  }

  func draw(_ text: String, flags: UInt16, in context: CGContext, pixelWidth: Int) -> Bool {
    let choice = Int(flags) & (Int(ANYONE_CELL_BOLD) | Int(ANYONE_CELL_ITALIC))
    let font = fonts[choice]
    let scalars = text.unicodeScalars
    let emojiPresentation =
      scalars.contains("\u{fe0f}")
      || (scalars.first?.properties.isEmojiPresentation == true && !scalars.contains("\u{fe0e}"))
    let fallback = CTFontCreateForString(
      font, text as CFString, CFRange(location: 0, length: text.utf16.count))

    // Preserve shaping of the entire cluster, including variation selectors and ZWJ.
    func shape(_ font: CTFont) -> CTLine {
      CTLineCreateWithAttributedString(
        NSAttributedString(
          string: text,
          attributes: [
            NSAttributedString.Key(kCTFontAttributeName as String): font,
            NSAttributedString.Key(kCTForegroundColorFromContextAttributeName as String): true,
          ]))
    }

    func monochromeLine(_ font: CTFont) -> CTLine? {
      guard !Self.isColorFont(font) else { return nil }
      let coverage = CTFontCopyCharacterSet(font)
      guard
        scalars.allSatisfy({
          $0.properties.isDefaultIgnorableCodePoint
            || CFCharacterSetIsLongCharacterMember(coverage, $0.value)
        })
      else { return nil }
      let line = shape(font)
      // CoreText can still substitute a different font during shaping.
      return Self.hasColorRun(line) ? nil : line
    }

    func textLine() -> CTLine? {
      if let line = monochromeLine(fallback) { return line }
      for candidate in textFallbacks {
        if let line = monochromeLine(candidate) { return line }
      }
      return nil
    }

    let line = (emojiPresentation ? nil : textLine()) ?? shape(fallback)
    let advance = CGFloat(CTLineGetTypographicBounds(line, nil, nil, nil)) * scale
    // Use the same baseline for all fonts. Center the advance in its
    // allotted cells and snap the baseline/origin to device pixels.
    context.scaleBy(x: scale, y: scale)
    context.setShouldSmoothFonts(false)
    context.setFillColor(red: 1, green: 1, blue: 1, alpha: 1)
    let x = ((CGFloat(pixelWidth) - advance) / 2).rounded() / scale
    context.textPosition = CGPoint(x: x, y: CGFloat(metrics.baseline) / scale)
    CTLineDraw(line, context)
    // If only a color font covers a text cluster, the shader uses its alpha
    // as a mask and takes the color from the cell's foreground.
    return emojiPresentation && Self.hasColorRun(line)
  }

  private static func isColorFont(_ font: CTFont) -> Bool {
    CTFontGetSymbolicTraits(font).contains(.traitColorGlyphs)
  }

  private static func hasColorRun(_ line: CTLine) -> Bool {
    let runs = CTLineGetGlyphRuns(line) as! [CTRun]
    return runs.contains { run in
      let attributes = CTRunGetAttributes(run) as NSDictionary
      guard let value = attributes[kCTFontAttributeName] else { return false }
      return isColorFont(value as! CTFont)
    }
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
  let slots: GlyphSlots
  let texture: any MTLTexture
  let colorFlags: any MTLBuffer
  private let colorSpace = CGColorSpace(name: CGColorSpace.sRGB)!
  private var bitmap: [UInt8]

  init(device: any MTLDevice, metrics: CellMetrics) throws {
    slots = GlyphSlots(columns: 2048 / metrics.width, rows: 2048 / metrics.height, metrics: metrics)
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
