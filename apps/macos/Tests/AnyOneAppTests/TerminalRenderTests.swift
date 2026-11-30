import CAnyoneCore
import Foundation
import Metal
import Testing

@testable import AnyOneApp

struct TerminalRenderTests {
  @Test func convertsPointMetricsAndGridToWholePixels() {
    let metrics = CellMetrics(advance: 8.1, ascent: 10.5, descent: 2.2, leading: 1, scale: 2)
    #expect(metrics.width == 17)
    #expect(metrics.height == 28)
    #expect(metrics.baseline == 6)
    #expect(
      metrics.grid(pixelWidth: 170 + 16, pixelHeight: 84 + 27) == TerminalGrid(cols: 10, rows: 3))
    #expect(metrics.grid(pixelWidth: 16, pixelHeight: 27) == TerminalGrid(cols: 1, rows: 1))
    #expect(MemoryLayout<AnyoneRenderCell>.stride == 16)
  }

  @Test func slotsAreOneBasedAndWideGlyphsStayInTheirRow() throws {
    let metrics = CellMetrics(advance: 9, ascent: 12, descent: 3, leading: 1, scale: 2)
    let slots = GlyphSlots(columns: 4, rows: 2, metrics: metrics)
    let first = try #require(slots.region(slot: 1, wide: false))
    #expect(first.origin.x == 0 && first.origin.y == 0)
    let wide = try #require(slots.region(slot: 7, wide: true))
    #expect(wide.origin.x == 36 && wide.origin.y == 32)
    #expect(wide.size.width == 36 && wide.size.height == 32)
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

  @Test func unchangedGridOnlyPresentsForAChangedCursorPhase() async throws {
    try await Task.detached {
      let fonts = TerminalFonts(scale: 1)
      let grid = TerminalGrid(cols: 4, rows: 2)
      let runtime = try TerminalRuntime()
      let id = try runtime.replay(Data("\u{1b}[1 qA\r".utf8), grid: grid, metrics: fonts.metrics)
      let renderer = try TerminalRenderer()
      try renderer.configure(runtime: runtime.raw, fonts: fonts)
      let descriptor = MTLTextureDescriptor.texture2DDescriptor(
        pixelFormat: TerminalRenderer.pixelFormat, width: Int(grid.cols) * fonts.metrics.width,
        height: Int(grid.rows) * fonts.metrics.height, mipmapped: false)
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
      guard case .presented = try frame(true, true),
        case .idle(blinking: true) = try frame(true, true),
        case .presented = try frame(true, false), case .presented = try frame(false, false),
        case .idle(blinking: false) = try frame(false, false)
      else {
        Issue.record("Expected idle frames between cursor composition changes")
        return
      }
    }.value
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

  @Test func recordSymbolUsesSGRGreen() async throws {
    try await Task.detached {
      let bytes = Data("\u{1b}]4;2;#12e26b\u{7}\u{1b}[?25l\u{1b}[32m⏺ ok".utf8)
      let image = try TerminalFixture.image(bytes, grid: TerminalGrid(cols: 8, rows: 2), scale: 2)
      let data = try #require(image.dataProvider?.data) as Data
      var green = 0
      var white = 0
      for y in 0..<(image.height / 2) {
        for x in 0..<(image.width / 8) {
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

  @Test func replayThroughCABIAndReadMetalForeground() async throws {
    try await Task.detached {
      let bytes = Data("\u{1b}[?25l\u{1b}[38;2;18;226;107m█M中\u{1b}[0m".utf8)
      let image = try TerminalFixture.image(bytes, grid: TerminalGrid(cols: 5, rows: 2), scale: 2)
      let w = image.width / 5
      let h = image.height / 2
      #expect(w > 0 && h > 0)
      let data = try #require(image.dataProvider?.data) as Data
      func isGreen(_ x: Int, _ y: Int) -> Bool {
        let i = y * image.bytesPerRow + x * 4
        return data[i] == 107 && data[i + 1] == 226 && data[i + 2] == 18 && data[i + 3] == 255
      }
      #expect((0..<h).allSatisfy { y in (0..<w).allSatisfy { isGreen($0, y) } })
      #expect((0..<h).contains { y in (w..<(2 * w)).contains { isGreen($0, y) } })
      #expect((0..<h).contains { y in ((2 * w)..<(4 * w)).contains { isGreen($0, y) } })
      #expect(!isGreen(0, h))
    }.value
  }
}
