import CAnyoneCore
import CoreText
import Foundation
import Metal
import os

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

struct TerminalFonts: Sendable {
  let size: TerminalFont
  private let faces: FontFaces
  // Only this immutable CTFont travels with a presented cursor. A preedit
  // never needs to recreate fonts on main or retain the old glyph cascade.
  struct TextFace: @unchecked Sendable, Equatable {
    let regular: CTFont
  }
  var textFace: TextFace { TextFace(regular: faces.styled[0]) }
  // Core Text font objects are immutable and can be shared across threads.
  // Only the cascade cache is mutable, and all its accesses hold queryLock.
  private final class FontFaces: @unchecked Sendable {
    let styled: [CTFont]
    let textFallbacks: [CTFont]
    private let queryLock = NSLock()
    private var cascades: [CascadeKey: CTFont] = [:]

    private struct CascadeKey: Hashable {
      let style: Int
      let utf8: Data  // Core Text gets the exact sequence, not Swift String equality.
    }

    init(styled: [CTFont], textFallbacks: [CTFont]) {
      self.styled = styled
      self.textFallbacks = textFallbacks
    }

    func withFallback<T>(for text: String, style: Int, _ shape: (CTFont) -> T) -> T {
      // Only atlas misses take this lock. Serialize both explicit cascade
      // lookup and shaping (CTLine can select another fallback itself).
      queryLock.withLock {
        let key = text.utf8.count <= 128 ? CascadeKey(style: style, utf8: Data(text.utf8)) : nil
        if let key, let cached = cascades[key] { return shape(cached) }
        let font = CTFontCreateForString(
          styled[style], text as CFString, CFRange(location: 0, length: text.utf16.count))
        if let key {
          // Untrusted PTY text must not grow a process-wide cache indefinitely.
          if cascades.count == 4096 { cascades.removeAll(keepingCapacity: true) }
          cascades[key] = font
        }
        return shape(font)
      }
    }
  }

  let scale: CGFloat
  let metrics: CellMetrics

  private static func monospaced(
    _ type: CTFontUIFontType, size pointSize: CGFloat, fallback: String
  ) -> CTFont {
    if let ui = CTFontCreateUIFontForLanguage(type, pointSize, nil),
      let mono = CTFontCreateCopyWithSymbolicTraits(ui, 0, nil, .traitMonoSpace, .traitMonoSpace)
    {
      return mono
    }
    return CTFontCreateWithName(fallback as CFString, pointSize, nil)
  }

  // Core Text may synchronously contact fontd. Serialize creation and
  // retain just the current size, including its bounded fallback cache.
  private static let current = OSAllocatedUnfairLock<(TerminalFont, FontFaces)?>(
    initialState: nil)

  private static func faces(for size: TerminalFont) -> FontFaces {
    current.withLock { item in
      if let item, item.0 == size { return item.1 }
      let faces = makeFaces(size)
      item = (size, faces)
      return faces
    }
  }

  // Called only inside current.withLock, including from makeFaces.
  private static func installedFont(_ family: String, points: CGFloat) -> CTFont? {
    guard !family.isEmpty, family.utf8.count <= 256 else { return nil }
    let font = CTFontCreateWithName(family as CFString, points, nil)
    guard CTFontCopyFamilyName(font) as String == family,
      CTFontGetSymbolicTraits(font).contains(.traitMonoSpace),
      !isColorFont(font)
    else { return nil }
    return font
  }

  static func installedFamily(_ family: String) -> String? {
    current.withLock { _ in installedFont(family, points: 14) == nil ? nil : family }
  }

  // Called from the utility queue when the font picker is first shown.
  static func availableFamilies() -> [String] {
    // Release the lock between families so a visible terminal can reflow.
    let names = current.withLock { _ in
      CTFontManagerCopyAvailableFontFamilyNames() as? [String] ?? []
    }
    return names.compactMap { installedFamily($0) }
  }

  private static func makeFaces(_ size: TerminalFont) -> FontFaces {
    let pointSize = size.value
    let custom = size.family.flatMap { installedFont($0, points: pointSize) }
    let regular = custom ?? monospaced(.system, size: pointSize, fallback: "Menlo-Regular")
    let bold: CTFont
    if let custom {
      bold = CTFontCreateCopyWithSymbolicTraits(custom, 0, nil, .boldTrait, .boldTrait) ?? custom
    } else {
      bold = monospaced(.emphasizedSystem, size: pointSize, fallback: "Menlo-Bold")
    }
    func italic(_ font: CTFont) -> CTFont {
      CTFontCreateCopyWithSymbolicTraits(font, 0, nil, .italicTrait, .italicTrait) ?? font
    }
    let textFallbacks = [
      "Menlo", "STIX Two Math", "Apple Symbols", "Zapf Dingbats", "Hiragino Sans",
      "Arial Unicode MS",
    ].compactMap { name in
      let font = CTFontCreateWithName(name as CFString, pointSize, nil)
      // CTFontCreateWithName substitutes a system font for missing names.
      return CTFontCopyFamilyName(font) as String == name ? font : nil
    }
    return FontFaces(
      styled: [regular, bold, italic(regular), italic(bold)], textFallbacks: textFallbacks)
  }

