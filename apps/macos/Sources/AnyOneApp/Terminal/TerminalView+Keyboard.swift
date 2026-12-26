import AppKit
import CAnyoneCore

@MainActor func writeTerminalSelection(
  _ result: Result<String?, TerminalCopyError>, to pasteboard: () -> NSPasteboard,
  beep: () -> Void = { NSSound.beep() }
) {
  switch result {
  case .success(let text?):
    let board = pasteboard()
    board.clearContents()
    board.setString(text, forType: .string)
  case .success(nil): break
  case .failure(.tooLarge): beep()
  }
}

extension TerminalView {
  func discardComposition() {
    guard hasMarkedText() else { return }
    inputContext?.discardMarkedText()
    clearMarkedText()
  }

  override func performKeyEquivalent(with event: NSEvent) -> Bool {
    guard window?.firstResponder === self, event.type == .keyDown else {
      return super.performKeyEquivalent(with: event)
    }
    let flags = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
    if flags.subtracting(.capsLock) == .command {
      switch event.charactersIgnoringModifiers?.lowercased() {
      case "v":
        paste(nil)
        return true
      case "c":
        copy(nil)
        return true
      case "a":
        selectAll(nil)
        return true
      default: break
      }
    }
    // AppKit may otherwise use Ctrl+Tab for focus navigation or window tabs.
    if flags.contains(.control), !flags.contains(.command) {
      keyDown(with: event)
      return true
    }
    return super.performKeyEquivalent(with: event)
  }

  override var acceptsFirstResponder: Bool { true }

  override func becomeFirstResponder() -> Bool {
    guard super.becomeFirstResponder() else { return false }
    findBar?.dismiss(restoreFocus: false)
    updateInputFocus(firstResponder: true)
    onBecomeFirstResponder?()
    return true
  }

  override func resignFirstResponder() -> Bool {
    guard super.resignFirstResponder() else { return false }
    updateInputFocus(firstResponder: false)
    return true
  }

  @objc func copy(_ sender: Any?) { copySelection() }

  @objc override func selectAll(_ sender: Any?) {
    noteInteraction()
    sendInput(.selectAll)
  }

  func copySelection(
    to pasteboard: @escaping @MainActor @Sendable () -> NSPasteboard = { .general }
  ) {
    guard let input = inputSession else { return }
    let revision = bindingRevision
    enqueueInput { [weak self] in
      let result = input.selectionSnapshot()
      if case .success(nil) = result { return }
      DispatchQueue.main.async {
        guard let self, self.bindingRevision == revision, self.inputSession != nil else { return }
        writeTerminalSelection(result, to: pasteboard)
      }
    }
  }

  func updateInputFocus(firstResponder: Bool? = nil) {
    setInputFocused(
      window?.isKeyWindow == true && (firstResponder ?? (window?.firstResponder === self)))
  }

  func setInputFocused(_ focused: Bool) {
    guard focused != inputFocused else { return }
    inputFocused = focused
    if !focused { noteInteraction() }
    setPointerShift(focused && window != nil && NSEvent.modifierFlags.contains(.shift))
    if focused {
      reportTerminalFocus()
    } else {
      releaseTerminalFocus(reportBlur: true)
      clearPressedKeys()
      discardComposition()
    }
    wake()
  }

  override func keyDown(with event: NSEvent) {
    handleKeyDown(event) { interpretKeyEvents([$0]) }
  }

  func clearPressedKeys() {
    // A physical key can keep repeating after we paired its release with
    // the old terminal. Only a new press can start it in another one.
    releasedOnSwitch.formUnion(pressedKeys.keys)
    pressedKeys.removeAll(keepingCapacity: true)
  }

  func handleKeyDown(_ event: NSEvent, interpret: (NSEvent) -> Void) {
    guard acceptsWrites else {
      releasedOnSwitch.insert(event.keyCode)
      return
    }
    if event.isARepeat {
      guard !releasedOnSwitch.contains(event.keyCode) else { return }
    } else {
      releasedOnSwitch.remove(event.keyCode)
    }
    guard !event.modifierFlags.contains(.command) else { return }
    let hasPreedit = hasMarkedText()
    noteInteraction(
      submitted: !hasPreedit && (event.keyCode == 36 || event.keyCode == 76)
        && event.modifierFlags.intersection([.shift, .control, .option, .command]).isEmpty)
    let mapsToAlt = TerminalKey.optionMapsToAlt(event, policy: optionAsAlt)
    // With no composition to protect, an Alt shortcut must not become a
    // plain letter or punctuation event in the current input method.
    if mapsToAlt, !hasPreedit {
      forwardKeyDown(event, mapsToAlt: true)
      return
    }
    let translated = TerminalKey.interpretingOptionAsAlt(event, mapsToAlt: mapsToAlt)
    interpreting = KeyInterpretation(usedMarkedText: hasPreedit)
    interpret(translated)
    guard let result = interpreting else { return }
    interpreting = nil
    let inserted = result.commits.joined()
    if result.usedMarkedText
      || (!inserted.isEmpty && TerminalKey.isPrintable(inserted)
        && inserted != translated.characters)
    {
      if !inserted.isEmpty { sendInput(.text(inserted)) }
      return
    }
    forwardKeyDown(event, insertedText: inserted.isEmpty ? nil : inserted, mapsToAlt: mapsToAlt)
  }

