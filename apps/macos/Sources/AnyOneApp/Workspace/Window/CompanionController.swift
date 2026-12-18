import AppKit

/// The companion's ambient behavior in the workspace window: the bridge light
/// that resumes after a quiet second of input, and the single title-bar notice
/// that waits for the submitting key to finish, withdraws on any later
/// interaction and hides itself after five seconds. Each notice belongs to one
/// revision; a dismissal turns every pending step of the older notice into a no-op.
@MainActor
final class CompanionController {
  private unowned let main: MainWindow
  let guide = CompanionGuide()
  private var noticeTask: Task<Void, Never>?
  private var noticeRevision: UInt64 = 0
  private var displayedRecapDay: UInt32?
  private var resumeBridge: Task<Void, Never>?

  init(main: MainWindow) { self.main = main }

  var resumesBridge: Bool { resumeBridge != nil }

  var allowsMotion: Bool {
    let window = main.window
    return main.showsCompanion && main.companionMotion && !main.sidebarState.lowPower
      && window.isKeyWindow && main.isWindowVisible && !main.sidebar.isCollapsed
      && main.sidebarTarget == nil && !window.inLiveResize && window.attachedSheet == nil
      && main.snapshotValue?.appActive == true
      && !NSWorkspace.shared.accessibilityDisplayShouldReduceMotion
  }

  func stopBridgeMotion() {
    resumeBridge?.cancel()
    resumeBridge = nil
    main.terminal?.onInputDrained = nil
    if main.sidebarState.animateBridge { main.sidebarState.animateBridge = false }
  }

  // Only a running agent needs an ambient light. Resume it once after a
  // burst of input or scrolling, never from an idle polling timer.
  func updateBridgeMotion() {
    let sidebarState = main.sidebarState
    guard allowsMotion, sidebarState.content.bridge.contains(where: { $0.status == .working })
    else {
      stopBridgeMotion()
      return
    }
    let wait = main.window.lastTerminalInput + 1 - CACurrentMediaTime()
    if wait > 0 && resumeBridge == nil {
      resumeBridge = Task { @MainActor [weak self] in
        do { try await Task.sleep(for: .seconds(wait)) } catch { return }
        self?.resumeBridge = nil
        self?.updateBridgeMotion()
      }
    }
    // A large paste can outlast the quiet period. Wait for the last queued
    // event, even if the agent never emits another snapshot.
    let terminal = main.terminal
    if wait <= 0, let terminal, terminal.hasPendingInput {
      terminal.onInputDrained = { [weak self] in self?.updateBridgeMotion() }
    }
    let enabled =
      wait <= 0 && terminal?.hasMarkedText() != true && terminal?.hasPendingInput != true
    if sidebarState.animateBridge != enabled { sidebarState.animateBridge = enabled }
  }

  private var permitsNotice: Bool {
    let window = main.window
    let terminal = main.terminal
    // Only the activity list may stay open; every other panel holds the user's attention.
    return main.hasVisibleCompanion && window.isKeyWindow
      && main.sidebarTarget == nil && !window.inLiveResize && window.attachedSheet == nil
      && main.snapshotValue?.appActive == true
      && main.panels.open.keys.allSatisfy { $0 == .activity }
      && terminal?.hasMarkedText() != true && main.findBar.isHidden
      && terminal?.hasPendingInput != true && terminal?.confirmingPaste != true
  }

  func dismissNotice() {
    noticeRevision &+= 1
    noticeTask?.cancel()
    noticeTask = nil
    if main.titleBar.rootView.notice != nil {
      main.titleBar.rootView.notice = nil
      main.sidebarState.noticePose = nil
    }
    guide.cancel()
  }

  // Only a recap is retryable. Other notices belong to their original event.
  func retryRecap() {
    guard main.showsCompanion, main.companionReminders.recap, let snapshot = main.snapshotValue,
      case .recap(let day) = snapshot.companionEvent, displayedRecapDay != day
    else { return }
    update(snapshot)
  }

