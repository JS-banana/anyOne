import AppKit
import CAnyoneCore
import ImageIO
import Testing
import UniformTypeIdentifiers

@testable import AnyOneApp

struct TerminalPointerTests {
  @Test func translatesMouseAndWheelUsingTheMetalGridOrigin() {
    let metrics = CellMetrics(
      advance: 8.1, pointSize: 14, ascent: 10.5, descent: 2.2, leading: 1,
      underlinePosition: -1.5, underlineThickness: 0.7, xHeight: 7, scale: 2)
    let bounds = CGRect(x: 10, y: 20, width: 220, height: 180)
    let geometry = TerminalPointerGeometry(
      bounds: bounds, flipped: false, metrics: metrics, scale: 2)
    let point = CGPoint(x: 26.5, y: 185)
    let press = geometry.mouse(
      at: point, action: UInt32(ANYONE_MOUSE_PRESS), button: UInt32(ANYONE_MOUSE_RIGHT),
      flags: [.shift, .control], clickCount: 4)
    #expect(press.x_px == 17 && press.y_px == 18)
    #expect(
      press.action == UInt32(ANYONE_MOUSE_PRESS) && press.button == UInt32(ANYONE_MOUSE_RIGHT))
    #expect(press.modifiers == UInt16(ANYONE_MOD_SHIFT | ANYONE_MOD_CONTROL))
    #expect(press.click_count == 3)
    let drag = geometry.mouse(
      at: CGPoint(x: 20, y: 203), action: UInt32(ANYONE_MOUSE_MOTION),
      button: UInt32(ANYONE_MOUSE_MIDDLE), flags: [], clickCount: 0)
    #expect(drag.x_px == 4 && drag.y_px == -18 && drag.click_count == 0)
    #expect(drag.button == UInt32(ANYONE_MOUSE_MIDDLE))
    let flipped = TerminalPointerGeometry(bounds: bounds, flipped: true, metrics: metrics, scale: 2)
    let precise = flipped.wheel(
      at: CGPoint(x: 26.5, y: 35), deltaY: -3, precise: true, flags: .option)
    #expect(precise.x == press.x_px && precise.y == press.y_px)
    #expect(precise.lines == -1.0 / 6.0 && precise.modifiers == UInt16(ANYONE_MOD_OPTION))
    let wheel = geometry.wheel(at: point, deltaY: 3, precise: false, flags: [])
    #expect(wheel.lines == 3 && wheel.x == 17 && wheel.y == 18)
  }

  @Test func pointerStyleFollowsMouseReporting() {
    #expect(TerminalMouseMode().cursorStyle == .iBeam)
    #expect(TerminalMouseMode(reporting: true, motion: false).cursorStyle == .arrow)
    #expect(TerminalMouseMode(reporting: true, motion: true).cursorStyle == .arrow)
  }

  @MainActor @Test func copiesAfterSelectAllWithoutTouchingGeneralPasteboard() async throws {
    let (runtime, id) = try await Task.detached {
      let fonts = TerminalFonts(scale: 1)
      let runtime = try TerminalRuntime()
      let id = try runtime.replay(
        Data("one 中文\r\ntwo".utf8), grid: TerminalGrid(cols: 16, rows: 2), metrics: fonts.metrics)
      return (runtime, id)
    }.value
    let view = TerminalView(argv: [])
    let input = TerminalInputSession(runtime: runtime, id: id)
    view.inputSession = input
    let board = NSPasteboard.withUniqueName()
    defer { board.releaseGlobally() }
    board.clearContents()
    #expect(board.setString("untouched", forType: .string))
    let name = board.name.rawValue
    let before = board.changeCount
    func copy() async {
      view.copySelection(to: { NSPasteboard(name: .init(name)) })
      await withCheckedContinuation { (done: CheckedContinuation<Void, Never>) in
        view.enqueueInput { DispatchQueue.main.async { done.resume() } }
      }
    }
    await copy()
    #expect(board.changeCount == before && board.string(forType: .string) == "untouched")
    input.send(.selectAll)
    await copy()  // Deliberately do not wait for the IO thread to process ⌘A first.
    #expect(board.string(forType: .string) == "one 中文\ntwo")
    withExtendedLifetime(runtime) {}
  }

  @Test func rendersASelectionIntoAnOffscreenFrame() async throws {
    try await Task.detached {
      let fonts = TerminalFonts(scale: 2)
      let m = fonts.metrics
      let grid = TerminalGrid(cols: 45, rows: 6)
      let runtime = try TerminalRuntime()
      let contents =
        "\u{1b}]10;#b6d0e8\u{7}\u{1b}]11;#182532\u{7}\u{1b}[?25l"
        + "anyOne — selection fixture\r\n\r\nDrag to select 中文和 English.\r\n█ Copy preserves wide characters.\r\n\r\nOutside the selection."
      let id = try runtime.replay(Data(contents.utf8), grid: grid, metrics: m)
      var mouse = AnyoneMouseEvent(
        action: UInt32(ANYONE_MOUSE_PRESS), button: UInt32(ANYONE_MOUSE_LEFT),
        x_px: 0.1, y_px: Double(2 * m.height + 1), modifiers: 0, click_count: 1)
      #expect(anyone_session_mouse(runtime.raw, id, &mouse) == UInt32(AnyoneOk.rawValue))
      mouse.action = UInt32(ANYONE_MOUSE_MOTION)
      mouse.x_px = Double(33 * m.width) - 0.1
      mouse.y_px = Double(3 * m.height + 1)
      mouse.click_count = 0
      #expect(anyone_session_mouse(runtime.raw, id, &mouse) == UInt32(AnyoneOk.rawValue))
      mouse.action = UInt32(ANYONE_MOUSE_RELEASE)
      #expect(anyone_session_mouse(runtime.raw, id, &mouse) == UInt32(AnyoneOk.rawValue))
      // The copy fence ensures the drag is applied before the renderer runs.
      let text = try #require(TerminalInputSession(runtime: runtime, id: id).selectionText())
      #expect(text == "Drag to select 中文和 English.\n█ Copy preserves wide characters.")
      let image = try TerminalRenderer().image(
        runtime: runtime.raw, id: id, grid: grid, fonts: fonts)
      let pixels = try #require(image.dataProvider?.data) as Data
      func pixel(col: Int, row: Int) -> [UInt8] {
        let i = (m.inset.y + row * m.height) * image.bytesPerRow + (m.inset.x + col * m.width) * 4
        return Array(pixels[i..<(i + 4)])
      }
      #expect(pixel(col: 40, row: 2) == [0xe8, 0xd0, 0xb6, 0xff])  // selected blank
      #expect(pixel(col: 40, row: 3) == [0x32, 0x25, 0x18, 0xff])  // unselected blank
      #expect(pixel(col: 0, row: 3) == [0x32, 0x25, 0x18, 0xff])  // selected full block ink
      if let path = ProcessInfo.processInfo.environment["ANYONE_M1C2_PNG"] {
        let destination = try #require(
          CGImageDestinationCreateWithURL(
            URL(fileURLWithPath: path) as CFURL, UTType.png.identifier as CFString, 1, nil))
        CGImageDestinationAddImage(destination, image, nil)
        #expect(CGImageDestinationFinalize(destination))
      }
    }.value
  }
}