  init(scale: CGFloat, size: TerminalFont = .standard) {
    self.scale = scale
    self.size = size
    faces = Self.faces(for: size)
    let regular = faces.styled[0]
    var character: UniChar = 0x4d  // M
    var glyph: CGGlyph = 0
    _ = CTFontGetGlyphsForCharacters(regular, &character, &glyph, 1)
    let advance = CTFontGetAdvancesForGlyphs(regular, .horizontal, &glyph, nil, 1)
    metrics = CellMetrics(
      advance: advance, pointSize: size.value,
      ascent: CTFontGetAscent(regular), descent: CTFontGetDescent(regular),
      leading: CTFontGetLeading(regular), underlinePosition: CTFontGetUnderlinePosition(regular),
      underlineThickness: CTFontGetUnderlineThickness(regular), xHeight: CTFontGetXHeight(regular),
      scale: scale)
  }

  func draw(_ text: String, flags: UInt16, in context: CGContext, pixelWidth: Int) -> Bool {
    let choice = Int(flags) & (Int(ANYONE_CELL_BOLD) | Int(ANYONE_CELL_ITALIC))
    let font = faces.styled[choice]
    let scalars = text.unicodeScalars
    let emojiPresentation =
      scalars.contains("\u{fe0f}")
      || (scalars.first?.properties.isEmojiPresentation == true && !scalars.contains("\u{fe0e}"))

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

    let line = faces.withFallback(for: text, style: choice) { fallback in
      if !emojiPresentation {
        if let line = monochromeLine(fallback) { return line }
        for candidate in faces.textFallbacks {
          if let line = monochromeLine(candidate) { return line }
        }
      }
      return shape(fallback)
    }
    // CTLine stays on its creating worker; metrics and drawing need no lock.
    let runs = CTLineGetGlyphRuns(line) as! [CTRun]
    let usedFonts = runs.compactMap(Self.runFont)
    let width = CGFloat(pixelWidth)
    let height = CGFloat(metrics.height)
    let advance = CGFloat(CTLineGetTypographicBounds(line, nil, nil, nil)) * scale
    // Snap ordinary glyphs to the shared baseline. Only move a fallback
    // glyph if its ink would hit the slot boundary at that baseline.
    var origin = CGPoint(x: ((width - advance) / 2).rounded(), y: CGFloat(metrics.baseline))
    var drawScale = scale
    if emojiPresentation || usedFonts.contains(where: { !CFEqual($0, font) }) {
      let ink = CTLineGetImageBounds(line, context)
      let available = CGRect(x: 1, y: 1, width: max(1, width - 2), height: max(1, height - 2))
      let placed = CGRect(
        x: origin.x + ink.minX * scale, y: origin.y + ink.minY * scale,
        width: ink.width * scale, height: ink.height * scale)
      if !ink.isEmpty && !available.contains(placed) {
        drawScale = min(scale, available.width / ink.width, available.height / ink.height)
        if drawScale < scale || emojiPresentation {
          origin = CGPoint(
            x: available.midX - ink.midX * drawScale, y: available.midY - ink.midY * drawScale)
        } else {
          origin.x += max(0, available.minX - placed.minX) + min(0, available.maxX - placed.maxX)
          origin.y += max(0, available.minY - placed.minY) + min(0, available.maxY - placed.maxY)
        }
      }
    }
    context.scaleBy(x: drawScale, y: drawScale)
    context.setShouldSmoothFonts(false)
    context.setFillColor(red: 1, green: 1, blue: 1, alpha: 1)
    context.textPosition = CGPoint(x: origin.x / drawScale, y: origin.y / drawScale)
    CTLineDraw(line, context)
    // If only a color font covers a text cluster, the shader uses its alpha
    // as a mask and takes the color from the cell's foreground.
    return emojiPresentation && usedFonts.contains(where: Self.isColorFont)
  }

  private static func isColorFont(_ font: CTFont) -> Bool {
    CTFontGetSymbolicTraits(font).contains(.traitColorGlyphs)
  }

  private static func hasColorRun(_ line: CTLine) -> Bool {
    let runs = CTLineGetGlyphRuns(line) as! [CTRun]
    return runs.contains { run in runFont(run).map(isColorFont) ?? false }
  }

  private static func runFont(_ run: CTRun) -> CTFont? {
    let attributes = CTRunGetAttributes(run) as NSDictionary
    guard let value = attributes[kCTFontAttributeName] else { return nil }
    return (value as! CTFont)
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

  init(device: any MTLDevice, metrics: CellMetrics, edge: Int = 2048) throws {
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