  func update(_ snapshot: WorkspaceSnapshot) {
    guard main.showsCompanion else { return }
    if let notice = main.titleBar.rootView.notice,
      !permitsNotice
        || CompanionNotice(notice.event, in: snapshot, now: main.titleClock())
          != notice
    {
      dismissNotice()
    }
    guard let event = snapshot.companionEvent else { return }
    if case .recap(let day) = event {
      guard main.companionReminders.recap, displayedRecapDay != day, main.hasVisibleCompanion,
        main.window.isKeyWindow, main.sidebarTarget == nil
      else { return }
    } else if !permitsNotice {
      return
    }
    guard let notice = CompanionNotice(event, in: snapshot, now: main.titleClock()) else {
      return
    }
    dismissNotice()
    let revision = noticeRevision
    // Allow the key that submitted a turn to finish. Any further interaction
    // withdraws this offer, including a change to preedit or the scroll position.
    let delay = max(0, main.window.lastTerminalInput + 1 - CACurrentMediaTime())
    noticeTask = Task { @MainActor [weak self] in
      if delay > 0 {
        do { try await Task.sleep(for: .seconds(delay)) } catch { return }
      }
      guard let self, self.noticeRevision == revision else { return }
      if case .recap = event, let terminal = self.main.terminal, terminal.hasPendingInput {
        terminal.onInputDrained = { [weak self] in
          self?.updateBridgeMotion()
          self?.retryRecap()
        }
        return
      }
      guard self.permitsNotice else { return }
      let show: @MainActor @Sendable () -> Void = { [weak self] in
        guard let self, self.noticeRevision == revision, self.permitsNotice,
          let latest = self.main.snapshotValue,
          CompanionNotice(event, in: latest, now: self.main.titleClock()) == notice
        else { return }
        if case .recap = event, latest.companionEvent != event { return }
        self.present(notice)
      }
      if let terminal = self.main.terminal, terminal.hasUsableWorkspaceBinding {
        terminal.whenSafeToPresent(show)
      } else {
        show()
      }
    }
  }

  func present(_ notice: CompanionNotice, preview: Bool = false) {
    main.titleBar.rootView.companionX = main.sidebarHost.view.frame.width / 2
    main.titleBar.rootView.notice = notice
    main.sidebarState.noticePose = notice.pose
    if let cue = notice.cue, preview || allowsMotion {
      guide.present(
        cue, in: main.window, sidebar: main.sidebarState, terminal: main.terminal,
        selected: main.selection, preview: preview)
    }
    guard !preview else { return }
    if case .recap(let day) = notice.event {
      // Do not consume a recap while Settings is key or preedit is active.
      displayedRecapDay = day
      main.workspace?.submit(.companionRecapShown(day))
    }
    noticeTask = Task { @MainActor [weak self] in
      do { try await Task.sleep(for: .seconds(5)) } catch { return }
      self?.dismissNotice()
    }
  }

  func openNotice() {
    guard let notice = main.titleBar.rootView.notice, let snapshot = main.snapshotValue else {
      return
    }
    dismissNotice()
    guard permitsNotice,
      CompanionNotice(notice.event, in: snapshot, now: main.titleClock()) == notice
    else { return }
    switch notice.event {
    case .waiting(let id), .finished(let id, _):
      if id == main.selection { main.sidebarState.revealSelection() }
      main.revealNotification(.init(session: id, subcall: nil))
    case .stalled(let id, let call):
      main.revealNotification(.init(session: id, subcall: call))
    case .low: main.toggleQuotas()
    case .rest, .recap: main.showCompanion()
    }
  }

  func locate() {
    guard let selected = main.selectedSession else { return }
    if allowsMotion,
      CACurrentMediaTime() - main.window.lastTerminalInput > 1,
      guide.present(
        .init(id: selected.id, project: selected.projectID, mood: .idle, locateInput: true),
        in: main.window, sidebar: main.sidebarState, terminal: main.terminal,
        selected: selected.id, drawer: main.subcallDrawer)
    {
      return
    }
    dismissNotice()
    main.revealProject(selected.projectID)
    main.sidebarState.revealSelection()
  }
}
