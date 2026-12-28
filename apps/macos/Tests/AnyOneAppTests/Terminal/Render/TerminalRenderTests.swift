import CAnyoneCore
import CoreGraphics
import Foundation
import ImageIO
import Metal
import Testing

@testable import AnyOneApp

struct TerminalRenderTests {
  @Test func sixteenConcurrentFontInitializationsFinishWithinTenSeconds() async {
    let workers = 16
    let finished = await withCheckedContinuation { continuation in
      DispatchQueue.global(qos: .utility).async {
        let deadline = DispatchTime.now() + .seconds(10)
        let ready = DispatchSemaphore(value: 0)
        let start = DispatchGroup()
        let done = DispatchGroup()
        start.enter()
        for i in 0..<workers {
          done.enter()
          Thread.detachNewThread {
            ready.signal()
            start.wait()
            // The first font picker and preference lookup can race a live reflow.
            if i == 0 { _ = TerminalFonts.availableFamilies() }
            if i == 1 { _ = TerminalFonts.installedFamily("Menlo") }
            _ = TerminalFonts(scale: i.isMultiple(of: 2) ? 1 : 2)
            done.leave()
          }
        }
        var allReady = true
        for _ in 0..<workers {
          if ready.wait(timeout: deadline) == .timedOut {
            allReady = false
            break
          }
        }
        start.leave()
        continuation.resume(returning: allReady && done.wait(timeout: deadline) == .success)
      }
    }
    // A synchronous fontd call cannot be cancelled. If it hangs, other tests
    // can also be waiting for the same cache, so fail the test host promptly.
    guard finished else { fatalError("16 concurrent font initializations exceeded 10 seconds") }
  }

