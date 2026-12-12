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
    #expect(geometry.wheel(at: point, deltaY: 999, precise: false, flags: []).lines == 256)
    #expect(geometry.wheel(at: point, deltaY: -9999, precise: true, flags: []).lines == -256)
  }

  @Test func reflowPreservesSelectedTextAndUsesTheNewPixelGridForPicking() async throws {
    try await Task.detached {
      let runtime = try TerminalRuntime()
      let original = TerminalFonts(scale: 1)
      let text = "alpha 中文 🌱\r\nsecond row"
      let id = try runtime.replay(
        Data(text.utf8), grid: .init(cols: 40, rows: 4), metrics: original.metrics)
      let input = TerminalInputSession(runtime: runtime, id: id)
      input.send(.selectAll)
      let initial = try input.selectionSnapshot().get()
      #expect(initial?.contains("中文 🌱") == true)
      for (points, scale): (Int, CGFloat) in [(24, 2), (9, 1), (14, 2)] {
        let font = TerminalFonts(scale: scale, size: .init(points))
        let metrics = font.metrics
        let bounds = CGRect(x: 0, y: 0, width: 560, height: 160)
        let grid = metrics.grid(
          pixelWidth: Int(bounds.width * scale), pixelHeight: Int(bounds.height * scale))
        let status = anyone_session_resize(
          runtime.raw, id, grid.cols, grid.rows,
          UInt16(metrics.width), UInt16(metrics.height))
        try #require(status == UInt32(AnyoneOk.rawValue))
        #expect(try input.selectionSnapshot().get() == initial)
        let geometry = TerminalPointerGeometry(
          bounds: bounds, flipped: true, metrics: metrics, scale: scale)
        let second = CGPoint(
          x: CGFloat(metrics.inset.x + 3 * metrics.width) / scale,
          y: CGFloat(metrics.inset.y + metrics.height + metrics.height / 2) / scale)
        for action in [ANYONE_MOUSE_PRESS, ANYONE_MOUSE_RELEASE] {
          input.mouse(
            geometry.mouse(
              at: second, action: UInt32(action), button: UInt32(ANYONE_MOUSE_LEFT),
              flags: [], clickCount: 2))
        }
        #expect(try input.selectionSnapshot().get() == "second")
        input.send(.selectAll)
      }
      withExtendedLifetime(runtime) {}
    }.value
  }

  @Test func partialSelectionSurvivesANewSoftWrapInsideChineseText() async throws {
    try await Task.detached {
      let original = TerminalFonts(scale: 1)
      let runtime = try TerminalRuntime()
      let line = "prefix 一二三四五六七八九 end"
      let id = try runtime.replay(
        Data(line.utf8), grid: .init(cols: 36, rows: 4), metrics: original.metrics)
      let input = TerminalInputSession(runtime: runtime, id: id)
      let m = original.metrics
      for (action, col) in [
        (ANYONE_MOUSE_PRESS, 7), (ANYONE_MOUSE_MOTION, 22), (ANYONE_MOUSE_RELEASE, 22),
      ] {
        input.mouse(
          AnyoneMouseEvent(
            action: UInt32(action), button: UInt32(ANYONE_MOUSE_LEFT),
            x_px: Double(col * m.width + 2), y_px: Double(m.height / 2), modifiers: 0,
            click_count: 1))
      }
      let selection = try input.selectionSnapshot().get()
      try #require(selection?.contains("二三四五六七") == true && selection?.contains("prefix") == false)
      let metrics = TerminalFonts(scale: 2, size: .init(24)).metrics
      let status = anyone_session_resize(
        runtime.raw, id, 15, 4, UInt16(metrics.width), UInt16(metrics.height))
      try #require(status == UInt32(AnyoneOk.rawValue))
      #expect(try input.selectionSnapshot().get() == selection)
      withExtendedLifetime(runtime) {}
    }.value
  }

  @Test func pointerStyleFollowsMouseReporting() {
    let reporting = TerminalMouseMode(reporting: true, motion: true)
    #expect(TerminalMouseMode().cursorStyle(shiftHeld: false) == .iBeam)
    #expect(TerminalMouseMode().cursorStyle(shiftHeld: true) == .iBeam)
    #expect(reporting.cursorStyle(shiftHeld: false) == .arrow)
    #expect(reporting.cursorStyle(shiftHeld: true) == .iBeam)
  }

  @MainActor @Test func shiftFlagsTemporarilyChangeReportingPointer() throws {
    let view = TerminalView(argv: [])
    view.setMouseMode(TerminalMouseMode(reporting: true, motion: false))
    func shift(_ flags: NSEvent.ModifierFlags) throws -> NSEvent {
      try #require(
        NSEvent.keyEvent(
          with: .flagsChanged, location: .zero, modifierFlags: flags, timestamp: 0,
          windowNumber: 0, context: nil, characters: "", charactersIgnoringModifiers: "",
          isARepeat: false, keyCode: 0x38))
    }
    #expect(view.pointerStyle == .arrow)
    view.flagsChanged(with: try shift(.shift))
    #expect(view.pointerStyle == .iBeam)
    view.flagsChanged(with: try shift([]))
    #expect(view.pointerStyle == .arrow)
  }

  @MainActor @Test func terminalEditActionsUseStandardResponderSelectors() {
    let view = TerminalView(argv: [])
    #expect(view.responds(to: NSSelectorFromString("copy:")))
    #expect(view.responds(to: NSSelectorFromString("selectAll:")))
    var sent: [TerminalInputEvent] = []
    view.sendInput = { sent.append($0) }
    view.selectAll(nil)
    #expect(sent == [.selectAll])
    view.copy(nil)  // No session: never resolves NSPasteboard.general.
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

  @MainActor @Test func disconnectedScreenStillScrollsSelectsAndCopies() async throws {
    let (runtime, id, metrics) = try await Task.detached {
      let metrics = TerminalFonts(scale: 1).metrics
      let runtime = try TerminalRuntime()
      let id = try runtime.replay(
        Data("one\r\ntwo\r\nthree\r\nfour\r\nfive".utf8),
        grid: TerminalGrid(cols: 16, rows: 2), metrics: metrics)
      return (runtime, id, metrics)
    }.value
    let view = TerminalView(argv: [])
    view.bindInput(TerminalInputSession(runtime: runtime, id: id))
    view.updateInputGeometry(
      TerminalCursorGeometry(
        frame: AnyoneFrame(), metrics: metrics, scale: 1, textFace: TerminalFonts(scale: 1).textFace
      ))
    let key = try #require(
      NSEvent.keyEvent(
        with: .keyDown, location: .zero, modifierFlags: [], timestamp: 0, windowNumber: 0,
        context: nil, characters: "a", charactersIgnoringModifiers: "a", isARepeat: false,
        keyCode: 0))
    view.handleKeyDown(key) { _ in }
    view.setMarkedText(
      "preedit", selectedRange: .init(location: 0, length: 0), replacementRange: .init())
    view.setMouseMode(TerminalMouseMode(reporting: true, motion: true))
    #expect(!view.pressedKeys.isEmpty && view.hasMarkedText())

    view.showNotice(.disconnected)
    #expect(!view.acceptsWrites && view.pressedKeys.isEmpty && !view.hasMarkedText())
    #expect(view.mouseMode == TerminalMouseMode())
    view.handleKeyDown(key) { _ in Issue.record("must not interpret keys after disconnect") }
    view.setMarkedText("ignored", selectedRange: .init(), replacementRange: .init())
    #expect(!view.hasMarkedText())

    // Keep the synthetic wheel independent of the active desktop's event state.
    let source = try #require(CGEventSource(stateID: .privateState))
    let wheel = try #require(
      CGEvent(
        scrollWheelEvent2Source: source, units: .line, wheelCount: 1, wheel1: 100, wheel2: 0,
        wheel3: 0))
    view.scrollWheel(with: try #require(NSEvent(cgEvent: wheel)))
    view.sendMouse(
      AnyoneMouseEvent(
        action: UInt32(ANYONE_MOUSE_PRESS), button: UInt32(ANYONE_MOUSE_LEFT),
        x_px: 0.1, y_px: 1, modifiers: 0, click_count: 3))
    let board = NSPasteboard.withUniqueName()
    defer { board.releaseGlobally() }
    let name = board.name.rawValue
    func copy() async -> String? {
      view.copySelection(to: { NSPasteboard(name: .init(name)) })
      await withCheckedContinuation { (done: CheckedContinuation<Void, Never>) in
        view.enqueueInput { DispatchQueue.main.async { done.resume() } }
      }
      return board.string(forType: .string)
    }
    #expect(await copy() == "one")  // The first row of the scrolled viewport.
    view.selectAll(nil)
    #expect(await copy() == "one\ntwo\nthree\nfour\nfive")
    withExtendedLifetime(runtime) {}
  }

  @MainActor @Test func queuedCopyPrecedesClickAndPreservesTheFollowingDrag() async throws {
    let (runtime, id, width) = try await Task.detached {
      let metrics = TerminalFonts(scale: 1).metrics
      let runtime = try TerminalRuntime()
      let id = try runtime.replay(
        Data("alpha beta".utf8), grid: TerminalGrid(cols: 20, rows: 2), metrics: metrics)
      return (runtime, id, Double(metrics.width))
    }.value
    let view = TerminalView(argv: [])
    let input = TerminalInputSession(runtime: runtime, id: id)
    view.inputSession = input
    input.send(.selectAll)
    let board = NSPasteboard.withUniqueName()
    defer { board.releaseGlobally() }
    let name = board.name.rawValue
    let gate = DispatchSemaphore(value: 0)
    view.enqueueInput { _ = gate.wait(timeout: .now() + 3) }
    view.copySelection(to: { NSPasteboard(name: .init(name)) })
    var mouse = AnyoneMouseEvent(
      action: UInt32(ANYONE_MOUSE_PRESS), button: UInt32(ANYONE_MOUSE_LEFT),
      x_px: 6 * width + 0.1, y_px: 1, modifiers: 0, click_count: 1)
    view.sendMouse(mouse)
    mouse.action = UInt32(ANYONE_MOUSE_MOTION)
    mouse.click_count = 0
    mouse.x_px = 8 * width - 0.1
    view.sendMouse(mouse)
    mouse.x_px = 10 * width - 0.1
    view.sendMouse(mouse)
    mouse.action = UInt32(ANYONE_MOUSE_RELEASE)
    view.sendMouse(mouse)
    gate.signal()
    await withCheckedContinuation { (done: CheckedContinuation<Void, Never>) in
      view.enqueueInput { DispatchQueue.main.async { done.resume() } }
    }
    #expect(board.string(forType: .string) == "alpha beta")
    let current = try await Task.detached { try input.selectionSnapshot().get() }.value
    #expect(current == "beta")
    withExtendedLifetime(runtime) {}
  }

  @MainActor @Test func oversizedSelectionBeepsWithoutAccessingPasteboard() {
    let board = NSPasteboard.withUniqueName()
    defer { board.releaseGlobally() }
    board.clearContents()
    #expect(board.setString("keep this", forType: .string))
    let before = board.changeCount
    var beeps = 0
    writeTerminalSelection(
      .failure(.tooLarge),
      to: {
        Issue.record("An oversized selection must not access the pasteboard")
        return board
      }, beep: { beeps += 1 })
    #expect(beeps == 1)
    #expect(board.changeCount == before && board.string(forType: .string) == "keep this")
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
      let text = try #require(
        try TerminalInputSession(runtime: runtime, id: id).selectionSnapshot().get())
      #expect(text == "Drag to select 中文和 English.\n█ Copy preserves wide characters.")
      let image = try TerminalRenderer().image(
        runtime: runtime.raw, id: id, grid: grid, fonts: fonts)
      let pixels = try #require(image.dataProvider?.data) as Data
      func pixel(col: Int, row: Int) -> [UInt8] {
        let i = (m.inset.y + row * m.height) * image.bytesPerRow + (m.inset.x + col * m.width) * 4
        return Array(pixels[i..<(i + 4)])
      }
      #expect(pixel(col: 40, row: 2) == [0x6e, 0x43, 0x2e, 0xff])  // selected blank
      #expect(pixel(col: 40, row: 3) == [0x32, 0x25, 0x18, 0xff])  // unselected blank
      #expect(pixel(col: 0, row: 3) == [0xe8, 0xd0, 0xb6, 0xff])  // selected full block ink
      try writeSelectionFixture(image)
    }.value
  }

  @Test func selectionKeepsSemanticColorsAndAllCursorShapesReadable() async throws {
    try await Task.detached {
      let fonts = TerminalFonts(scale: 2)
      let m = fonts.metrics
      let grid = TerminalGrid(cols: 42, rows: 6)
      let runtime = try TerminalRuntime()
      // Deliberately set OSC 12 to the selection blue to force the cursor fallback.
      let contents =
        "\u{1b}]10;#b6d0e8\u{7}\u{1b}]11;#182532\u{7}\u{1b}]12;#2e436e\u{7}"
        + "anyOne — selection colors\r\n"
        + "\u{1b}[38;2;255;0;0m█ - red\u{1b}[0m  \u{1b}[38;2;124;201;107m█ + green\u{1b}[0m  "
        + "\u{1b}[38;2;69;27;121m█ dark\u{1b}[0m\r\n"
        + "\u{1b}[7m█ Reverse video (SGR 7)\u{1b}[0m\r\n"
        + "     M block cursor on selected text\u{1b}[4;6H\u{1b}[2 q"
      let id = try runtime.replay(Data(contents.utf8), grid: grid, metrics: m)
      let input = TerminalInputSession(runtime: runtime, id: id)
      input.send(.selectAll)
      let copied = try #require(try input.selectionSnapshot().get())
      #expect(copied.contains("block cursor"))
      let renderer = try TerminalRenderer()
      for style: UInt8 in 0...3 {
        let image = try renderer.image(
          runtime: runtime.raw, id: id, grid: grid, fonts: fonts,
          cursorStyleOverride: style == 1 ? nil : style)
        let pixels = try #require(image.dataProvider?.data) as Data
        func pixel(_ col: Int, _ row: Int, x: Int = 0, y: Int = 0) -> [UInt8] {
          let i =
            (m.inset.y + row * m.height + y) * image.bytesPerRow
            + (m.inset.x + col * m.width + x) * 4
          return Array(pixels[i..<(i + 4)])
        }
        let fg: [UInt8] = [0xe8, 0xd0, 0xb6, 0xff]
        let white: [UInt8] = [255, 255, 255, 255]
        #expect(pixel(0, 1) == [0, 0, 255, 255])
        #expect(pixel(9, 1) == [107, 201, 124, 255])
        #expect(pixel(20, 1) == fg)  // Low-contrast explicit dark color.
        #expect(pixel(0, 2) == fg)  // Low-contrast foreground resolved from SGR 7.
        #expect(pixel(1, 2) == [0x6e, 0x43, 0x2e, 0xff])
        let cursorInk = (0..<m.height).flatMap { y in
          (0..<m.width).map { x in pixel(5, 3, x: x, y: y) }
        }
        #expect(cursorInk.contains(white))
        if style == 1 {
          #expect(pixel(5, 3) == white)
          #expect(cursorInk.contains([0x32, 0x25, 0x18, 0xff]))
          try writeSelectionFixture(image, name: "selection-colors-cursor.png")
        } else {
          #expect(cursorInk.contains(fg))
          #expect(cursorInk.contains([0x6e, 0x43, 0x2e, 0xff]))
          switch style {
          case 0: #expect(pixel(5, 3, y: m.height / 2) == white)
          case 2: #expect(pixel(5, 3, x: m.width / 2, y: m.height - 1) == white)
          default: #expect(pixel(5, 3, x: m.width - 1, y: m.height / 2) == white)
          }
        }
      }
    }.value
  }
}

private func writeSelectionFixture(_ image: CGImage, name: String? = nil) throws {
  guard let path = ProcessInfo.processInfo.environment["ANYONE_M1C2_PNG"] else { return }
  var url = URL(fileURLWithPath: path)
  if let name { url = url.deletingLastPathComponent().appendingPathComponent(name) }
  let destination = try #require(
    CGImageDestinationCreateWithURL(url as CFURL, UTType.png.identifier as CFString, 1, nil))
  CGImageDestinationAddImage(destination, image, nil)
  #expect(CGImageDestinationFinalize(destination))
}
