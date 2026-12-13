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
      let alert = Self.closeAlert(
        for: session, instance: window.instance, position: duplicatePosition(for: id),
        calls: snapshotValue?.subcallsBySession[id] ?? [])
      alert.beginSheetModal(for: window) { response in
        if response == .alertSecondButtonReturn { close() }
      }
    } else {
      close()
    }
  }

  static func closeAlert(
    for session: WorkspaceSnapshot.Session, instance: WorkspaceInstance, position: Int? = nil,
    calls: [WorkspaceSnapshot.Subcall] = []
  ) -> NSAlert {
    let alert = NSAlert()
    let prefix = position.map { "关闭第 \($0) 个会话" } ?? "关闭"
    alert.messageText = instance.title("\(prefix)「\(WorkspacePresentation.title(session))」？")
    let running = calls.lazy.filter(\.isRunning).count + session.extraRunningSubcalls
    let impact = running > 0 ? "\n\(running) 个子调用可能一并中断。" : ""
    if session.agentKind == "shell" {
      alert.informativeText = "终端和其中的任务将结束。\(impact)\n重开时在原目录启动新终端。"
    } else {
      let name = AgentAppearance.name(session.agentKind)
      alert.informativeText = "\(name) 进程将结束。\(impact)\n会话将移入历史（⌘Y）。"
    }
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
