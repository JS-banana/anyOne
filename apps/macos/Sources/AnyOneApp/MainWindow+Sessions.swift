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

  func closeAction(for session: WorkspaceSnapshot.Session) -> WorkspacePresentation.CloseAction? {
    WorkspacePresentation.closeAction(
      for: session, calls: snapshotValue?.subcallsBySession[session.id] ?? [])
  }

  func closeSession(_ id: UUID) {
    guard let session = snapshotValue?.sessions.first(where: { $0.id == id }),
      let workspace, window.attachedSheet == nil,
      let action = closeAction(for: session)
    else { return }
    let close: () -> Void = { [weak self] in
      workspace.submit(.closeSession(id)) { [weak self] result in
        if case .failure(let error) = result {
          self?.showCommandError("无法关闭会话", error.message)
        }
      }
    }
    switch action {
    case .archive:
      close()
    case .confirm(let running):
      let alert = Self.closeAlert(
        for: session, instance: window.instance, running: running, context: closeContext(for: id))
      alert.beginSheetModal(for: window) { response in
        if response == .alertSecondButtonReturn { close() }
      }
    }
  }

  static func closeAlert(
    for session: WorkspaceSnapshot.Session, instance: WorkspaceInstance, running: Int,
    context: String = ""
  ) -> NSAlert {
    let alert = NSAlert()
    alert.messageText = instance.title("关闭\(context)「\(WorkspacePresentation.title(session))」？")
    let terminal = session.agentKind == "shell"
    let effect: String
    if WorkspacePresentation.isLive(session) {
      let name = AgentAppearance.name(session.agentKind)
      let root = terminal ? "终端和其中的任务将结束。" : "\(name) 进程将结束。"
      effect = running > 0 ? "\(root)\n\(running) 个子调用可能一并中断。" : root
    } else {
      effect = "仍有 \(running) 个子调用在运行，关闭后可能中断。"
    }
    let next = terminal ? "重开时在原目录启动新终端。" : "会话将移入历史（⌘Y）。"
    alert.informativeText = "\(effect)\n\(next)"
    alert.alertStyle = .warning
    alert.addButton(withTitle: "取消").keyEquivalent = "\r"
    alert.addButton(withTitle: "结束并关闭").hasDestructiveAction = true
    return alert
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