  @Test func fixturePNGRecordsItsRenderingConditions() throws {
    let directory = URL(filePath: "/tmp", directoryHint: .isDirectory)
      .appending(path: "ao-fixture-\(UUID().uuidString)")
    try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: false)
    defer { try? FileManager.default.removeItem(at: directory) }
    let input = directory.appending(path: "bytes")
    try Data("abc\r\n".utf8).write(to: input)
    let output = directory.appending(path: "out.png")
    try TerminalFixture(
      source: input, output: output, grid: TerminalGrid(cols: 12, rows: 3), scale: 2,
      fontSize: TerminalFont(15), style: TerminalStyle(palette: .paper, increasedContrast: true)
    ).render()
    let source = try #require(CGImageSourceCreateWithURL(output as CFURL, nil))
    let properties = try #require(
      CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any])
    let png = try #require(properties[kCGImagePropertyPNGDictionary] as? [CFString: Any])
    let description = try #require(png[kCGImagePropertyPNGDescription] as? String)
    let fields = try #require(
      try JSONSerialization.jsonObject(with: Data(description.utf8)) as? [String: Any])
    // SHA-256 of "abc\r\n".
    #expect(
      fields["input_sha256"] as? String
        == "552bab6864c7a7b69a502ed1854b9245c0e1a30f008aaa0b281da62585fdb025")
    #expect(fields["input_bytes"] as? Int == 5)
    #expect(fields["cols"] as? Int == 12 && fields["rows"] as? Int == 3)
    #expect(fields["scale"] as? Double == 2 && fields["font_points"] as? Int == 15)
    #expect((fields["font"] as? String)?.isEmpty == false)
    #expect(fields["palette"] as? String == "paper")
    #expect(fields["increased_contrast"] as? Bool == true)
  }

  @Test func convertsPointMetricsAndGridToWholePixels() {
    let metrics = CellMetrics(
      advance: 8.1, pointSize: 14, ascent: 10.5, descent: 2.2, leading: 1,
      underlinePosition: -1.5, underlineThickness: 0.7, xHeight: 7, scale: 2)
    #expect(metrics.width == 17)
    #expect(metrics.height == 36)
    #expect(metrics.baseline == 10)
    #expect(metrics.inset == SIMD2(16, 12))
    #expect(metrics.stroke == 2)
    #expect(metrics.underlineY == 31 && metrics.strikeY == 18)
    let grid = TerminalGrid(cols: 10, rows: 3)
    let size = metrics.surfaceSize(grid)
    #expect(size == SIMD2(202, 132))
    #expect(metrics.grid(pixelWidth: size.x + 16, pixelHeight: size.y + 35) == grid)
    #expect(metrics.grid(pixelWidth: 16, pixelHeight: 27) == TerminalGrid(cols: 1, rows: 1))
    #expect(MemoryLayout<AnyoneRenderCell>.stride == 16)
  }

  @Test func slotsAreOneBasedAndWideGlyphsStayInTheirRow() throws {
    let metrics = CellMetrics(
      advance: 9, pointSize: 14, ascent: 12, descent: 3, leading: 1,
      underlinePosition: -1.5, underlineThickness: 0.7, xHeight: 7, scale: 2)
    let slots = GlyphSlots(columns: 4, rows: 2, metrics: metrics)
    let first = try #require(slots.region(slot: 1, wide: false))
    #expect(first.origin.x == 0 && first.origin.y == 0)
    let wide = try #require(slots.region(slot: 7, wide: true))
    #expect(wide.origin.x == 36 && wide.origin.y == 36)
    #expect(wide.size.width == 36 && wide.size.height == 36)
    #expect(slots.region(slot: 4, wide: true) == nil)
    #expect(slots.region(slot: 0, wide: false) == nil)
    #expect(slots.region(slot: 9, wide: false) == nil)
  }

  @Test func boxGlyphHorizontalEdgesAndSolidBlockHaveNoGaps() {
    let w = 18
    let h = 33
    var pixels = [UInt8](repeating: 0, count: w * h * 4)
    let line = pixels.withUnsafeMutableBufferPointer {
      TerminalSymbols.draw(0x2500, width: w, height: h, into: $0)
    }
    #expect(line)
    let covered = (0..<h).filter { pixels[$0 * w * 4 + 3] == 255 }
    #expect(!covered.isEmpty && covered.count < h)
    for y in 0..<h {
      let expected: UInt8 = covered.contains(y) ? 255 : 0
      #expect((0..<w).allSatisfy { pixels[(y * w + $0) * 4 + 3] == expected })
    }
    let block = pixels.withUnsafeMutableBufferPointer {
      TerminalSymbols.draw(0x2588, width: w, height: h, into: $0)
    }
    #expect(block && pixels.allSatisfy { $0 == 255 })
  }

  @Test func roundedBoxArmsMatchStraightLinesAndSlantsAreAntialiased() {
    let w = 18
    let h = 36
    func alpha(_ c: UInt32) -> [UInt8] {
      var pixels = [UInt8](repeating: 0, count: w * h * 4)
      #expect(
        pixels.withUnsafeMutableBufferPointer {
          TerminalSymbols.draw(c, width: w, height: h, into: $0)
        })
      return (0..<(w * h)).map { pixels[$0 * 4 + 3] }
    }
    let rounded = alpha(0x256d)
    let horizontal = alpha(0x2500)
    let vertical = alpha(0x2502)
    #expect((0..<h).map { rounded[$0 * w + w - 1] } == (0..<h).map { horizontal[$0 * w] })
    #expect(Array(rounded.suffix(w)) == Array(vertical.prefix(w)))
    for pixels in [
      rounded, alpha(0x2571), alpha(0x2572), alpha(0x2573),
      alpha(0xe0b0), alpha(0xe0b1), alpha(0xe0b2), alpha(0xe0b3),
    ] {
      #expect(pixels.contains { $0 != 0 && $0 != 255 })
    }
  }

  @Test func doubleCrossLeavesClearPassagesAtTheJunction() {
    let w = 18
    let h = 36
    var pixels = [UInt8](repeating: 0, count: w * h * 4)
    #expect(
      pixels.withUnsafeMutableBufferPointer {
        TerminalSymbols.draw(0x256c, width: w, height: h, into: $0)
      })
    func ink(_ x: Int, _ y: Int) -> Bool { pixels[(y * w + x) * 4 + 3] == 255 }
    #expect(ink(7, 16) && ink(10, 16) && ink(7, 19) && ink(10, 19))
    #expect((0..<w).allSatisfy { !ink($0, 17) && !ink($0, 18) })
    #expect((0..<h).allSatisfy { !ink(8, $0) && !ink(9, $0) })
    #expect(ink(0, 16) && ink(w - 1, 19) && ink(7, 0) && ink(10, h - 1))
  }

  @Test func unchangedGridOnlyPresentsForAChangedCursorPhase() async throws {
    try await Task.detached {
      let fonts = TerminalFonts(scale: 1)
      let grid = TerminalGrid(cols: 4, rows: 2)
      let runtime = try TerminalRuntime()
      let id = try runtime.replay(Data("\u{1b}[1 qA\r".utf8), grid: grid, metrics: fonts.metrics)
      let renderer = try TerminalRenderer()
      try renderer.configure(runtime: runtime.raw, fonts: fonts)
      let size = fonts.metrics.surfaceSize(grid)
      let descriptor = MTLTextureDescriptor.texture2DDescriptor(
        pixelFormat: TerminalRenderer.pixelFormat, width: size.x, height: size.y, mipmapped: false)
      descriptor.usage = .renderTarget
      let texture = try #require(renderer.device.makeTexture(descriptor: descriptor))
      func frame(_ focused: Bool, _ phase: Bool) throws -> TerminalRenderer.Outcome {
        try renderer.draw(
          runtime: runtime.raw, id: id, grid: grid, fonts: fonts, focused: focused,
          blinkPhase: phase
        ) {
          TerminalRenderer.Surface(texture: texture)
        }
      }
      guard case .submitted = try frame(true, true),
        case .idle(blinking: true) = try frame(true, true),
        case .submitted = try frame(true, false), case .submitted = try frame(false, false),
        case .idle(blinking: false) = try frame(false, false)
      else {
        Issue.record("Expected idle frames between cursor composition changes")
        return
      }
    }.value
  }

  @Test func preeditSuppressesTheBlockCursorAndUsesItsCellBackground() async throws {
    try await Task.detached {
      let fonts = TerminalFonts(scale: 2)
      let grid = TerminalGrid(cols: 4, rows: 2)
      let runtime = try TerminalRuntime()
      let bytes = Data("\u{1b}[2;1H\u{1b}[48;2;34;50;68m  \u{1b}[0m\u{1b}[2;2H\u{1b}[2 q".utf8)
      let id = try runtime.replay(bytes, grid: grid, metrics: fonts.metrics)
      let renderer = try TerminalRenderer()
      let normal = try renderer.image(runtime: runtime.raw, id: id, grid: grid, fonts: fonts)
      let hidden = try renderer.image(
        runtime: runtime.raw, id: id, grid: grid, fonts: fonts, suppressCursor: true)
      let m = fonts.metrics
      let x = m.inset.x + m.width
      let y = m.inset.y + m.height
      let a = try #require(normal.dataProvider?.data) as Data
      let b = try #require(hidden.dataProvider?.data) as Data
      for row in y..<(y + m.height) {
        for col in x..<(x + m.width) {
          let i = row * normal.bytesPerRow + col * 4
          #expect(Array(b[i..<(i + 4)]) == [68, 50, 34, 255])
          #expect(a[i..<(i + 4)] != b[i..<(i + 4)])
        }
      }

      let descriptor = MTLTextureDescriptor.texture2DDescriptor(
        pixelFormat: TerminalRenderer.pixelFormat, width: normal.width, height: normal.height,
        mipmapped: false)
      descriptor.usage = .renderTarget
      let texture = try #require(renderer.device.makeTexture(descriptor: descriptor))
      let result = try renderer.draw(
        runtime: runtime.raw, id: id, grid: grid, fonts: fonts,
        focused: true, blinkPhase: false, suppressCursor: true, force: true
      ) {
        TerminalRenderer.Surface(texture: texture)
      }
      guard case .submitted(let cursor) = result else {
        Issue.record("Missing cursor geometry on the composed frame")
        return
      }
      #expect(cursor.background == 0xff44_3222)
      guard
        case .idle(blinking: false) = try renderer.draw(
          runtime: runtime.raw, id: id,
          grid: grid, fonts: fonts, focused: true, blinkPhase: true, suppressCursor: true,
          surface: { nil })
      else {
        Issue.record("The cursor must not blink during composition")
        return
      }
    }.value
  }

  @Test func fontChangesReplaceTheAtlasEvenAtTheSameDisplayScale() async throws {
    try await Task.detached {
      let runtime = try TerminalRuntime()
      let renderer = try TerminalRenderer()
      var prior: UInt64 = 0
      for points in [14, 9, 18, 32, 14] {
        let size = TerminalFont(points)
        let fonts = TerminalFonts(scale: 2, size: size)
        let grid = TerminalGrid(cols: 30, rows: 3)
        let surface = fonts.metrics.surfaceSize(grid)
        let id = try runtime.replay(
          Data("A 字符 🌱 👩🏽‍💻\r\n\u{1B}[1;3mBold 中文\u{1B}[0m".utf8), grid: grid, metrics: fonts.metrics)
        let image = try renderer.image(runtime: runtime.raw, id: id, grid: grid, fonts: fonts)
        #expect(image.width == surface.x && image.height == surface.y)
        #expect(renderer.generation > prior)
        prior = renderer.generation
        try renderer.configure(runtime: runtime.raw, fonts: fonts)
        #expect(renderer.generation == prior)
      }
    }.value
  }

  @Test(.enabled(if: ProcessInfo.processInfo.environment["ANYONE_BENCH_ZOOM"] == "1"))
  func zoomFootprintAfterRepeatedAtlasReplacement() async throws {
    try await Task.detached {
      let runtime = try TerminalRuntime()
      let renderer = try TerminalRenderer()
      let bytes = Data(String(repeating: "Latin · 中英混排 · café · 👩🏽‍💻 ☀️\r\n", count: 16).utf8)
      func memory() throws -> (UInt64, Int) {
        var usage = rusage_info_v4()
        let status = withUnsafeMutablePointer(to: &usage) { pointer in
          pointer.withMemoryRebound(to: rusage_info_t?.self, capacity: 1) {
            proc_pid_rusage(getpid(), RUSAGE_INFO_V4, $0)
          }
        }
        try #require(status == 0)
        return (usage.ri_phys_footprint, renderer.device.currentAllocatedSize)
      }
      func step(_ size: Int) throws {
        try autoreleasepool {
          let fonts = TerminalFonts(scale: 2, size: TerminalFont(size))
          let grid = fonts.metrics.grid(pixelWidth: 1800, pixelHeight: 1050)
          let id = try runtime.replay(bytes, grid: grid, metrics: fonts.metrics)
          defer { _ = anyone_session_close(runtime.raw, id) }
          _ = try renderer.image(runtime: runtime.raw, id: id, grid: grid, fonts: fonts)
        }
      }
      let cycle = [9, 13, 18, 24, 32, 22, 17, 14]
      for size in cycle { try step(size) }
      let initial = try memory()
      print("zoom warm, footprint \(initial.0), Metal \(initial.1) B")
      var largest = initial.0
      for i in 1...12 {
        for size in cycle {
          try step(size)
          largest = max(largest, try memory().0)
        }
        if i.isMultiple(of: 4) {
          let current = try memory()
          print("zoom \(i * cycle.count), footprint \(current.0), Metal \(current.1) B")
        }
      }
      try await Task.sleep(for: .milliseconds(250))
      let final = try memory()
      print("zoom settled, footprint \(final.0), Metal \(final.1) B, max sample \(largest) B")
      #expect(final.1 <= initial.1 + 2 * 1024 * 1024)
    }.value
  }

  @Test func fontFamilyAndScaleAreIndependentAtlasKeys() async throws {
    try await Task.detached {
      let faces = TerminalFonts.availableFamilies()
      let family = try #require(faces.first { $0 == "Menlo" } ?? faces.first)
      #expect(TerminalFonts.installedFamily("not-an-installed-face-984789") == nil)
      #expect(TerminalFonts.installedFamily("Helvetica") == nil)
      let chosen = TerminalFont(14, family: family)
      #expect(chosen.applying(.larger).applying(.reset) == chosen)
      let runtime = try TerminalRuntime()
      let renderer = try TerminalRenderer()
      let defaults = TerminalFonts(scale: 2)
      let custom = TerminalFonts(scale: 2, size: chosen)
      try renderer.configure(runtime: runtime.raw, fonts: defaults)
      let before = renderer.generation
      try renderer.configure(runtime: runtime.raw, fonts: custom)
      #expect(renderer.generation > before)
      let after = renderer.generation
      try renderer.configure(runtime: runtime.raw, fonts: custom)
      #expect(renderer.generation == after)
    }.value
  }

  private static let fixture = [
    "--render-fixture", "a", "--cols", "80", "--rows", "24", "--out", "b",
  ]
  private static let snapshot = ["--snapshot-ui", "--out", "b"]

  @Test(arguments: SnapshotAppearance.allCases)
  func appearanceModesSelectMatchingTerminalColors(mode: SnapshotAppearance) throws {
    let args = ["--appearance", mode.rawValue]
    guard case .fixture(let sample) = try LaunchOptions(Self.fixture + args).mode,
      case .snapshot(let window) = try LaunchOptions(Self.snapshot + args + ["--size", "900x600"])
        .mode
    else {
      Issue.record("Expected two offscreen fixtures")
      return
    }
    #expect(sample.style == mode.terminal && window.appearance == mode)
    #expect(sample.style.colors.background != sample.style.colors.foreground)
  }

  @Test(
    arguments: [Self.fixture, Self.snapshot],
    [
      ["--appearance"], ["--appearance", "blue"],
      ["--appearance", "light", "--appearance", "dark"],
    ])
  func offscreenCommandsRejectMalformedAppearance(base: [String], invalid: [String]) {
    #expect(throws: LaunchOptions.InvalidArguments.self) { try LaunchOptions(base + invalid) }
  }

  @Test func isolatedAppearancePreferencesRespectTheTerminalOverride() {
    var settings = AppearancePreferences(mode: .system)
    settings.darkPalette = .ocean
    #expect(settings.style(dark: false, contrast: false).palette == .paper)
    #expect(settings.style(dark: true, contrast: false).palette == .ocean)
    settings.terminal = .dark
    #expect(settings.style(dark: false, contrast: true).palette == .ocean)
    settings.save(for: .isolated(4))
    #expect(AppearancePreferences.load(for: .isolated(4)) == AppearancePreferences())
  }

  private let fixtureArguments = [
    "--render-fixture", "a", "--cols", "40", "--rows", "10", "--out", "b",
  ]

  @Test(arguments: [["--font-size", "19", "--scale", "1"], ["--scale", "1", "--font-size", "19"]])
  func offscreenFontSizeValidationIsIndependentOfScreenScale(args: [String]) throws {
    guard case .fixture(let spec) = try LaunchOptions(fixtureArguments + args).mode else {
      Issue.record("fixture expected")
      return
    }
    #expect(spec.fontSize.points == 19 && spec.scale == 1)
  }

  @Test(arguments: [
    ["--font-size", "0"], ["--font-size", "33"], ["--font-size", "12.5"],
    ["--scale", "1", "--scale", "1"], ["--font-size", "9", "--font-size", "11"],
  ])
  func invalidOffscreenFontSizeOrScaleIsRejected(args: [String]) {
    #expect(throws: LaunchOptions.InvalidArguments.self) {
      try LaunchOptions(fixtureArguments + args)
    }
  }

  @Test func glyphAtlasDistinguishesTextAndEmojiPresentation() async throws {
    try await Task.detached {
      let device = try #require(MTLCreateSystemDefaultDevice())
      let fonts = TerminalFonts(scale: 2)
      let atlas = try TerminalGlyphAtlas(device: device, metrics: fonts.metrics)
      let flags = atlas.colorFlags.contents().assumingMemoryBound(to: UInt8.self)
      let cases: [(String, UInt8)] = [("⏺", 0), ("✔", 0), ("⚠", 0), ("⚡︎", 0), ("⚡", 1), ("⚙️", 1)]
      for (i, (text, expected)) in cases.enumerated() {
        let slot = i * 2 + 1
        try Array(text.utf8).withUnsafeBufferPointer { bytes in
          try atlas.upload(
            AnyoneMissingGlyph(
              slot: UInt32(slot), flags: UInt16(ANYONE_CELL_WIDE),
              text: AnyoneText(ptr: bytes.baseAddress, len: bytes.count)),
            fonts: fonts)
        }
        #expect(flags[slot] == expected, "Unexpected color flag for \(text.debugDescription)")
        #expect(flags[slot + 1] == expected)
      }
    }.value
  }

  @Test func lightPaletteKeepsWhiteANSITextLegibleAndExplicitRGBIntact() async throws {
    try await Task.detached {
      let bytes = Data("\u{1b}[?25l\u{1b}[37m█\u{1b}[97m█\u{1b}[38;2;234;235;236m█".utf8)
      let image = try TerminalFixture.image(
        bytes, grid: TerminalGrid(cols: 4, rows: 1), scale: 2, style: .init(palette: .paper))
      let data = try #require(image.dataProvider?.data) as Data
      let m = TerminalFonts(scale: 2).metrics
      func center(_ cell: Int) -> [UInt8] {
        let x = m.inset.x + cell * m.width + m.width / 2
        let offset = (m.inset.y + m.height / 2) * image.bytesPerRow + x * 4
        return [data[offset + 2], data[offset + 1], data[offset]]
      }
      func luminance(_ rgb: [UInt8]) -> Double {
        let channels = rgb.map { value -> Double in
          let c = Double(value) / 255
          return c <= 0.04045 ? c / 12.92 : pow((c + 0.055) / 1.055, 2.4)
        }
        return 0.2126 * channels[0] + 0.7152 * channels[1] + 0.0722 * channels[2]
      }
      #expect(center(2) == [234, 235, 236])
      let background = luminance(center(3))
      for col in [0, 1] {
        let ratio = (background + 0.05) / (luminance(center(col)) + 0.05)
        #expect(ratio >= 4.5)
      }
    }.value
  }

  @Test func recordSymbolUsesSGRGreen() async throws {
    try await Task.detached {
      let bytes = Data("\u{1b}]4;2;#12e26b\u{7}\u{1b}[?25l\u{1b}[32m⏺ ok".utf8)
      let image = try TerminalFixture.image(bytes, grid: TerminalGrid(cols: 8, rows: 2), scale: 2)
      let data = try #require(image.dataProvider?.data) as Data
      let metrics = TerminalFonts(scale: 2).metrics
      var green = 0
      var white = 0
      for y in metrics.inset.y..<(metrics.inset.y + metrics.height) {
        for x in metrics.inset.x..<(metrics.inset.x + metrics.width) {
          let i = y * image.bytesPerRow + x * 4
          let (b, g, r) = (data[i], data[i + 1], data[i + 2])
          if (r, g, b) == (18, 226, 107) { green += 1 }
          if min(r, g, b) > 200 { white += 1 }
        }
      }
      #expect(green > 0)
      #expect(white == 0)
    }.value
  }

  @Test func warmedRetinaCJKSessionSwitchesKeepTheSharedAtlas() async throws {
    try await Task.detached {
      let runtime = try TerminalRuntime()
      let renderer = try TerminalRenderer()
      let fonts = TerminalFonts(scale: 2)
      let grid = TerminalGrid(cols: 100, rows: 20)
      let sessions = try [0x4E00, 0x6000].map { start in
        let text = String(
          (start..<(start + 512)).compactMap { UnicodeScalar($0).map(Character.init) })
        return try runtime.replay(Data((text + "🧭").utf8), grid: grid, metrics: fonts.metrics)
      }
      func switchPair() throws {
        for id in sessions {
          try autoreleasepool {
            _ = try renderer.image(runtime: runtime.raw, id: id, grid: grid, fonts: fonts)
          }
        }
      }
      try switchPair()
      try switchPair()
      let warm = renderer.generation
      try switchPair()
      #expect(renderer.generation == warm)
    }.value
  }

  @Test func atlasFullResetsThenGrowsWhenTheFrameNeedsIt() async throws {
    try await Task.detached {
      let runtime = try TerminalRuntime()
      let fonts = TerminalFonts(scale: 1)
      let grid = TerminalGrid(cols: 16, rows: 2)
      let edge = 36
      #expect((edge / fonts.metrics.width) * (edge / fonts.metrics.height) == 8)
      func render(_ renderer: TerminalRenderer, _ text: String) throws {
        let id = try runtime.replay(Data(text.utf8), grid: grid, metrics: fonts.metrics)
        let image = try renderer.image(runtime: runtime.raw, id: id, grid: grid, fonts: fonts)
        #expect(image.width == fonts.metrics.surfaceSize(grid).x)
        #expect(anyone_session_close(runtime.raw, id) == UInt32(AnyoneOk.rawValue))
      }
      // First repack eight different glyphs without being allowed to grow.
      let limits = TerminalRenderer.AtlasLimits(initial: edge, maximum: edge)
      let fixed = try TerminalRenderer(atlasLimits: limits)
      try render(fixed, "ABCDEFGH")
      try render(fixed, "IJKLMNOP")
      // Twelve distinct glyphs cannot fit even after resetting the first atlas.
      let growable = try TerminalRenderer(atlasLimits: .init(initial: edge, maximum: 2 * edge))
      try render(growable, "ABCDEFGHIJKL")
    }.value
  }

  @Test func offscreenReplayPollsATrailingSynchronizedHold() async throws {
    try await Task.detached {
      let metrics = TerminalFonts(scale: 2).metrics
      let bytes = Data("\u{1b}[?25l\u{1b}[?2026h█".utf8)
      let image = try TerminalFixture.image(bytes, grid: TerminalGrid(cols: 2, rows: 1), scale: 2)
      let data = try #require(image.dataProvider?.data) as Data
      let i = metrics.inset.y * image.bytesPerRow + metrics.inset.x * 4
      #expect(data[i..<(i + 4)] != data[0..<4])
    }.value
  }

  @Test func fallbackGlyphsLeaveTheirSlotEdgesClear() async throws {
    try await Task.detached {
      let device = try #require(MTLCreateSystemDefaultDevice())
      let fonts = TerminalFonts(scale: 2)
      let atlas = try TerminalGlyphAtlas(device: device, metrics: fonts.metrics)
      for (text, wide) in [("⚠", false), ("🧑🏽‍🚀", true)] {
        let region = try #require(atlas.slots.region(slot: 1, wide: wide))
        try Array(text.utf8).withUnsafeBufferPointer { bytes in
          try atlas.upload(
            AnyoneMissingGlyph(
              slot: 1, flags: wide ? UInt16(ANYONE_CELL_WIDE) : 0,
              text: AnyoneText(ptr: bytes.baseAddress, len: bytes.count)), fonts: fonts)
        }
        let (w, h) = (region.size.width, region.size.height)
        var pixels = [UInt8](repeating: 0, count: w * h * 4)
        pixels.withUnsafeMutableBytes {
          atlas.texture.getBytes($0.baseAddress!, bytesPerRow: w * 4, from: region, mipmapLevel: 0)
        }
        var ink = 0
        var edge = 0
        for y in 0..<h {
          for x in 0..<w where pixels[(y * w + x) * 4 + 3] > 0 {
            ink += 1
            if x == 0 || x == w - 1 || y == 0 || y == h - 1 { edge += 1 }
          }
        }
        #expect(ink > 0, "Missing glyph: \(text)")
        #expect(edge == 0, "Clipped glyph: \(text)")
      }
    }.value
  }

  @Test func unscaledFallbackKeepsItsBaselineNearTheSlotEdge() throws {
    let fonts = TerminalFonts(scale: 2)
    let height = fonts.metrics.height
    func ink(_ width: Int) throws -> [(Int, Int, UInt8)] {
      var pixels = [UInt8](repeating: 0, count: width * height * 4)
      try pixels.withUnsafeMutableBytes { bytes in
        let context = try #require(
          CGContext(
            data: bytes.baseAddress, width: width, height: height, bitsPerComponent: 8,
            bytesPerRow: width * 4, space: CGColorSpaceCreateDeviceRGB(),
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
              | CGBitmapInfo.byteOrder32Big.rawValue))
        _ = fonts.draw("✖", flags: 0, in: context, pixelWidth: width)
        context.flush()
      }
      return (0..<height).flatMap { y in
        (0..<width).compactMap { x in
          let alpha = pixels[(y * width + x) * 4 + 3]
          return alpha == 0 ? nil : (x, y, alpha)
        }
      }
    }
    let reference = try ink(2 * fonts.metrics.width)
    let edge = try ink(17)
    let referenceLeft = try #require(reference.map(\.0).min())
    let edgeLeft = try #require(edge.map(\.0).min())
    #expect(edgeLeft <= 1)
    let referenceShape = reference.map { "\($0.0 - referenceLeft),\($0.1),\($0.2)" }
    let edgeShape = edge.map { "\($0.0 - edgeLeft),\($0.1),\($0.2)" }
    #expect(edgeShape == referenceShape)
  }

  @Test func underlinesPreserveDescendersAndUseFontStroke() async throws {
    try await Task.detached {
      let fonts = TerminalFonts(scale: 2)
      let m = fonts.metrics
      let bytes = Data(
        "\u{1b}[?25lgpy \r\n\u{1b}[4mgpy \r\n\u{1b}[4:2mgpy \r\n\u{1b}[4:3mgpy ".utf8)
      let image = try TerminalFixture.image(bytes, grid: TerminalGrid(cols: 4, rows: 4), scale: 2)
      let data = try #require(image.dataProvider?.data) as Data
      func offset(x: Int, y: Int, row: Int) -> Int {
        (m.inset.y + row * m.height + y) * image.bytesPerRow + (m.inset.x + x) * 4
      }
      let background = data[0..<4]
      var descenders = 0
      var changedInk = 0
      for y in (m.height - m.baseline)..<m.height {
        for x in 0..<(3 * m.width) {
          let i = offset(x: x, y: y, row: 0)
          let original = data[i..<(i + 4)]
          guard original != background else { continue }
          descenders += 1
          for row in 1...3 {
            let styled = offset(x: x, y: y, row: row)
            if data[styled..<(styled + 4)] != original { changedInk += 1 }
          }
        }
      }
      #expect(descenders > 0 && changedInk == 0)
      func lineRows(_ row: Int) -> [Int] {
        (0..<m.height).filter { y in
          let i = offset(x: 3 * m.width, y: y, row: row)
          return data[i..<(i + 4)] != background
        }
      }
      #expect(lineRows(1) == Array(m.underlineY..<(m.underlineY + m.stroke)))
      let double = lineRows(2)
      #expect(double.count == 2 * m.stroke)
      #expect(double.last! - double.first! + 1 == 3 * m.stroke)
    }.value
  }

  @Test func replayThroughCABIAndReadMetalForeground() async throws {
    try await Task.detached {
      let bytes = Data("\u{1b}[?25l\u{1b}[38;2;18;226;107m█M中\u{1b}[0m".utf8)
      let image = try TerminalFixture.image(bytes, grid: TerminalGrid(cols: 5, rows: 2), scale: 2)
      let metrics = TerminalFonts(scale: 2).metrics
      let (w, h) = (metrics.width, metrics.height)
      let data = try #require(image.dataProvider?.data) as Data
      let corners = [
        0, (image.width - 1) * 4, (image.height - 1) * image.bytesPerRow,
        image.height * image.bytesPerRow - 4,
      ]
      #expect(corners.allSatisfy { data[$0..<($0 + 4)].elementsEqual(data[0..<4]) })
      func isGreen(_ x: Int, _ y: Int) -> Bool {
        let i = (y + metrics.inset.y) * image.bytesPerRow + (x + metrics.inset.x) * 4
        return data[i] == 107 && data[i + 1] == 226 && data[i + 2] == 18 && data[i + 3] == 255
      }
      #expect((0..<h).allSatisfy { y in (0..<w).allSatisfy { isGreen($0, y) } })
      #expect((0..<h).contains { y in (w..<(2 * w)).contains { isGreen($0, y) } })
      #expect((0..<h).contains { y in ((2 * w)..<(4 * w)).contains { isGreen($0, y) } })
      #expect(!isGreen(0, h))
    }.value
  }
}
