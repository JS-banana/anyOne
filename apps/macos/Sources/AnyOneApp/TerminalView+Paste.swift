import AppKit
import CAnyoneCore

extension TerminalView {
  @objc func paste(_ sender: Any?) {
    guard acceptsWrites, inputSession != nil, !confirmingPaste else { return }
    discardComposition()
    let board = NSPasteboard.general
    let name = board.name.rawValue
    let changeCount = board.changeCount
    submitPaste {
      let board = NSPasteboard(name: .init(name))
      // Do not paste a replacement clipboard if it changed behind the queue.
      guard board.changeCount == changeCount else { return nil }
      let payload = TerminalPaste.read(board)?.resolve()
      return board.changeCount == changeCount ? payload : nil
    }
  }

  override func draggingEntered(_ sender: any NSDraggingInfo) -> NSDragOperation {
    guard acceptsWrites, inputSession != nil, !confirmingPaste,
      sender.draggingSourceOperationMask.contains(.copy),
      sender.draggingPasteboard.availableType(from: TerminalPaste.dragTypes) != nil
    else { return [] }
    return .copy
  }

  override func performDragOperation(_ sender: any NSDraggingInfo) -> Bool {
    // The drag board expires after the drop. Capture strings now but resolve
    // file references on the paste queue, never on AppKit's drag callback.
    guard acceptsWrites, inputSession != nil, !confirmingPaste,
      sender.draggingSourceOperationMask.contains(.copy),
      let snapshot = TerminalPaste.read(sender.draggingPasteboard, acceptsImage: false)
    else { return false }
    discardComposition()
    submitPaste { snapshot.resolve() }
    return true
  }

  private func submitPaste(
    allowUnsafe: Bool = false, payload read: @escaping @Sendable () -> TerminalPaste?
  ) {
    guard acceptsWrites, let input = inputSession else { return }
    noteInteraction()
    let revision = bindingRevision
    enqueueInput { [weak self] in
      guard let payload = read() else { return }
      let status = input.paste(payload, allowUnsafe: allowUnsafe)
      DispatchQueue.main.async {
        guard let self, self.bindingRevision == revision else { return }
        self.pasteFinished(status, payload: payload, allowUnsafe: allowUnsafe)
      }
    }
  }

  private func pasteFinished(_ status: UInt32, payload: TerminalPaste, allowUnsafe: Bool) {
    guard acceptsWrites, inputSession != nil else { return }
    if status == UInt32(AnyoneUnsafe.rawValue), !allowUnsafe {
      let revision = bindingRevision
      TerminalPaste.confirmUnsafe(status, ask: presentPasteWarning) { [weak self] in
        guard let self, self.bindingRevision == revision else { return }
        self.submitPaste(allowUnsafe: true) { payload }
      }
    } else if status != UInt32(AnyoneOk.rawValue) {
      logger.error("paste failed (status=\(status))")
    }
  }

  private func presentPasteWarning(reply: @escaping @MainActor (Bool) -> Void) {
    // Ignore a second request (including queued unsafe results) while the
    // first confirmation is on screen.
    guard let window, !confirmingPaste else {
      reply(false)
      return
    }
    confirmingPaste = true
    let alert = NSAlert()
    alert.alertStyle = .warning
    let instance = (window as? WorkspaceWindow)?.instance ?? .current
    alert.messageText = instance.title("粘贴内容包含换行或控制字符，确认粘贴到终端？")
    alert.informativeText = "确认后，其中的控制字符会被替换为空格。"
    alert.addButton(withTitle: "取消").keyEquivalent = "\u{1b}"
    alert.addButton(withTitle: "粘贴")
    alert.beginSheetModal(for: window) { [weak self] response in
      self?.confirmingPaste = false
      reply(response == .alertSecondButtonReturn)
    }
  }
}
