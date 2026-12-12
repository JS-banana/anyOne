import AppKit
import CAnyoneCore

extension MainWindow {
  @objc func closeSelectedSession(_ sender: Any?) {
    if let selection { closeSession(selection) }
  }

  @objc func recoverSelectedSession(_ sender: Any?) {
    if let selection, selectedSession?.lifecycle == AnyoneDormant.rawValue {
      selectSession(selection, confirmRecovery: selectedSession?.recoveryConfirmation == true)
    }
  }

  func closeSession(_ id: UUID) {
    guard let session = snapshotValue?.sessions.first(where: { $0.id == id }),
      let workspace, window.attachedSheet == nil,
      WorkspacePresentation.canClose(session.lifecycle)
    else { return }
    let close: () -> Void = { [weak self] in
      workspace.submit(.closeSession(id)) { [weak self] result in
        if case .failure(let error) = result {
          self?.showCommandError("无法关闭会话", error.message)
        }
      }
    }
    if WorkspacePresentation.isLive(session) {
      let alert = NSAlert()
      alert.messageText = window.instance.title("关闭「\(WorkspacePresentation.title(session))」？")
      alert.informativeText =
        session.agentKind == "shell" ? "关闭后终端进程会结束。" : "关闭后 Agent 进程会结束。"
      alert.alertStyle = .warning
      let cancel = alert.addButton(withTitle: "取消")
      cancel.keyEquivalent = "\r"
      let confirm = alert.addButton(withTitle: "关闭")
      confirm.hasDestructiveAction = true
      alert.beginSheetModal(for: window) { response in
        if response == .alertSecondButtonReturn { close() }
      }
    } else {
      close()
    }
  }

  func renameSession(_ id: UUID) {
    guard let session = snapshotValue?.sessions.first(where: { $0.id == id }),
      let workspace, window.attachedSheet == nil
    else { return }
    let alert = NSAlert()
    alert.messageText = window.instance.title("改名")
    let name = NSTextField(frame: NSRect(x: 0, y: 0, width: 270, height: 24))
    name.stringValue = session.title ?? ""
    name.placeholderString = WorkspacePresentation.title(session)
    name.setAccessibilityLabel("会话名称")
    alert.accessoryView = name
    alert.window.initialFirstResponder = name
    alert.addButton(withTitle: "保存")
    alert.addButton(withTitle: "取消")
    alert.beginSheetModal(for: window) { [weak self] response in
      guard response == .alertFirstButtonReturn else { return }
      workspace.submit(.renameSession(id, name.stringValue)) { [weak self] result in
        if case .failure(let error) = result {
          self?.showCommandError("无法改名", error.message)
        }
      }
    }
  }
}
