import AppKit
import CAnyoneCore

extension MainWindow {
  static func storeRebuiltAlert(instance: WorkspaceInstance) -> NSAlert {
    let alert = NSAlert()
    alert.alertStyle = .warning
    alert.messageText = instance.title("工作区数据库已重建")
    alert.informativeText = """
      原数据库损坏，已在数据目录保留以 anyone.db.corrupt. 开头的备份。

      仍在运行的终端会尝试接回。原预设和历史记录可能不完整，重新启动时需要选择预设。
      """
    alert.addButton(withTitle: "知道了")
    return alert
  }

  @objc func closeSelectedSession(_ sender: Any?) {
    if let selection { closeSession(selection) }
  }

  @objc func recoverSelectedSession(_ sender: Any?) {
    if let session = selectedSession, session.lifecycle == AnyoneDormant.rawValue {
      let banner = WorkspacePresentation.banner(for: session, failure: focusFailure)
      switch banner?.recovery {
      case .choosePreset:
        showProfiles(for: session.projectID, cwd: session.cwd)
      case .inspect:
        showRecoveryOptions(
          banner?.text ?? "无法核实原对话。", project: session.projectID, cwd: session.cwd
        ) { [weak self] in
          guard let self, selectedSession?.id == session.id,
            selectedSession?.lifecycle == AnyoneDormant.rawValue
          else { return }
          selectSession(session.id)
        }
      case .resume, .retry, .confirm:
        selectSession(session.id, confirmRecovery: banner?.recovery == .confirm)
      case nil: return
      }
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
      if let run = session.finishedRun {
        archive([run])
      } else {
        close()
      }
    case .confirm(let running):
      let alert = Self.closeAlert(
        for: session, instance: window.instance, running: running, context: closeContext(for: id))
      alert.beginSheetModal(for: window) { [weak self] response in
        guard response == .alertSecondButtonReturn else { return }
        if let run = session.finishedRun,
          self?.snapshotValue?.sessions.first(where: { $0.id == id })?.finishedRun != run
        {
          return
        }
        close()
      }
    }
  }

  func performEndAction(_ action: AgentEnd.Action, for run: WorkspaceSnapshot.FinishedRun) {
    guard let session = selectedSession, session.finishedRun == run,
      let end = agentEnd, end.run == run, let workspace,
      window.isVisible, window.attachedSheet == nil, !pendingContinuations.contains(run)
    else { return }
    switch action {
    case .terminal: newTerminal(in: session.projectID)
    case .archive: closeSession(run.id)
    case .resume:
      guard end.canResume else { return }
      if end.recovery == .choosePreset {
        showProfiles(for: session.projectID, cwd: session.cwd)
        return
      }
      if case .unavailable(let reason) = end.recovery {
        showRecoveryOptions(reason, project: session.projectID, cwd: session.cwd) { [weak self] in
          guard let self, self.selectedSession?.finishedRun == run else { return }
          self.endReview = nil
          self.updateSessionBanner()
        }
        return
      }
      pendingContinuations.insert(run)
      let revision = advanceSelectionRevision()
      // Do not release the retained screen on the strength of an old preview.
      workspace.submit(.inspectRecovery(run)) { [weak self, weak workspace] check in
        guard let self else { return }
        guard let workspace, window.isVisible, selectionRevision == revision,
          selectedSession?.finishedRun == run, window.attachedSheet == nil,
          case .success(.recovery(let plan)) = check, plan == end.recovery
        else {
          pendingContinuations.remove(run)
          if selectedSession?.finishedRun == run {
            endReview = nil
            updateSessionBanner()
          }
          return
        }
        workspace.submit(.finishExited([run], reopen: true)) { [weak self] result in
          guard let self else { return }
          self.pendingContinuations.remove(run)
          guard self.window.isVisible, self.selectionRevision == revision else { return }
          switch result {
          case .success(.session(let id)) where id == run.id:
            self.revealProject(session.projectID)
            self.selectSession(id)
          case .failure(let error):
            self.showCommandError("无法继续对话", Self.finishedError(error))
          default: break
          }
        }
      }
    }
  }

  func showRecoveryOptions(
    _ reason: String, project: Int64, cwd: String, retry: @escaping @MainActor () -> Void
  ) {
    guard canOpenDirectoryPanel else { return }
    let revision = selectionRevision
    let history = snapshotValue?.historyRevision
    let alert = NSAlert()
    alert.messageText = window.instance.title("暂时无法继续原对话")
    alert.informativeText = "\(reason)\n\n\(WorkspaceDirectory.display(cwd))\n原记录会保留。另开会话需要重新选择预设。"
    alert.addButton(withTitle: "取消").keyEquivalent = "\r"
    alert.addButton(withTitle: "重新检查")
    alert.addButton(withTitle: "另开会话…")
    alert.beginCancelFirstSheet(for: window) { [weak self] response in
      // AppKit still reports the outgoing sheet as attached in this callback.
      DispatchQueue.main.async { [weak self] in
        guard let self, self.window.isVisible, self.canOpenDirectoryPanel,
          self.selectionRevision == revision
        else { return }
        if response == .alertSecondButtonReturn {
          retry()
        } else if response == .alertThirdButtonReturn
          && self.snapshotValue?.historyRevision == history
        {
          self.showProfiles(for: project, cwd: cwd)
        }
      }
    }
  }

  func archiveFinished(_ group: WorkspaceSidebarContent.Group) {
    let runs = group.finishedRuns
    guard !runs.isEmpty, workspace != nil, window.attachedSheet == nil else { return }
    let alert = Self.archiveAlert(group.name, count: runs.count, instance: window.instance)
    alert.beginSheetModal(for: window) { [weak self] response in
      if response == .alertSecondButtonReturn { self?.archive(runs) }
    }
  }

  static func archiveAlert(_ project: String, count: Int, instance: WorkspaceInstance) -> NSAlert {
    let alert = NSAlert()
    alert.messageText = instance.title("将「\(project)」中 \(count) 个已结束的会话移入历史？")
    alert.informativeText = "只移动已退出且没有运行中子调用或后台进程的会话。按 ⌘Y 可以重新打开。"
    alert.addButton(withTitle: "取消").keyEquivalent = "\r"
    alert.addButton(withTitle: "移入历史")
    return alert
  }

  private func archive(_ runs: [WorkspaceSnapshot.FinishedRun]) {
    workspace?.submit(.finishExited(runs, reopen: false)) { [weak self] result in
      if case .failure(let error) = result {
        self?.showCommandError("无法移入历史", Self.finishedError(error))
      }
    }
  }

  private static func finishedError(_ error: WorkspaceError) -> String {
    switch error.status {
    case AnyoneInvalidArgument.rawValue: "会话或子调用状态已变化，请重新确认。"
    case AnyoneOldProcessRunning.rawValue: "后台任务仍在运行，已保留会话。请等它结束后再试。"
    case AnyoneDaemonChanged.rawValue: "旧守护进程无法安全释放这次会话。请等所有任务结束后重新打开 App。"
    default: error.message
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
    } else if session.remainingProcesses {
      effect = "主进程已退出，后台任务还在运行。结束并关闭可能中断这些任务。"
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
