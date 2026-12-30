import AppKit

extension NSAlert {
  /// The default Cancel button already owns Return. Only the attached
  /// warning sheet may consume Escape, including its first key repeat.
  func beginCancelFirstSheet(
    for parent: NSWindow, completion: @escaping @MainActor (NSApplication.ModalResponse) -> Void
  ) {
    let sheet = window
    let monitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { event in
      guard event.keyCode == 53, event.window === sheet, parent.attachedSheet === sheet,
        event.modifierFlags.intersection([.command, .option, .control, .shift]).isEmpty
      else { return event }
      (parent as? WorkspaceWindow)?.holdPopoverKey(event.keyCode)
      parent.endSheet(sheet, returnCode: .alertFirstButtonReturn)
      return nil
    }
    beginSheetModal(for: parent) { response in
      if let monitor { NSEvent.removeMonitor(monitor) }
      completion(response)
    }
  }
}

@MainActor
class WorkspaceWindow: NSWindow {
  var instance: WorkspaceInstance = .standard
  var handleShortcut: ((WorkspaceShortcut.Action) -> Bool)?
  var handleLogEscape: (() -> Bool)?
  var cancelTransientActions: (() -> Void)?
  private(set) var lastTerminalInput = -Double.infinity
  var draggingSelection = false
  weak var companionPress: CompanionView?
  var onWorkspaceInteraction: (() -> Void)?
  func noteWorkspaceInteraction() {
    lastTerminalInput = CACurrentMediaTime()
    onWorkspaceInteraction?()
  }
  var handlePopoverKey: ((NSEvent) -> Bool)?
  weak var fileReader: NSView?
  weak var overlay: WorkspaceOverlay?
  private(set) weak var responderBeforeClick: NSResponder?
  // A transient panel can close on key-down. Its repeats and matching
  // release still belong to that gesture, even after the terminal takes focus.
  private var popoverKeys: [UInt16: () -> Void] = [:]
  // The field editor owns the entire press, even when the IME handles
  // key-down and the terminal becomes first responder before key-up.
  private var editorKeys = Set<UInt16>()

  func holdPopoverKey(_ code: UInt16, onRepeat: @escaping () -> Void = {}) {
    popoverKeys[code] = onRepeat
  }

  override func sendEvent(_ event: NSEvent) {
    if event.type == .leftMouseDown { responderBeforeClick = firstResponder }
    if event.type == .keyDown { responderBeforeClick = nil }
    defer { if event.type == .leftMouseUp { responderBeforeClick = nil } }
    if event.type == .mouseMoved, let overlay, let track = overlay.onPointer {
      track(overlay.convert(event.locationInWindow, from: nil))
    }
    if event.type == .leftMouseDown || event.type == .rightMouseDown || event.type == .scrollWheel,
      overlay?.outside(event) == true
    {
      return
    }
    if event.type == .keyUp {
      let fromEditor = editorKeys.remove(event.keyCode) != nil
      if popoverKeys.removeValue(forKey: event.keyCode) != nil
        || (fromEditor && firstResponder is TerminalView)
      {
        return
      }
    } else if event.type == .keyDown {
      if event.isARepeat {
        if let action = popoverKeys[event.keyCode] {
          action()
          return
        }
        if firstResponder is TerminalView && editorKeys.contains(event.keyCode) { return }
      } else {
        // The previous release may have gone to another window.
        popoverKeys.removeValue(forKey: event.keyCode)
        if (firstResponder as? NSTextView)?.isFieldEditor == true
          || (fileReader.map { (firstResponder as? NSView)?.isDescendant(of: $0) == true } ?? false)
        {
          editorKeys.insert(event.keyCode)
        } else {
          editorKeys.remove(event.keyCode)
        }
      }
    }
    // AppKit delivers a drag to its mouse-down view. A captured companion
    // gesture must not masquerade as terminal selection or scrolling.
    if let owner = companionPress {
      if event.type == .leftMouseDragged || event.type == .leftMouseUp {
        super.sendEvent(event)
        return
      }
      if event.type == .keyDown || event.type == .leftMouseDown || event.type == .rightMouseDown {
        owner.cancelPlayback()
        // Esc cancels the captured press even before the drag threshold,
        // and even when motion is off. Keep its repeats and key-up too.
        if event.type == .keyDown && event.keyCode == 53
          && event.modifierFlags.intersection([.command, .control, .option, .shift]).isEmpty
        {
          holdPopoverKey(event.keyCode)
          return
        }
      }
    }
    if event.type == .leftMouseDragged {
      draggingSelection = true
    } else if draggingSelection && (event.type == .leftMouseUp || event.type == .leftMouseDown) {
      draggingSelection = false
      noteWorkspaceInteraction()
    }
    if event.type == .scrollWheel || event.type == .leftMouseDragged
      || (event.type == .keyDown && firstResponder is TerminalView)
    {
      noteWorkspaceInteraction()
    }
    switch event.type {
    case .keyDown, .leftMouseDown, .rightMouseDown, .scrollWheel: cancelTransientActions?()
    default: break
    }
    if event.type == .keyDown, attachedSheet == nil, handlePopoverKey?(event) == true {
      // A handled press belongs to this panel through release. Preserve its
      // arrow-repeat handler, if any, instead of asking the next panel.
      if popoverKeys[event.keyCode] == nil { holdPopoverKey(event.keyCode) }
      return
    }
    if event.type == .keyDown, event.keyCode == 53, attachedSheet == nil,
      event.modifierFlags.intersection([.command, .control, .shift, .option]).isEmpty,
      handleLogEscape?() == true
    {
      holdPopoverKey(event.keyCode)
      return
    }
    super.sendEvent(event)
  }

  override func performKeyEquivalent(with event: NSEvent) -> Bool {
    if event.type == .keyDown, event.isARepeat, popoverKeys[event.keyCode] != nil { return true }
    if event.type == .keyDown, let key = event.charactersIgnoringModifiers,
      let action = WorkspaceShortcut.action(key: key, modifiers: event.modifierFlags),
      handleShortcut?(action) == true
    {
      if action == .activity || action == .returnFromActivity || action == .close
        || action == .companion || action == .history || action == .choosePreset || action == .find
      {
        holdPopoverKey(event.keyCode)
      }
      return true
    }
    return super.performKeyEquivalent(with: event)
  }
}
