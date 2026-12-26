import AppKit
import CAnyoneCore
import Carbon
import CoreFoundation
import Testing

@testable import AnyOneApp

// NSEvent's characters(byApplyingModifiers:) recomputes the text with
// the current layout, even for synthetic events with explicit characters.
private func usesUSKeyLayout() -> Bool {
  guard let layout = TISCopyCurrentKeyboardLayoutInputSource()?.takeRetainedValue(),
    let value = TISGetInputSourceProperty(layout, kTISPropertyInputSourceID)
  else { return false }
  let id = Unmanaged<CFString>.fromOpaque(value).takeUnretainedValue() as String
  return id == "com.apple.keylayout.US" || id == "com.apple.keylayout.ABC"
}

@MainActor
struct TerminalInputTests {
  private let notFound = NSRange(location: NSNotFound, length: 0)

  private func string(_ text: AnyoneText) -> String {
    String(decoding: UnsafeBufferPointer(start: text.ptr, count: text.len), as: UTF8.self)
  }

  @Test(.enabled(if: usesUSKeyLayout(), "固定键码的字符期望只适用于美式/ABC 布局"))
  func translatesRawNSEventsToFFIFields() throws {
    let right = NSEvent.ModifierFlags(rawValue: 0x40)
    let events: [(NSEvent, UInt16, UInt16, String, String)] = [
      (try key(0, "a"), 0, 0, "a", "a"),
      (try key(0, "A", modifiers: .shift), 0, UInt16(ANYONE_MOD_SHIFT), "A", "a"),
      (try key(18, "!", modifiers: .shift), 18, UInt16(ANYONE_MOD_SHIFT), "!", "1"),
      (
        try key(8, "\u{3}", ignoring: "c", modifiers: .control), 8, UInt16(ANYONE_MOD_CONTROL), "c",
        "c"
      ),
      (try key(5, "©", ignoring: "g", modifiers: .option), 5, UInt16(ANYONE_MOD_OPTION), "g", "g"),
      (
        try key(36, "\r", modifiers: [.option, right]), 36,
        UInt16(ANYONE_MOD_OPTION | ANYONE_MOD_RIGHT_OPTION), "", ""
      ),
      (try key(126, "\u{f700}"), 126, 0, "", ""),
      (try key(53, "\u{1b}"), 53, 0, "", ""),
      (try key(36, "\r"), 36, 0, "", ""),
      (
        try key(0, "A", modifiers: [.command, .capsLock]), 0,
        UInt16(ANYONE_MOD_COMMAND | ANYONE_MOD_CAPS_LOCK), "A", "a"
      ),
    ]
    for (event, code, modifiers, text, unmodified) in events {
      TerminalKey(event, action: UInt32(ANYONE_KEY_PRESS)).withEvent { ffi in
        #expect(ffi.action == UInt32(ANYONE_KEY_PRESS))
        #expect(ffi.key_code == code)
        #expect(ffi.modifiers == modifiers)
        #expect(!ffi.composing)
        #expect(string(ffi.text) == text)
        #expect(string(ffi.unmodified) == unmodified)
      }
    }
    let optionShift = try key(5, "˝", ignoring: "G", modifiers: [.shift, .option, right])
    let translated = TerminalKey.interpretingOptionAsAlt(optionShift, mapsToAlt: true)
    #expect(translated.modifierFlags == .shift)
    #expect(translated.keyCode == 5)
    #expect(translated.characters == "G")
    #expect(optionShift.modifierFlags.contains(.option))
  }