  private func forwardKeyDown(
    _ event: NSEvent, insertedText: String? = nil, mapsToAlt: Bool
  ) {
    // A repeat after focus/composition changes can be the first event we see.
    let repeated = event.isARepeat && pressedKeys[event.keyCode] != nil
    let action = repeated ? UInt32(ANYONE_KEY_REPEAT) : UInt32(ANYONE_KEY_PRESS)
    let key = TerminalKey(event, action: action, insertedText: insertedText, optionAsAlt: mapsToAlt)
    if !repeated { pressedKeys[key.keyCode] = key }
    sendInput(.key(key))
  }

  override func keyUp(with event: NSEvent) { releaseKey(with: event) }

  private func releaseKey(with event: NSEvent) {
    releasedOnSwitch.remove(event.keyCode)
    guard let key = pressedKeys.removeValue(forKey: event.keyCode) else { return }
    // The encoder sees the current Kitty event-reporting flag on the IO thread.
    sendInput(.key(key.released(with: event)))
  }

  override func flagsChanged(with event: NSEvent) {
    setPointerShift(event.modifierFlags.contains(.shift))
    guard acceptsWrites, let action = TerminalKey.modifierAction(event) else { return }
    if action == UInt32(ANYONE_KEY_RELEASE) {
      releaseKey(with: event)
    } else if !event.modifierFlags.contains(.command), pressedKeys[event.keyCode] == nil {
      let key = TerminalKey(event, action: action, composing: hasMarkedText())
      pressedKeys[key.keyCode] = key
      sendInput(.key(key))
    }
  }
}

// AppKit calls its text input client on the UI thread; the ObjC protocol
// itself is not annotated with @MainActor in the SDK.
extension TerminalView: @preconcurrency NSTextInputClient {
  func hasMarkedText() -> Bool { marked.length != 0 }
  func markedRange() -> NSRange {
    hasMarkedText()
      ? NSRange(location: 0, length: marked.length)
      : NSRange(location: NSNotFound, length: 0)
  }
  func selectedRange() -> NSRange { markedSelection }
  func validAttributesForMarkedText() -> [NSAttributedString.Key] { [] }

  func setMarkedText(_ string: Any, selectedRange: NSRange, replacementRange: NSRange) {
    noteInteraction()
    guard acceptsWrites, let text = Self.inputString(string) else { return }
    if text.isEmpty {
      clearMarkedText()
    } else {
      let wasMarked = hasMarkedText()
      interpreting?.usedMarkedText = true
      marked = NSAttributedString(string: text)
      let start = min(max(0, selectedRange.location), marked.length)
      let count = min(max(0, selectedRange.length), marked.length - start)
      markedSelection = NSRange(location: start, length: count)
      updatePreedit()
      if !wasMarked { wake() }  // Recompose without the terminal cursor.
    }
  }

  // Like Ghostty, unmarkText discards preedit; only insertText commits it.
  func unmarkText() { clearMarkedText() }

  private func clearMarkedText() {
    guard hasMarkedText() else { return }
    (window as? WorkspaceWindow)?.noteWorkspaceInteraction()
    marked = NSAttributedString(string: "")
    markedSelection = NSRange(location: 0, length: 0)
    preedit.isHidden = true
    wake()  // Restore the terminal cursor even if no PTY output follows.
  }

  func insertText(_ string: Any, replacementRange: NSRange) {
    guard acceptsWrites, let text = Self.inputString(string) else { return }
    clearMarkedText()
    guard !text.isEmpty else { return }
    if interpreting != nil {
      interpreting?.commits.append(text)
    } else {
      noteInteraction()
      sendInput(.text(text))
    }
  }

  override func doCommand(by selector: Selector) {
    // AppKit must not execute text commands; without an IME commit the
    // original physical key is sent and encoded under the current VT modes.
  }

  func attributedSubstring(
    forProposedRange range: NSRange, actualRange: NSRangePointer?
  ) -> NSAttributedString? {
    guard range.location >= 0, range.location < marked.length, range.length >= 0 else {
      actualRange?.pointee = NSRange(location: NSNotFound, length: 0)
      return nil
    }
    let accepted = NSRange(
      location: range.location, length: min(range.length, marked.length - range.location))
    actualRange?.pointee = accepted
    return marked.attributedSubstring(from: accepted)
  }

  func characterIndex(for point: NSPoint) -> Int { NSNotFound }

  func firstRect(forCharacterRange range: NSRange, actualRange: NSRangePointer?) -> NSRect {
    actualRange?.pointee = hasMarkedText() ? markedRange() : NSRange(location: 0, length: 0)
    let inset = CellMetrics.insetPoints
    let x = bounds.minX + CGFloat(inset.x)
    let y = isFlipped ? bounds.minY + CGFloat(inset.y) : bounds.maxY - CGFloat(inset.y) - 1
    let rect =
      cursor?.rect(in: bounds, flipped: isFlipped) ?? NSRect(x: x, y: y, width: 1, height: 1)
    guard let window else { return rect }
    return window.convertToScreen(convert(rect, to: nil))
  }

  func updateInputGeometry(_ cursor: TerminalCursorGeometry) {
    guard self.cursor != cursor else { return }
    self.cursor = cursor
    if hasMarkedText() { updatePreedit() }
  }

  func updatePreedit() {
    guard let cursor else { return }
    preedit.update(
      marked.string, selection: markedSelection, cursor: cursor, in: bounds,
      flipped: isFlipped)
    inputContext?.invalidateCharacterCoordinates()
  }

  private static func inputString(_ value: Any) -> String? {
    (value as? NSAttributedString)?.string ?? value as? String
  }

}
