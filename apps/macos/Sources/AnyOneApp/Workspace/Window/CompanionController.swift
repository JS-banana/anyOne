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
  // Waking a display does not necessarily reactivate the login session.
  // Keep each independent reason until its matching system notification.
  static let wakeSignals: [Notification.Name: Notification.Name] = [
    NSWorkspace.didWakeNotification: NSWorkspace.willSleepNotification,
    NSWorkspace.screensDidWakeNotification: NSWorkspace.screensDidSleepNotification,
    NSWorkspace.sessionDidBecomeActiveNotification: NSWorkspace.sessionDidResignActiveNotification,
  ]
  private var holds = Set<Notification.Name>()

  func availabilityChanged(_ name: Notification.Name) {
    if let reason = Self.wakeSignals[name] {
      guard holds.remove(reason) != nil, holds.isEmpty else { return }
      updateFlow()
      retryRecap()
    } else if Self.wakeSignals.values.contains(name) {
      holds.insert(name)
      dismissNotice()
      stopFlow()
    }
  }

  init(main: MainWindow) { self.main = main }

  var resumesFlow: Bool { resumeFlow != nil }

  private var readingHistory: Bool {
    guard let view = main.terminal, !view.isHiddenOrHasHiddenAncestor else { return false }
    return view.cursor?.atLiveEdge == false
  }

  var allowsMotion: Bool {
    let window = main.window
    return holds.isEmpty && main.showsCompanion && main.companionMotion
      && !main.sidebarState.lowPower
      && window.isKeyWindow && main.isWindowVisible && !main.sidebar.isCollapsed
      && main.sidebarTarget == nil && !window.inLiveResize && window.attachedSheet == nil
      && main.snapshotValue?.appActive == true
      && !NSWorkspace.shared.accessibilityDisplayShouldReduceMotion
  }

  func stopFlow() {
    resumeFlow?.cancel()
    resumeFlow = nil
    guide.cancel()
    main.sidebarState.companion?.cancelPlayback()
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
      || !main.findBar.isHidden || readingHistory
    if wasReading && !reading { quietUntil = CACurrentMediaTime() + 1 }
    if reading && sidebarState.notice != nil && !permitsNotice { dismissNotice() }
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
    if !calm { sidebarState.companion?.cancelPlayback() }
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
    return holds.isEmpty && !readingHistory && main.hasVisibleCompanion && window.isKeyWindow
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
      main.sidebarState.companion?.cancelPlayback()
      main.sidebarState.notice = nil
      if notice.quotaExpiresAt != nil { main.scheduleExpiration() }
    }
    guide.cancel()
  }

  // Only a recap is retryable. Other notices belong to their original event.
  func retryRecap() {
    guard holds.isEmpty, main.showsCompanion, main.companionReminders.recap,
      let snapshot = main.snapshotValue,
      case .recap(let day) = snapshot.companionEvent, displayedRecapDay != day
    else { return }
    update(snapshot)
  }

  private func playWhenSafe(_ action: CompanionAction) {
    let state = main.sidebarState
    guard let stage = state.companion else { return }
    guard let terminal = main.terminal, terminal.hasUsableWorkspaceBinding else {
      stage.play(action)
      return
    }
    // Use the terminal's existing queued live-edge and selection check.
    // An offer belongs to the original projection and never waits for a
    // selection to clear. New input and binding changes cancel it too.
    let content = state.content
    let revision = noticeRevision
    terminal.whenSafeToPresent { [weak self, weak stage] in
      guard let self, let stage, self.noticeRevision == revision else { return }
      let latest = self.main.sidebarState
      guard latest.companion === stage, latest.allowCompanionTransitions,
        latest.notice == nil, latest.content == content, self.canInteract
      else { return }
      stage.play(action)
    }
  }

  func update(_ snapshot: WorkspaceSnapshot, previous: WorkspaceSidebarContent? = nil) {
    let state = main.sidebarState
    if let previous, state.content != previous, state.notice == nil {
      if state.content.companionPose != previous.companionPose {
        state.companion?.cancelPlayback()
      }
      if snapshot.companionEvent == nil, state.allowCompanionTransitions,
        let action = state.content.action(since: previous)
      {
        playWhenSafe(action)
      }
    }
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
      guard holds.isEmpty, main.companionReminders.recap, displayedRecapDay != day,
        main.hasVisibleCompanion,
        main.window.isKeyWindow, main.sidebarTarget == nil
      else { return }
    } else {
      guard notice != lastCue else { return }
      lastCue = notice
      guard permitsNotice else { return }
      // Nearby arrivals still update the static badges. Don't start
      // another journey in the middle of the existing one.
      if notice.cue != nil, let current = guide.current,
        current.mood == .waiting || notice.pose != .waiting
      {
        return
      }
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
    let state = main.sidebarState
    state.notice = notice
    if let dock = state.companion {
      dock.cancelPlayback()
      dock.display(
        notice.pose, lane: CompanionLane(notice, content: state.content, width: dock.bounds.width),
        contrast: dock.artwork?.contrast ?? false)
      if !preview && allowsMotion && !reading { dock.play(notice.action) }
    }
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

  var canInteract: Bool {
    allowsMotion && permitsNotice && main.panels.open.isEmpty
      && CACurrentMediaTime() - main.window.lastTerminalInput > 1
  }

  func stroll() {
    guard let dock = main.sidebarState.companion else { return }
    if dock.isWandering {
      dock.cancelPlayback()
      return
    }
    guard canInteract, main.sidebarState.notice == nil else { return }
    dock.wander()
  }

  func point(to project: Int64) {
    guard canInteract, let dock = main.sidebarState.companion,
      let x = main.sidebarState.content.lamp(project, width: dock.bounds.width)
    else { return }
    dock.play(.find, targetX: x)
  }

  func locate() {
    guard let selected = main.selectedSession else { return }
    if allowsMotion, main.fileReading == nil, main.findBar.isHidden,
      CACurrentMediaTime() - main.window.lastTerminalInput > 1,
      guide.present(
        .init(id: selected.id, project: selected.projectID, mood: .idle, locateInput: true),
        in: main.window, sidebar: main.sidebarState, terminal: main.terminal,
        selected: selected.id, drawer: main.subcallDrawer)
    {
      point(to: selected.projectID)
      return
    }
    dismissNotice()
    main.revealProject(selected.projectID)
    main.sidebarState.revealSelection()
    point(to: selected.projectID)
  }
}
