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

  func submitPaste(
    allowUnsafe: Bool = false, payload read: @escaping @Sendable () -> TerminalPaste?
  ) {
    guard acceptsWrites, let input = inputSession else { return }
    noteInteraction()
    let revision = bindingRevision
    enqueueInput { [weak self] in
      guard let payload = read() else {
        DispatchQueue.main.async {
          guard let self, self.bindingRevision == revision else { return }
          self.showNotice(.pasteUnavailable)
        }
        return
      }
      let status = input.paste(payload, allowUnsafe: allowUnsafe)
      guard status != AnyoneOk.rawValue else { return }
      let warning = status == AnyoneUnsafe.rawValue && !allowUnsafe ? payload.warningDetail : nil
      DispatchQueue.main.async {
        guard let self, self.bindingRevision == revision, self.acceptsWrites else { return }
        guard let warning else {
          self.showNotice(status == AnyoneQueueFull.rawValue ? .inputFull : .inputRejected)
          return
        }
        TerminalPaste.confirmUnsafe(status, ask: { self.presentPasteWarning(warning, reply: $0) }) {
          [weak self] in
          guard let self, self.bindingRevision == revision else { return }
          self.submitPaste(allowUnsafe: true) { payload }
        }
      }
    }
  }

  private func presentPasteWarning(_ detail: String, reply: @escaping @MainActor (Bool) -> Void) {
    // Ignore a second request (including queued unsafe results) while the
    // first confirmation is on screen.
    guard let window, !confirmingPaste else {
      reply(false)
      return
    }
    confirmingPaste = true
    let instance = (window as? WorkspaceWindow)?.instance ?? .current
    let alert = TerminalPaste.warningAlert(detail: detail, instance: instance)
    alert.beginCancelFirstSheet(for: window) { [weak self] response in
      self?.confirmingPaste = false
      reply(response == .alertSecondButtonReturn)
    }
  }
}
