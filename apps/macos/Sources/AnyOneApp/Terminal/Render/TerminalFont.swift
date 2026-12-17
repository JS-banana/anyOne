import CAnyoneCore
import CoreText
import Foundation
import os

struct TerminalFont: Equatable, Sendable {
  static let range = 9...32
  static let standard = TerminalFont(14)

  let points: Int
  let family: String?
  var value: CGFloat { CGFloat(points) }

  init(_ points: Int, family: String? = nil) {
    self.family = family
    self.points = min(Self.range.upperBound, max(Self.range.lowerBound, points))
  }

  enum Change: Equatable, Sendable {
    case larger, smaller, reset
  }

  func applying(_ change: Change) -> Self {
    switch change {
    case .larger: Self(points + 1, family: family)
    case .smaller: Self(points - 1, family: family)
    case .reset: Self(Self.standard.points, family: family)
    }
  }

  private static let key = "workspaceTerminalFontSize"
  private static let familyKey = "workspaceTerminalFontFamily"
  private static let writes = DispatchQueue(label: "anyone.terminal-font-size", qos: .utility)

  static func load(for instance: WorkspaceInstance) -> Self {
    guard instance == .standard else { return .standard }
    let saved = UserDefaults.standard.integer(forKey: key)
    let savedFamily = UserDefaults.standard.string(forKey: familyKey)
    let family = savedFamily.flatMap { TerminalFonts.installedFamily($0) }
    return Self(range.contains(saved) ? saved : standard.points, family: family)
  }

  func save(for instance: WorkspaceInstance) {
    guard instance == .standard else { return }
    Self.writes.async {
      UserDefaults.standard.set(family, forKey: Self.familyKey)
      if points == Self.standard.points {
        UserDefaults.standard.removeObject(forKey: Self.key)
      } else {
        UserDefaults.standard.set(points, forKey: Self.key)
      }
    }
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
