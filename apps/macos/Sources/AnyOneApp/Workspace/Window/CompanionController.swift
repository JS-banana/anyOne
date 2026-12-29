import AppKit

/// The companion's ambient behavior in the workspace window: the single flow
/// that resumes after a quiet second of input, and the sidebar notice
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
  private var resumeFlow: Task<Void, Never>?
  private var reading = false
  private var quietUntil = -Double.infinity
  private var lastCue: CompanionNotice?

  init(main: MainWindow) { self.main = main }

  var resumesFlow: Bool { resumeFlow != nil }

  var allowsMotion: Bool {
    let window = main.window
    return main.showsCompanion && main.companionMotion && !main.sidebarState.lowPower
      && window.isKeyWindow && main.isWindowVisible && !main.sidebar.isCollapsed
      && main.sidebarTarget == nil && !window.inLiveResize && window.attachedSheet == nil
      && main.snapshotValue?.appActive == true
      && !NSWorkspace.shared.accessibilityDisplayShouldReduceMotion
  }

  func stopFlow() {
    resumeFlow?.cancel()
    resumeFlow = nil
    guide.cancel()
    if main.sidebarState.animateFlow { main.sidebarState.animateFlow = false }
    if main.sidebarState.allowCompanionTransitions {
      main.sidebarState.allowCompanionTransitions = false
    }
  }

  // Only a running agent needs an ambient light. Resume it once after a
  // burst of input or scrolling, never from an idle polling timer.
  func updateFlow() {
    let sidebarState = main.sidebarState
    let wasReading = reading
    reading =
      !main.panels.open.isEmpty || main.subcallDrawer != nil || main.fileReading != nil
      || !main.findBar.isHidden
    if wasReading && !reading { quietUntil = CACurrentMediaTime() + 1 }
    guard allowsMotion, !reading, !main.window.draggingSelection else {
      stopFlow()
      return
    }
    // A project can be waiting and running at the same time. Use the
    // actual working list, never the highest-priority badge on the arc.
    let wait = max(main.window.lastTerminalInput + 1, quietUntil) - CACurrentMediaTime()
    let running = !sidebarState.content.activity.working.isEmpty
    if running && wait > 0 && resumeFlow == nil {
      resumeFlow = Task { @MainActor [weak self] in
        do { try await Task.sleep(for: .seconds(wait)) } catch { return }
        self?.resumeFlow = nil
        self?.updateFlow()
      }
    }
    // A large paste can outlast the quiet period. Wait for the last queued
    // event, even if the agent never emits another snapshot.
    let terminal = main.terminal
    if running && wait <= 0, let terminal, terminal.hasPendingInput {
      afterInputDrains(terminal)
    }
    let calm =
      wait <= 0 && terminal?.hasMarkedText() != true && terminal?.hasPendingInput != true
      && terminal?.confirmingPaste != true
    if sidebarState.allowCompanionTransitions != calm {
      sidebarState.allowCompanionTransitions = calm
    }
    let enabled = running && calm
    if sidebarState.animateFlow != enabled { sidebarState.animateFlow = enabled }
  }

  private func afterInputDrains(_ terminal: TerminalView) {
    terminal.onInputDrained = { [weak self] in
      self?.updateFlow()
      self?.retryRecap()
    }
  }

  private var permitsNotice: Bool {
    let window = main.window
    let terminal = main.terminal
    // Only the activity list may stay open; every other panel holds the user's attention.
    return main.hasVisibleCompanion && window.isKeyWindow
      && main.sidebarTarget == nil && !window.inLiveResize && window.attachedSheet == nil
      && main.snapshotValue?.appActive == true
      && main.panels.open.keys.allSatisfy { $0 == .activity }
      && main.fileReading == nil && main.subcallDrawer == nil && !window.draggingSelection
      && terminal?.hasMarkedText() != true && main.findBar.isHidden
      && terminal?.hasPendingInput != true && terminal?.confirmingPaste != true
  }

  func dismissNotice() {
    noticeRevision &+= 1
    noticeTask?.cancel()
    noticeTask = nil
    if let notice = main.sidebarState.notice {
      main.sidebarState.notice = nil
      if notice.quotaExpiresAt != nil { main.scheduleExpiration() }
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
    if let notice = main.sidebarState.notice,
      !permitsNotice
        || CompanionNotice(notice.event, in: snapshot, now: main.clock())
          != notice
    {
      dismissNotice()
    }
    // Consume edges even when the window cannot present them. A later
    // refresh must not resurrect a cue missed during preedit or reading.
    if let previous = lastCue,
      CompanionNotice(previous.event, in: snapshot, now: main.clock()) != previous
        || (previous.event == .rest && snapshot.companionEvent != .rest)
    {
      lastCue = nil
    }
    guard let event = snapshot.companionEvent,
      let notice = CompanionNotice(event, in: snapshot, now: main.clock())
    else { return }
    if case .recap(let day) = event {
      guard main.companionReminders.recap, displayedRecapDay != day, main.hasVisibleCompanion,
        main.window.isKeyWindow, main.sidebarTarget == nil
      else { return }
    } else {
      guard notice != lastCue else { return }
      lastCue = notice
      guard permitsNotice else { return }
      // Nearby arrivals still update the static badges. Don't start
      // another journey in the middle of the existing one.
      if notice.cue != nil, guide.current != nil { return }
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
        self.afterInputDrains(terminal)
        return
      }
      guard self.permitsNotice else { return }
      let show: @MainActor @Sendable () -> Void = { [weak self] in
        guard let self, self.noticeRevision == revision, self.permitsNotice,
          let latest = self.main.snapshotValue,
          CompanionNotice(event, in: latest, now: self.main.clock()) == notice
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
    main.sidebarState.notice = notice
    if notice.quotaExpiresAt != nil { main.scheduleExpiration() }
    if let cue = notice.cue, preview || (allowsMotion && !reading) {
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

  func openNotice(_ notice: CompanionNotice) {
    guard main.sidebarState.notice == notice, let snapshot = main.snapshotValue else {
      return
    }
    dismissNotice()
    guard permitsNotice,
      CompanionNotice(notice.event, in: snapshot, now: main.clock()) == notice
    else { return }
    switch notice.event {
    case .waiting, .finished, .stalled:
      guard let target = notice.target else { return }
      if target.subcall == nil, target.session == main.selection {
        main.sidebarState.revealSelection()
      }
      if main.workspace != nil {
        main.visitNotification(target) { _ in }
      } else {
        main.revealNotification(target)
      }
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