  @Test func optionPolicyRoutesOnlyTheConfiguredSideAroundIME() throws {
    let view = TerminalView(argv: [])
    let left = NSEvent.ModifierFlags(rawValue: 0x20)
    let right = NSEvent.ModifierFlags(rawValue: 0x40)
    for (policy, bypass) in [
      (AnyoneAltBoth, [true, true]), (AnyoneAltNone, [false, false]),
      (AnyoneAltLeft, [true, false]), (AnyoneAltRight, [false, true]),
    ] {
      view.optionAsAlt = UInt32(policy.rawValue)
      for (side, bypassesIME) in zip([left, right], bypass) {
        let event = try key(5, "©", ignoring: "g", modifiers: [.option, side])
        var delivered: NSEvent?
        var output: [TerminalInputEvent] = []
        view.sendInput = { output.append($0) }
        view.handleKeyDown(event) { input in
          delivered = input
          view.insertText("©", replacementRange: notFound)
        }
        #expect((delivered == nil) == bypassesIME)
        if !bypassesIME {
          #expect(delivered === event)
          guard case .key(let encoded) = try #require(output.first) else {
            Issue.record("native Option should forward the layout text")
            continue
          }
          #expect(encoded.text == "©")
        }
      }
    }
  }

  @Test func interpretsKeyDownAndForwardsOnlyMatchingReleases() throws {
    let view = TerminalView(argv: [])
    var events: [TerminalInputEvent] = []
    view.sendInput = { events.append($0) }
    let down = try key(5, "g")
    let up = try key(5, "g", type: .keyUp)
    view.handleKeyDown(down) { translated in
      view.insertText(translated.characters ?? "", replacementRange: notFound)
    }
    view.keyUp(with: up)
    let pressed = TerminalKey(down, action: UInt32(ANYONE_KEY_PRESS), insertedText: "g")
    #expect(events == [.key(pressed), .key(pressed.released(with: up))])
    events.removeAll()
    let ctrlA = try key(0, "\u{1}", ignoring: "a", modifiers: .control)
    view.handleKeyDown(ctrlA) { _ in
      view.doCommand(by: NSSelectorFromString("moveToBeginningOfLine:"))
    }
    #expect(events == [.key(.init(ctrlA, action: UInt32(ANYONE_KEY_PRESS)))])
    view.handleKeyDown(try key(0, "a", modifiers: .command)) { _ in
      Issue.record("App shortcuts must not enter the text system")
    }
    view.keyUp(with: try key(126, "\u{f700}", type: .keyUp))
    #expect(events.count == 1)
  }

  @Test func releasesPressedKeysAndModifiersEvenWithCommandHeld() throws {
    let view = TerminalView(argv: [])
    var events: [TerminalInputEvent] = []
    view.sendInput = { events.append($0) }
    let press = UInt32(ANYONE_KEY_PRESS)
    let release = UInt32(ANYONE_KEY_RELEASE)
    let leftShift: NSEvent.ModifierFlags = [.shift, .init(rawValue: 2)]
    let up = try key(126, "\u{f700}")
    view.handleKeyDown(up) { _ in }
    let shift = try key(56, "", modifiers: leftShift, type: .flagsChanged)
    view.flagsChanged(with: shift)
    view.flagsChanged(with: try key(55, "", modifiers: [.command, leftShift], type: .flagsChanged))
    view.flagsChanged(with: try key(56, "", modifiers: .command, type: .flagsChanged))
    view.keyUp(with: try key(126, "\u{f700}", modifiers: .command, type: .keyUp))
    #expect(
      events == [
        .key(.init(up, action: press)), .key(.init(shift, action: press)),
        .key(
          .init(
            action: release, keyCode: 56, modifiers: 0, text: "", unmodified: "", composing: false)),
        .key(
          .init(
            action: release, keyCode: 126, modifiers: 0, text: "", unmodified: "", composing: false)
        ),
      ])
    // A modifier chord that started under Command did not send a PRESS.
    view.flagsChanged(with: try key(56, "", modifiers: [.command, leftShift], type: .flagsChanged))
    view.flagsChanged(with: try key(56, "", type: .flagsChanged))
    #expect(events.count == 4)
  }

  @Test func ctrlTabKeyEquivalentsGoToTheTerminalFirstResponder() throws {
    _ = NSApplication.shared
    let window = NSWindow(
      contentRect: NSRect(x: 0, y: 0, width: 160, height: 90), styleMask: [.titled],
      backing: .buffered, defer: true)
    // Zero-sized view: no renderer or subprocess. The window is never ordered front.
    let view = TerminalView(argv: [])
    window.contentView?.addSubview(view)
    defer { view.removeFromSuperview() }
    try #require(window.makeFirstResponder(view))
    var events: [TerminalInputEvent] = []
    view.sendInput = { events.append($0) }
    for flags: NSEvent.ModifierFlags in [.control, [.control, .shift]] {
      let event = try key(48, "\t", modifiers: flags)
      #expect(view.performKeyEquivalent(with: event))
      #expect(events.last == .key(.init(event, action: UInt32(ANYONE_KEY_PRESS))))
    }
    try #require(window.makeFirstResponder(window.contentView))
    _ = view.performKeyEquivalent(with: try key(48, "\t", modifiers: .control))
    #expect(events.count == 2)
  }

  @Test func focusLossReleasesHeldKeysBeforeReportingFocusOut() throws {
    let view = TerminalView(argv: [])
    var events: [TerminalInputEvent] = []
    view.sendInput = { events.append($0) }
    view.setInputFocused(true)
    let arrow = try key(126, "\u{f700}")
    view.handleKeyDown(arrow) { _ in }
    let shift = try key(56, "", modifiers: .shift, type: .flagsChanged)
    view.flagsChanged(with: shift)
    events.removeAll()
    view.setInputFocused(false)
    view.keyUp(with: try key(126, "\u{f700}", type: .keyUp))
    view.flagsChanged(with: try key(56, "", type: .flagsChanged))
    let released = [arrow, shift].map {
      TerminalInputEvent.key(TerminalKey($0, action: UInt32(ANYONE_KEY_PRESS)).released())
    }
    #expect(
      events == released + [.focus(false)] || events == Array(released.reversed()) + [.focus(false)]
    )
  }

  @Test func optionAsAltBypassesIMEUntilMarkedTextExists() throws {
    let view = TerminalView(argv: [])
    var events: [TerminalInputEvent] = []
    view.sendInput = { events.append($0) }
    let letter = try key(11, "∫", ignoring: "b", modifiers: .option)
    let comma = try key(43, "≤", ignoring: ",", modifiers: .option)
    for event in [letter, comma] {
      view.handleKeyDown(event) { _ in Issue.record("Alt must not start a composition") }
      #expect(events.last == .key(.init(event, action: UInt32(ANYONE_KEY_PRESS))))
      #expect(!view.hasMarkedText())
    }
    events.removeAll()
    view.setMarkedText(
      "zhong", selectedRange: NSRange(location: 0, length: 0), replacementRange: notFound)
    view.handleKeyDown(letter) { translated in
      #expect(!translated.modifierFlags.contains(.option))
      view.insertText("中", replacementRange: notFound)
    }
    #expect(events == [.text("中")])
    #expect(!view.hasMarkedText())
  }

  private func geometry() -> TerminalCursorGeometry {
    let metrics = CellMetrics(
      advance: 8.1, pointSize: 14, ascent: 10.5, descent: 2.2, leading: 1,
      underlinePosition: -1.5, underlineThickness: 0.7, xHeight: 7, scale: 2)
    var frame = AnyoneFrame()
    frame.cursor.x = 2
    frame.cursor.y = 3
    frame.foreground = 0x00ff_ffff
    frame.background = 0x0022_1b18
    return TerminalCursorGeometry(
      frame: frame, metrics: metrics, scale: 2, textFace: TerminalFonts(scale: 2).textFace)
  }

  @Test func inputClientShowsMarkAndCommitsExactlyOnce() throws {
    let view = TerminalView(argv: [])
    view.frame = NSRect(x: 0, y: 0, width: 300, height: 200)
    view.updateInputGeometry(geometry())
    let client: any NSTextInputClient = view
    var events: [TerminalInputEvent] = []
    view.sendInput = { events.append($0) }
    let selection = NSRange(location: 2, length: 0)
    view.handleKeyDown(try key(45, "n")) { _ in
      client.setMarkedText("zhong", selectedRange: selection, replacementRange: notFound)
    }
    #expect(events.isEmpty)
    #expect(client.hasMarkedText() && view.preeditVisible)
    #expect(client.markedRange() == NSRange(location: 0, length: 5))
    #expect(client.selectedRange() == selection)
    var actual = notFound
    let proposed = NSRange(location: 2, length: 100)
    #expect(
      client.attributedSubstring(forProposedRange: proposed, actualRange: &actual)?.string == "ong")
    #expect(actual == NSRange(location: 2, length: 3))
    view.handleKeyDown(try key(36, "\r")) { _ in
      client.unmarkText()
      client.insertText(NSAttributedString(string: "中文"), replacementRange: notFound)
    }
    view.keyUp(with: try key(36, "\r", type: .keyUp))
    #expect(events == [.text("中文")])
    #expect(!client.hasMarkedText() && !view.preeditVisible)
    #expect(client.markedRange() == notFound)
    client.setMarkedText("ni", selectedRange: selection, replacementRange: notFound)
    view.handleKeyDown(try key(53, "\u{1b}")) { _ in client.unmarkText() }
    #expect(!client.hasMarkedText() && !view.preeditVisible)
    #expect(events == [.text("中文")])
  }

  @Test func markedTextClampsRangesAndDiscardsOnFocusLossAndStop() async {
    let view = TerminalView(argv: [])
    view.frame = NSRect(x: 0, y: 0, width: 300, height: 200)
    view.updateInputGeometry(geometry())
    #expect(view.selectedRange() == NSRange(location: 0, length: 0))
    view.setInputFocused(true)
    view.setMarkedText(
      "中文", selectedRange: NSRange(location: -1, length: 99), replacementRange: notFound)
    #expect(view.selectedRange() == NSRange(location: 0, length: 2))
    for range in [NSRange(location: -1, length: 1), NSRange(location: 0, length: -1), notFound] {
      var actual = NSRange(location: 0, length: 0)
      #expect(view.attributedSubstring(forProposedRange: range, actualRange: &actual) == nil)
      #expect(actual == notFound)
    }
    view.setMarkedText(
      "中文", selectedRange: NSRange(location: 99, length: 5), replacementRange: notFound)
    #expect(view.selectedRange() == NSRange(location: 2, length: 0))
    #expect(view.preeditVisible)
    view.setInputFocused(false)
    #expect(!view.hasMarkedText() && !view.preeditVisible)
    #expect(view.selectedRange() == NSRange(location: 0, length: 0))
    view.setMarkedText("ni", selectedRange: notFound, replacementRange: notFound)
    await withCheckedContinuation { continuation in view.stop { continuation.resume() } }
    #expect(!view.hasMarkedText() && !view.preeditVisible)
  }

  @Test func composingKeysDoNotLeakAndCandidateClickCommits() throws {
    let view = TerminalView(argv: [])
    var events: [TerminalInputEvent] = []
    view.sendInput = { events.append($0) }
    view.setMarkedText(
      "zhong", selectedRange: NSRange(location: 0, length: 0), replacementRange: notFound)
    let keys: [(UInt16, String)] = [(51, "\u{7f}"), (126, "\u{f700}"), (18, "1")]
    for (code, text) in keys {
      view.handleKeyDown(try key(code, text)) { _ in }
      view.keyUp(with: try key(code, text, type: .keyUp))
    }
    #expect(events.isEmpty)
    view.insertText("中", replacementRange: notFound)  // No surrounding keyDown, e.g. a click.
    #expect(events == [.text("中")])
    #expect(!view.hasMarkedText())
  }

  @Test func candidateAnchorIncludesInsetAndBackingScale() {
    let view = TerminalView(argv: [])
    view.frame = NSRect(x: 0, y: 0, width: 300, height: 200)
    let cursor = geometry()
    var actual = notFound
    #expect(
      view.firstRect(forCharacterRange: notFound, actualRange: &actual)
        == NSRect(x: 8, y: 193, width: 1, height: 1))
    view.updateInputGeometry(cursor)
    let rect = view.firstRect(
      forCharacterRange: NSRange(location: 0, length: 0), actualRange: &actual)
    #expect(rect == NSRect(x: 25, y: 122, width: 8.5, height: 18))
    #expect(actual == NSRange(location: 0, length: 0))
    #expect(
      cursor.rect(in: view.bounds, flipped: true) == NSRect(x: 25, y: 60, width: 8.5, height: 18))
  }

  @Test func zoomMovesTheIMEAnchorAndScalesTheUncommittedText() throws {
    let view = TerminalView(argv: [])
    view.frame = NSRect(x: 0, y: 0, width: 720, height: 448)
    var frame = AnyoneFrame()
    frame.cursor.x = 3
    frame.cursor.y = 2
    let text = "zhong 中"
    var commits: [TerminalInputEvent] = []
    view.sendInput = { commits.append($0) }
    var width: CGFloat = 0
    for (points, scale): (Int, CGFloat) in [(12, 1), (22, 2), (30, 1)] {
      let fonts = TerminalFonts(scale: scale, size: .init(points))
      let cursor = TerminalCursorGeometry(
        frame: frame, metrics: fonts.metrics, scale: scale, textFace: fonts.textFace)
      view.updateInputGeometry(cursor)
      if !view.hasMarkedText() {
        view.setMarkedText(
          text, selectedRange: NSRange(location: 1, length: 2), replacementRange: notFound)
      }
      let overlay = try #require(view.subviews.first as? TerminalPreedit)
      #expect(overlay.frame.width > width)
      #expect(overlay.frame.height == CGFloat(fonts.metrics.height) / scale)
      #expect(
        view.firstRect(forCharacterRange: notFound, actualRange: nil)
          == cursor.rect(in: view.bounds, flipped: view.isFlipped))
      #expect(view.marked.string == text && view.selectedRange() == NSRange(location: 1, length: 2))
      #expect(commits.isEmpty)
      width = overlay.frame.width
    }
    view.insertText("中", replacementRange: notFound)
    #expect(commits == [.text("中")])
  }

  @Test func preeditShiftsLeftBeforeClippingAndKeepsItsCursorAnchor() throws {
    let view = TerminalView(argv: [])
    view.frame = NSRect(x: 0, y: 0, width: 300, height: 200)
    let fonts = TerminalFonts(scale: 2)
    let text = "zhong guo pin yin"
    view.updateInputGeometry(geometry())
    view.setMarkedText(
      text, selectedRange: NSRange(location: 6, length: 3), replacementRange: notFound)
    let overlay = try #require(view.subviews.first as? TerminalPreedit)
    let width = overlay.frame.width
    var frame = AnyoneFrame()
    frame.cursor.x = 30
    frame.cursor.y = 3
    view.updateInputGeometry(
      TerminalCursorGeometry(
        frame: frame, metrics: fonts.metrics, scale: 2, textFace: fonts.textFace))
    let anchor = view.firstRect(forCharacterRange: notFound, actualRange: nil)
    #expect(overlay.frame.width == width)
    #expect(overlay.frame.minX < anchor.minX && overlay.frame.contains(anchor))
    let inset = CGFloat(fonts.metrics.inset.x) / fonts.scale
    #expect(overlay.frame.maxX == view.bounds.maxX - inset)
    let long = String(repeating: text, count: 10)
    view.setMarkedText(long, selectedRange: notFound, replacementRange: notFound)
    #expect(overlay.frame.minX == view.bounds.minX + inset)
    #expect(overlay.frame.width == view.bounds.width - 2 * inset)
    #expect(view.firstRect(forCharacterRange: notFound, actualRange: nil) == anchor)

    view.frame.size.width = inset + 1
    view.setMarkedText(long, selectedRange: notFound, replacementRange: notFound)
    #expect(overlay.frame.minX == view.bounds.minX)
    #expect(overlay.frame.width == view.bounds.width)
  }

  @Test func pasteRoutingUsesOnlyTheNamedTestPasteboard() async throws {
    let board = NSPasteboard(name: .init("anyone-input-\(UUID().uuidString)"))
    defer { board.releaseGlobally() }
    let first = NSPasteboardItem()
    try #require(first.setData(Data([0]), forType: .png))
    try #require(first.setString("", forType: .string))
    board.clearContents()
    try #require(board.writeObjects([first]))
    #expect(TerminalPaste.read(board)?.fallback == .image)
    #expect(TerminalPaste.read(board, acceptsImage: false) == nil)
    TerminalKey.imagePaste.withEvent { event in
      #expect(event.key_code == 9 && event.modifiers == UInt16(ANYONE_MOD_CONTROL))
      #expect(event.action == UInt32(ANYONE_KEY_PRESS) && string(event.text) == "v")
    }

    let mixed = NSPasteboardItem()
    try #require(mixed.setData(Data([0]), forType: .tiff))
    try #require(mixed.setString("paste this", forType: .string))
    board.clearContents()
    try #require(board.writeObjects([mixed]))
    #expect(TerminalPaste.read(board)?.fallback == .text("paste this"))

    let path1 = "/tmp/anyone 中文.png"
    let path2 = "/tmp/anyone 'other'"
    let withFile = NSPasteboardItem()
    try #require(withFile.setString("fallback", forType: .string))
    try #require(withFile.setString(URL(fileURLWithPath: path1).absoluteString, forType: .fileURL))
    let other = URL(fileURLWithPath: path2) as NSURL
    board.clearContents()
    try #require(board.writeObjects([withFile, other]))
    let clipboard = try #require(TerminalPaste.read(board))
    let drop = try #require(TerminalPaste.read(board, acceptsImage: false))
    let resolved = await Task.detached { [clipboard.resolve(), drop.resolve()] }.value
    #expect(resolved == [.paths([path1, path2]), .paths([path1, path2])])
  }

  @Test func clipboardAndDropResolveFileReferenceURLsOffMain() async throws {
    let file = URL(filePath: "/private/tmp", directoryHint: .isDirectory)
      .appending(path: "anyone-reference-\(UUID().uuidString)")
    defer { try? FileManager.default.removeItem(at: file) }
    try Data().write(to: file)
    let path = file.path
    // Same conversion as NSURL.fileReferenceURL(), but retain the raw CFURL:
    // bridging its result to Swift URL on macOS 27 normalizes away the file ID.
    let reference = try #require(CFURLCreateFileReferenceURL(nil, file as CFURL, nil))
      .takeRetainedValue()
    let raw = CFURLGetString(reference) as String
    #expect(raw.hasPrefix("file:///.file/id="))
    let board = NSPasteboard(name: .init("anyone-reference-\(UUID().uuidString)"))
    defer { board.releaseGlobally() }
    board.clearContents()
    try #require(board.setString(raw, forType: .fileURL))
    let clipboard = try #require(TerminalPaste.read(board))
    let drop = try #require(TerminalPaste.read(board, acceptsImage: false))
    #expect(drop.fileURLs == [raw])
    board.clearContents()  // Simulate a drag pasteboard going away.
    let resolved = await Task.detached { [clipboard.resolve(), drop.resolve()] }.value
    #expect(resolved == [.paths([path]), .paths([path])])
    try FileManager.default.removeItem(at: file)
    #expect(await Task.detached { drop.resolve() }.value == nil)
  }

  @Test func unsafePasteRetriesOnlyOnConfirmation() {
    var asked = 0
    var retries = 0
    func run(_ status: UInt32, confirmed: Bool) {
      TerminalPaste.confirmUnsafe(
        status,
        ask: { reply in
          asked += 1
          reply(confirmed)
        }, retry: { retries += 1 })
    }
    run(UInt32(AnyoneOk.rawValue), confirmed: true)
    run(UInt32(AnyoneQueueFull.rawValue), confirmed: true)
    run(UInt32(AnyoneUnsafe.rawValue), confirmed: false)
    #expect(asked == 1 && retries == 0)
    run(UInt32(AnyoneUnsafe.rawValue), confirmed: true)
    #expect(asked == 2 && retries == 1)
  }

  @Test func pasteWarningCountsLineBreaksWithoutDisplayingInputAndDefaultsToCancel() {
    for (payload, lines, multiline, escape) in [
      (TerminalPaste.text("secret\r\nsecond\n"), 2, true, false),
      (.text("secret\r"), 1, true, false),
      (.text("secret\n\nthird"), 3, true, false),
      (.text("secret\u{1b}[201~"), 1, false, true),
      (.paths(["/tmp/a\n", "/tmp/secret\u{1b}"]), 2, true, true),
    ] {
      let alert = TerminalPaste.warningAlert(
        detail: payload.warningDetail, instance: .isolated(123))
      #expect(alert.buttons.map(\.title) == ["取消", "粘贴"])
      #expect(alert.buttons.map(\.keyEquivalent) == ["\r", ""])
      #expect(alert.messageText.contains("测试实例 123"))
      #expect(!alert.informativeText.contains("secret"))
      #expect(alert.informativeText.contains("\(lines) 行"))
      #expect(alert.informativeText.contains("提交前一行") == multiline)
      #expect(alert.informativeText.contains("ESC") == escape)
    }
  }

  @Test func runCwdOptionDoesNotConsumeChildArguments() throws {
    let args = ["/bin/sh", "-c", "pwd", "--cwd", "child-argument"]
    let options = try LaunchOptions(["--run", "--cwd", "/tmp/a repo"] + args)
    guard case .run(let argv, let cwd) = options.mode else {
      Issue.record("Expected run")
      return
    }
    #expect(cwd == "/tmp/a repo" && argv == args)
    let inferred = try LaunchOptions(["--run"] + args)
    guard case .run(let inferredArgs, let defaultCwd) = inferred.mode else { return }
    #expect(defaultCwd == nil && inferredArgs == args)
    #expect(throws: LaunchOptions.InvalidArguments.self) {
      try LaunchOptions(["--run", "--cwd", "relative", "/bin/sh"])
    }
    #expect(throws: LaunchOptions.InvalidArguments.self) {
      try LaunchOptions(["--run", "--cwd", "/tmp"])
    }
  }

  @Test func sessionsAndAttachParseStrictlyWithUsageDiagnostics() throws {
    let sessions = try LaunchOptions(["--sessions"])
    if case .sessions = sessions.mode {} else { Issue.record("Expected list mode") }
    let uuid = "00000000-0000-4000-8000-0000000000AF"
    let options = try LaunchOptions(["--attach", uuid])
    guard case .attach(let attached) = options.mode else {
      Issue.record("Expected attach mode")
      return
    }
    #expect(attached == uuid.lowercased())
  }

  @Test(arguments: [
    (["--sessions", "00000000-0000-4000-8000-0000000000AF"], "--sessions 不接受参数"),
    (["--attach"], "--attach 需要一个 UUID"),
    (["--attach", "not-uuid"], "UUID 格式无效：not-uuid"),
    (["--attach", "00000000-0000-4000-8000-0000000000AF", "extra"], "--attach 需要一个 UUID"),
    (["--run", "relative"], "程序必须是绝对路径，收到的是：relative"),
  ])
  func invalidLaunchArgumentsIncludeUsage(args: [String], reason: String) {
    do {
      _ = try LaunchOptions(args)
      Issue.record("Unexpected valid arguments: \(args)")
    } catch {
      #expect(error.diagnostic.contains(reason))
      #expect(error.diagnostic.contains("用法："))
      #expect(error.diagnostic.contains(#""$(whence -p claude)""#))
    }
  }
}
