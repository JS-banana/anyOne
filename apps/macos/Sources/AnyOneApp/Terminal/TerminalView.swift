import AppKit
import CAnyoneCore
import QuartzCore
import os

@MainActor
final class TerminalView: NSView {
  private let launch: TerminalLaunch?
  private let workspace: WorkspaceRuntime?
  private var workspaceObserver: UUID?
  private var workspaceSelection: UUID?
  private var selectedSnapshotCoreID: UInt64?
  private var focusRevision: UInt64 = 0
  private var focusFailed = false
  var onFocusFailure: ((UUID, WorkspaceError) -> Void)?
  var onBecomeFirstResponder: (() -> Void)?
  var onWorkspaceStatusChanged: (() -> Void)?
  private(set) var sessionNotice: TerminalNotice?
  private var inputNoticeReset: Task<Void, Never>?
  private(set) var workspaceFailure: String?
  private var workspaceVisible: UUID?
  private var boundCoreID: UInt64?
  private(set) var bindingRevision: UInt64 = 0
  private struct ReadingFrame {
    let coreID: UInt64
    let version: UInt64
    let binding: UInt64
    // Keep the acknowledged identity until cancellation so a repeated
    // workspace snapshot cannot request another presentation of this event.
    var presented: (@MainActor @Sendable () -> Void)?
    // A retry of this same event must never accept its old drawable.
    var attempt: UUID?
    var retried = false
  }
  private var readingFrame: ReadingFrame?
  private var surfaceAttached = false
  private let daemonURL: URL?
  private let home: URL?
  private let atlasLimits: TerminalRenderer.AtlasLimits
  private var worker: LiveTerminal?
  private var link: CADisplayLink?
  private var timer: Timer?
  private var surface: TerminalSurfaceSize?
  private(set) var terminalStyle: TerminalStyle?
  private(set) var fontSize = TerminalFont.standard
  private var requestedFont = TerminalFont.standard
  private var zoomTask: Task<Void, Never>?
  private var reflowTask: Task<Void, Never>?
  private var reflowSize: TerminalSurfaceSize?
  private var reflowIDs: Set<UInt64> = []
  private var visible = false
  var coveredByDetails = false {
    didSet { if coveredByDetails != oldValue { refreshSurface() } }
  }
  private var ready = false
  private var rendering = false
  private(set) var wantsFrame = false
  private var forceFrame = false
  private var retriedMissingSurface = false
  private var stopped = false
  private var disconnected = false
  private(set) var failed = false
  private var errorLabel: NSTextField?
  private let frameCover: NSView?
  var isWorkspaceFrameCovered: Bool { frameCover?.isHidden == false }
  private var ticks = 0
  private let trace =
    getenv("ANYONE_TRACE_DISPLAY_LINK").map { String(cString: $0) == "1" } ?? false
  let logger = Log.terminalDisplayLink
  // "Bind to first frame" interval. It becomes armed once updateWorkspaceBinding
  // switches the render binding; only a frame of that binding ends it.
  private var bindSignpost: OSSignpostIntervalState?
  private var bindSignpostRevision: UInt64?

  struct KeyInterpretation {
    var usedMarkedText: Bool
    var commits: [String] = []
  }
  var interpreting: KeyInterpretation?
  var pressedKeys: [UInt16: TerminalKey] = [:]
  var heldKeys = Set<UInt16>()
  var optionAsAlt = UInt32(AnyoneAltBoth.rawValue)
  var marked = NSAttributedString(string: "")
  var markedSelection = NSRange(location: 0, length: 0)
  let preedit = TerminalPreedit(frame: .zero)
  var cursor: TerminalCursorGeometry?
  var mouseMode = TerminalMouseMode()
  var mouseShiftHeld = false
  var motionTracking: NSTrackingArea?
  var queuedMousePresses: [UInt32: QueuedMousePress] = [:]
  var heldButtons: [UInt32: AnyoneMouseEvent] = [:]
  var onReadingFocusChanged: (() -> Void)?
  var inputFocused = false {
    didSet {
      if !inputFocused { cancelReadingFrame() }
      if oldValue != inputFocused { onReadingFocusChanged?() }
    }
  }
  var inputSession: TerminalInputSession?
  weak var findBar: TerminalFindBar?
  private var readOnlyOutput = false
  var acceptsWrites: Bool {
    !readOnlyOutput && !disconnected && !stopped && !failed
      && (workspace == nil || inputSession != nil)
  }
  var hasUsableWorkspaceBinding: Bool {
    ready && inputSession != nil && !disconnected && !stopped && !failed
  }
  private let pasteQueue = DispatchQueue(
    label: "anyone.paste", qos: .utility, autoreleaseFrequency: .workItem)
  private var pendingInput = 0
  var hasPendingInput: Bool { pendingInput != 0 }
  var onInputDrained: (() -> Void)?
  private var interactionRevision: UInt64 = 0
  private var quietAfter: TimeInterval = 0

  func noteInteraction(submitted: Bool = false) {
    (window as? WorkspaceWindow)?.noteWorkspaceInteraction()
    interactionRevision &+= 1
    quietAfter = submitted ? 0 : ProcessInfo.processInfo.systemUptime + 1
  }

  var acceptsAutomaticDetails: Bool {
    inputFocused && hasUsableWorkspaceBinding && !hasMarkedText() && !confirmingPaste
      && !hasPendingInput && pressedKeys.isEmpty && queuedMousePresses.isEmpty
      && NSEvent.pressedMouseButtons == 0 && window?.firstResponder === self
      && !isHiddenOrHasHiddenAncestor && ProcessInfo.processInfo.systemUptime >= quietAfter
  }

  // Order the live-edge and selection query after queued input. A new key,
  // gesture or binding between submission and delivery cancels this offer.
  func whenSafeToPresent(_ action: @escaping @MainActor @Sendable () -> Void) {
    guard acceptsAutomaticDetails, let input = inputSession else { return }
    let current = bindingRevision
    let revision = interactionRevision
    pasteQueue.async { [weak self] in
      guard input.atLiveEdgeWithoutSelection() else { return }
      DispatchQueue.main.async {
        guard let self, self.bindingRevision == current, self.interactionRevision == revision,
          self.inputSession?.id == input.id, self.acceptsAutomaticDetails
        else { return }
        action()
      }
    }
  }
  var confirmingPaste = false
  var sendInput: (TerminalInputEvent) -> Void = { _ in }
  var preeditVisible: Bool { !preedit.isHidden }

  convenience init(
    argv: [String], cwd: String? = nil, daemonURL: URL? = nil, home: URL? = nil,
    atlasLimits: TerminalRenderer.AtlasLimits = .standard
  ) {
    self.init(
      launch: .spawn(argv, cwd: cwd), daemonURL: daemonURL, home: home, atlasLimits: atlasLimits)
  }

  convenience init(
    launch: TerminalLaunch, daemonURL: URL? = nil, home: URL? = nil,
    atlasLimits: TerminalRenderer.AtlasLimits = .standard
  ) {
    self.init(
      launch: launch, workspace: nil, daemonURL: daemonURL, home: home, atlasLimits: atlasLimits)
  }

  convenience init(workspace: WorkspaceRuntime) {
    self.init(launch: nil, workspace: workspace, daemonURL: nil, home: nil, atlasLimits: .standard)
    workspaceObserver = workspace.observe { [weak self] _ in self?.updateWorkspaceBinding() }
    workspace.terminalEvent = { [weak self] in self?.receiveWorkspaceIO($0) }
  }

  private init(
    launch: TerminalLaunch?, workspace: WorkspaceRuntime?, daemonURL: URL?, home: URL?,
    atlasLimits: TerminalRenderer.AtlasLimits
  ) {
    self.launch = launch
    self.workspace = workspace
    self.daemonURL = daemonURL
    self.home = home
    self.atlasLimits = atlasLimits
    frameCover = workspace.map { _ in NSView() }
    super.init(frame: .zero)
    wantsLayer = true
    // Cover the last drawable instead of hiding the Metal layer, which
    // still needs to acquire and present the next session's first drawable.
    if let frameCover {
      frameCover.frame = bounds
      frameCover.autoresizingMask = [.width, .height]
      frameCover.wantsLayer = true
      frameCover.layer?.backgroundColor = Theme.solid(TerminalStyle().colors.background).cgColor
      addSubview(frameCover)
    }
    registerForDraggedTypes(TerminalPaste.dragTypes)
    preedit.isHidden = true
    addSubview(preedit)
  }

  required init?(coder: NSCoder) { nil }

  override func makeBackingLayer() -> CALayer {
    let layer = CAMetalLayer()
    layer.colorspace = CGColorSpace(name: CGColorSpace.sRGB)
    layer.pixelFormat = TerminalRenderer.pixelFormat
    return layer
  }

  private var metalLayer: CAMetalLayer { layer as! CAMetalLayer }

  override func viewDidMoveToWindow() {
    super.viewDidMoveToWindow()
    let center = NotificationCenter.default
    center.removeObserver(self)
    link?.invalidate()
    link = nil
    if let window, !stopped, !failed {
      for name in [
        NSWindow.didChangeOcclusionStateNotification,
        NSWindow.didBecomeKeyNotification, NSWindow.didResignKeyNotification,
      ] {
        center.addObserver(self, selector: #selector(windowChanged(_:)), name: name, object: window)
      }
      let link = displayLink(target: self, selector: #selector(tick(_:)))
      link.isPaused = true
      link.add(to: .main, forMode: .common)
      self.link = link
    }
    refreshSurface()
    updateInputFocus()
    if ready, visible, wantsFrame, !rendering { link?.isPaused = false }
  }

  override func layout() {
    super.layout()
    refreshSurface()
    if hasMarkedText() { updatePreedit() }
  }

  override func viewDidChangeBackingProperties() {
    super.viewDidChangeBackingProperties()
    refreshSurface()
  }

  override func viewDidHide() {
    super.viewDidHide()
    refreshSurface()
  }

  override func viewDidUnhide() {
    super.viewDidUnhide()
    refreshSurface()
  }

  @objc private func windowChanged(_ notification: Notification) {
    refreshSurface()
    if notification.name != NSWindow.didChangeOcclusionStateNotification { updateInputFocus() }
  }

  func setTerminalStyle(_ style: TerminalStyle) {
    guard !stopped, !failed, terminalStyle != style else { return }
    terminalStyle = style
    frameCover?.layer?.backgroundColor = Theme.solid(style.colors.background).cgColor
    if let runtime = workspace?.terminalRuntime {
      // Queued once per workspace, including hidden sessions and a window
      // with no selected terminal. The worker signals dirty only for visible cells.
      style.apply(to: runtime)
    } else {
      worker?.applyStandaloneStyle(style)
    }
  }

  // Merge fast key repeats into a single visible update per interval. A
  // reset within that interval can cancel an unnecessary atlas rebuild.
  func setFontSize(_ value: TerminalFont) {
    guard !stopped, !failed, value != requestedFont else { return }
    requestedFont = value
    if worker == nil {
      applyFontSize()
      return
    }
    guard zoomTask == nil else { return }
    zoomTask = Task { [weak self] in
      try? await Task.sleep(for: .milliseconds(40))
      guard !Task.isCancelled else { return }
      self?.applyFontSize()
    }
  }

  private func applyFontSize() {
    zoomTask = nil
    guard !stopped, !failed, fontSize != requestedFont else { return }
    fontSize = requestedFont
    if let surface { updateSurface(surface, attached: surfaceAttached, showing: visible) }
  }

  private func refreshSurface() {
    guard !stopped, !failed else { return }
    let scale = window?.backingScaleFactor ?? 1
    let size = TerminalSurfaceSize(
      width: Int((bounds.width * scale).rounded()), height: Int((bounds.height * scale).rounded()),
      scale: scale)
    let attached = window != nil && size.width > 0 && size.height > 0
    let showing =
      attached && !coveredByDetails && window?.occlusionState.contains(.visible) == true
      && !isHiddenOrHasHiddenAncestor
    updateSurface(size, attached: attached, showing: showing)
  }

  func updateSurface(_ viewport: TerminalSurfaceSize, attached: Bool, showing: Bool) {
    guard !stopped, !failed else { return }
    var size = viewport
    size.fontSize = fontSize
    guard surface != size || visible != showing || surfaceAttached != attached else { return }
    if !showing || !attached {
      cancelReadingFrame()
    } else {
      // Resizing invalidates the drawable, even if the view later returns
      // to its old dimensions. The regular resize draw can take over.
      readingFrame?.attempt = nil
    }
    if surface != size { findBar?.outputChanged() }
    surfaceAttached = attached
    surface = size
    visible = showing
    if size.width > 0, size.height > 0 {
      metalLayer.contentsScale = size.scale
      metalLayer.drawableSize = CGSize(width: size.width, height: size.height)
    }
    worker?.update(size, visible: showing)
    if workspace != nil {
      updateWorkspaceBinding()
    } else if let launch, attached, worker == nil {
      start(launch, size: size)
    }
    if showing {
      wake(force: true)
    } else {
      timer?.invalidate()
      timer = nil
      link?.isPaused = true
    }
  }

  private func start(_ launch: TerminalLaunch, size: TerminalSurfaceSize) {
    let worker = LiveTerminal()
    self.worker = worker
    let revision = bindingRevision
    worker.start(
      launch, size: size, visible: visible, style: terminalStyle ?? TerminalStyle(),
      events: TerminalEvents(
        dirty: { [weak self] in self?.outputChanged() },
        mouseMode: { [weak self] _, mode in
          guard let self, !self.stopped, !self.failed, !self.disconnected else { return }
          self.setMouseMode(mode)
        },
        notice: { [weak self] _, notice in self?.showNotice(notice) }),
      daemonURL: daemonURL, home: home, atlasLimits: atlasLimits
    ) { [weak self] started in
      guard let self, !self.stopped, !self.failed else { return }
      switch started {
      case .success(let (device, input)):
        self.metalLayer.device = device
        if self.workspace == nil { self.bindInput(input) }
        self.finishBinding(revision: revision)
      case .failure(let error):
        self.showError((error as? TerminalSessionError)?.attachMessage ?? "无法启动或渲染终端")
      }
    }
  }

  enum Recovery { case never, ifNeeded, confirmed, alreadyFocused }

  /// Select a workspace session. Focus requests attachment; do not bind until
  /// a snapshot supplies a core ID. This view owns the one visible terminal.
  func bind(to uuid: UUID?, recovery: Recovery = .never) {
    guard let workspace, !stopped, !failed else { return }
    endBindSignpost("superseded")
    if uuid != nil {
      bindSignpost = Log.terminalSignposter.beginInterval("BindToFirstFrame")
    }
    if workspaceSelection != uuid {
      cancelReadingFrame()
      selectedSnapshotCoreID = nil
      setSessionNotice(nil)
    } else if focusFailed {
      clearNoticeLabel()
    }
    workspaceSelection = uuid
    focusFailed = false
    focusRevision &+= 1
    let attempt = focusRevision
    updateWorkspaceBinding(switching: true)
    guard let uuid, recovery != .alreadyFocused else { return }
    let command: WorkspaceRuntime.Command =
      recovery == .confirmed
      ? .confirmRecovery(uuid) : .focus(uuid, recoverIfDormant: recovery == .ifNeeded)
    workspace.submit(command) {
      [weak self] result in
      guard let self, !self.stopped, !self.failed,
        attempt == self.focusRevision, uuid == self.workspaceSelection,
        case .failure(let error) = result
      else { return }
      self.focusFailed = true
      self.endBindSignpost("focus failed")
      self.updateWorkspaceBinding()
      if self.onWorkspaceStatusChanged == nil {
        self.setNoticeLabel(Self.focusErrorMessage(error))
      }
      self.onFocusFailure?(uuid, error)
    }
  }

  private static func focusErrorMessage(_ error: WorkspaceError) -> String {
    switch error.status {
    case AnyoneWorkspaceNotFound.rawValue, AnyoneUnknownSession.rawValue: "会话不存在或已关闭"
    case AnyoneWorkspaceDetached.rawValue, AnyoneDaemonIncompatible.rawValue,
      AnyoneOldProcessRunning.rawValue, AnyoneOldProcessUnavailable.rawValue,
      AnyoneRecoveryCwdUnavailable.rawValue, AnyoneDaemonUpdating.rawValue:
      error.message
    default: "无法打开会话（状态码 \(error.status)）"
    }
  }

  // Only attached sessions have runtime IDs. A zoom never sends focus or
  // attach requests. Delay the background work until the key burst settles,
  // then enqueue one resize at a time without allocating any renderers.
  private func updateBackgroundGrids(_ workspace: WorkspaceRuntime) {
    guard let size = surface, surfaceAttached, size.width > 0, size.height > 0 else {
      reflowTask?.cancel()
      reflowTask = nil
      reflowSize = nil
      reflowIDs = []
      return
    }
    // A daemon can still have the previous launch's grid, even when the
    // current launch uses the default size and no zoom key was pressed.
    guard let sessions = workspace.snapshot?.sessions else { return }
    let ids = Set(
      sessions.compactMap {
        !$0.displaced && WorkspacePresentation.isLive($0) ? $0.coreID : nil
      })
    let layoutChanged = reflowSize?.fontSize != size.fontSize || reflowSize?.scale != size.scale
    let resizing = reflowTask != nil && reflowSize != size
    guard layoutChanged || resizing || ids != reflowIDs else { return }
    reflowTask?.cancel()
    reflowTask = nil
    reflowIDs = ids
    reflowSize = size
    guard !ids.isEmpty else { return }
    reflowTask = Task { [weak self] in
      try? await Task.sleep(for: .milliseconds(150))
      guard !Task.isCancelled else { return }
      let metrics = await onUtility {
        TerminalFonts(scale: size.scale, size: size.fontSize).metrics
      }
      let grid = size.grid(metrics)
      for id in ids.sorted() {
        guard !Task.isCancelled, let self, !self.stopped, !self.failed,
          let runtime = self.workspace?.terminalRuntime
        else { return }
        if id == self.boundCoreID { continue }
        // The C entry point only enqueues. The renderer owns the selected
        // ID, including a selection that changed while this task slept.
        withExtendedLifetime(runtime) {
          _ = anyone_session_resize(
            runtime.raw, id, grid.cols, grid.rows, UInt16(metrics.width), UInt16(metrics.height))
        }
        try? await Task.sleep(for: .milliseconds(24))
      }
      if !Task.isCancelled { self?.reflowTask = nil }
    }
  }

  private func updateWorkspaceBinding(switching: Bool = false) {
    guard let workspace, !stopped, !failed else { return }
    updateBackgroundGrids(workspace)
    let session = workspace.snapshot?.sessions.first { $0.id == workspaceSelection }
    let previousCoreID = selectedSnapshotCoreID
    selectedSnapshotCoreID = session?.coreID
    // A transport failure can remove the ID before its IO notice reaches the view.
    if let session, WorkspacePresentation.isLive(session), !session.displaced,
      previousCoreID != nil, session.coreID == nil
    {
      showNotice(.disconnected)
    }
    let coreID = surfaceAttached && !focusFailed ? session?.coreID : nil
    let shown = visible && coreID != nil ? session?.id : nil
    if workspaceVisible != shown {
      if let old = workspaceVisible { workspace.submit(.setVisible(old, false)) }
      if let shown { workspace.submit(.setVisible(shown, true)) }
      workspaceVisible = shown
    }
    let retained = session.map { !WorkspacePresentation.isLive($0) } ?? false
    guard coreID != boundCoreID else {
      // Already showing this session: no rebind, so no first frame to wait for.
      // A snapshot refresh while an armed binding awaits its frame keeps it.
      if coreID != nil, bindSignpostRevision == nil { endBindSignpost("already bound") }
      if readOnlyOutput != retained {
        readOnlyOutput = retained
        if retained { resetInputState() }
        // Restore the primary grid once. Scrolling and selection stay local.
        wake(force: true)
      }
      return
    }
    // When both sessions are resident and the worker is idle, enqueue
    // rebind and paint together. Both run in order on the same render
    // queue. Cold starts and asynchronous attachment still wait for ready.
    let queueFrame =
      switching && ready && !rendering && visible && window != nil
      && !disconnected && !readOnlyOutput && !retained && !focusFailed && coreID != nil
      && session?.displaced == false
    cancelReadingFrame()
    frameCover?.isHidden = false
    releaseTerminalFocus(reportBlur: inputFocused)
    stopInput()
    readOnlyOutput = retained
    cursor = nil
    let displaced = session?.displaced == true
    disconnected = displaced || (coreID == nil && sessionNotice == .disconnected)
    if displaced { setSessionNotice(.detached) }
    optionAsAlt = session?.optionAsAlt ?? UInt32(AnyoneAltBoth.rawValue)
    boundCoreID = coreID
    bindingRevision &+= 1
    if bindSignpost != nil, coreID != nil { bindSignpostRevision = bindingRevision }
    ready = false
    link?.isPaused = true
    // A resident core ID already identifies the input endpoint. Queue focus
    // behind the old releases now, independently of the render queue.
    if let coreID, let runtime = workspace.terminalRuntime, !disconnected {
      bindInput(TerminalInputSession(runtime: runtime, id: coreID))
      setMouseMode(workspace.mouseModes[coreID] ?? TerminalMouseMode())
    }
    if let worker {
      let revision = bindingRevision
      if queueFrame {
        worker.rebind(to: coreID)
        finishBinding(revision: revision)
      } else {
        worker.rebind(to: coreID) { [weak self] in
          self?.finishBinding(revision: revision)
        }
      }
    } else if let coreID, let surface, let runtime = workspace.terminalRuntime {
      start(.workspace(runtime, coreID), size: surface)
    }
  }

  private func endBindSignpost(_ outcome: StaticString) {
    guard let state = bindSignpost else { return }
    Log.terminalSignposter.endInterval("BindToFirstFrame", state, "\(outcome)")
    bindSignpost = nil
    bindSignpostRevision = nil
  }

  private func finishBinding(revision: UInt64) {
    guard !stopped, !failed, revision == bindingRevision else { return }
    ready = true
    if !disconnected, sessionNotice == .disconnected || sessionNotice == .detached {
      setSessionNotice(nil)
    }
    onWorkspaceStatusChanged?()
    wake(force: true)
    drawWorkspaceFirstFrame()
  }

  private func drawWorkspaceFirstFrame() {
    // Don't add a full refresh interval to the switch. This only requests
    // encoding; it doesn't bypass the drawable/presentation clock.
    if workspace != nil, window != nil, ready, visible, forceFrame, !rendering {
      link?.isPaused = true
      requestFrame()
    }
  }

  private func receiveWorkspaceIO(_ event: WorkspaceIO.Event) {
    guard !stopped, !failed else { return }
    switch event {
    case .dirty:
      outputChanged()
    case .mouseMode(let id, let mode):
      if id == boundCoreID && !disconnected { setMouseMode(mode) }
    case .notice(let id, let notice):
      if id == boundCoreID || notice == .runtimeFailed { showNotice(notice) }
    }
  }

  private func outputChanged() {
    findBar?.outputChanged()
    // Submit the first frame after idle without waiting for a display tick.
    // The existing follow-up probe coalesces a burst on the display link.
    guard ready, visible, !rendering, !wantsFrame, !retriedMissingSurface, let link else {
      wake()
      return
    }
    timer?.invalidate()
    timer = nil
    link.isPaused = true
    requestFrame()
  }

  func wake(force: Bool = false) {
    guard !stopped, !failed else { return }
    if force { retriedMissingSurface = false }
    wantsFrame = true
    forceFrame = forceFrame || force
    timer?.invalidate()
    timer = nil
    if ready, visible, !rendering { link?.isPaused = false }
  }

  func scrollToBottom() {
    guard let input = inputSession else { return }
    enqueueInput { [weak self] in
      guard let runtime = input.runtime else { return }
      withExtendedLifetime(runtime) {
        _ = anyone_session_scroll_to_bottom(runtime.raw, input.id)
      }
      DispatchQueue.main.async {
        guard let self, self.inputSession?.id == input.id else { return }
        self.wake(force: true)
      }
    }
  }

  private static let blinkHalfPeriod: CFTimeInterval = 0.5

  @objc private func tick(_ link: CADisplayLink) {
    ticks += 1
    if trace { logger.notice("tick count=\(self.ticks, privacy: .public)") }
    link.isPaused = true  // At most one render request in flight.
    requestFrame()
  }

  func requestReadingFrame(
    coreID: UInt64, version: UInt64, presented: @escaping @MainActor @Sendable () -> Void
  ) {
    guard canRead(coreID) else { return }
    if let frame = readingFrame, frame.coreID == coreID, frame.version == version,
      frame.binding == bindingRevision
    {
      return
    }
    readingFrame = ReadingFrame(
      coreID: coreID, version: version, binding: bindingRevision, presented: presented)
    wake()
  }

  func cancelReadingFrame() { readingFrame = nil }

  private func canRead(_ coreID: UInt64) -> Bool {
    boundCoreID == coreID && inputSession?.id == coreID && inputFocused
      && visible && surfaceAttached && !coveredByDetails && !isHiddenOrHasHiddenAncestor
      && !failed && !stopped && !disconnected && !focusFailed && cursor?.atLiveEdge != false
  }

  private func beginReadingFrame() -> LiveTerminal.Reading? {
    // The first submission removes the binding cover. Its normal follow-up
    // draw can prove visibility without delaying the first frame or input.
    guard let frame = readingFrame, frame.presented != nil, frame.attempt == nil,
      frame.binding == bindingRevision, canRead(frame.coreID), !isWorkspaceFrameCovered
    else { return nil }
    let attempt = UUID()
    readingFrame?.attempt = attempt
    return (
      frame.coreID,
      { [weak self] time in
        DispatchQueue.main.async { [weak self] in
          guard let self, let current = self.readingFrame, current.attempt == attempt else {
            return
          }
          guard current.binding == self.bindingRevision,
            self.canRead(current.coreID), self.ready, !self.isWorkspaceFrameCovered
          else {
            self.cancelReadingFrame()
            return
          }
          self.readingFrame?.attempt = nil
          guard time.isFinite && time > 0 else {
            // A skipped drawable may be the last one before the PTY goes
            // idle. Make one more attempt, never spin on a hidden surface.
            if current.retried {
              self.cancelReadingFrame()
            } else {
              self.readingFrame?.retried = true
              self.wake()
            }
            return
          }
          self.readingFrame?.presented = nil
          current.presented?()
        }
      }
    )
  }

  // WindowServer can drop the first drawable even when the command buffer
  // completes. A quiet shell may have no further output to wake the renderer.
  // Observe only the covered submission. Its retry is already uncovered,
  // so a second drop or a missing callback cannot start a redraw loop.
  private func observingFirstFrame(
    _ acquire: @escaping @Sendable () -> TerminalRenderer.Surface?
  ) -> @Sendable () -> TerminalRenderer.Surface? {
    guard isWorkspaceFrameCovered else { return acquire }
    let binding = bindingRevision
    let size = surface
    let report: TerminalRenderer.Presentation = { [weak self] time in
      guard !time.isFinite || time <= 0 else { return }
      // A second immediate submission can be skipped by the same window
      // activation. Only delay recovery, never the first draw or real input.
      DispatchQueue.main.asyncAfter(deadline: .now() + .milliseconds(50)) { [weak self] in
        guard let self, self.bindingRevision == binding, self.surface == size,
          self.ready, self.visible, !self.stopped, !self.failed
        else { return }
        self.wake(force: true)
      }
    }
    return {
      guard let target = acquire() else { return nil }
      guard let present = target.present else { return target }
      return TerminalRenderer.Surface(texture: target.texture) { command, receipt in
        present(command) { time in
          receipt?(time)
          report(time)
        }
      }
    }
  }

  func requestFrame(
    completed: (@MainActor @Sendable (TerminalRenderer.Outcome?) -> Void)? = nil,
    surface: (@Sendable () -> TerminalRenderer.Surface?)? = nil
  ) {
    guard ready, visible, !rendering, !failed, !stopped, let worker else {
      completed?(nil)
      return
    }
    rendering = true
    wantsFrame = false
    let force = forceFrame
    forceFrame = false
    let phase = Int(CACurrentMediaTime() / Self.blinkHalfPeriod)
    let source = DrawableSource(layer: metalLayer)
    let revision = bindingRevision
    let submittedSurface = self.surface
    let reading = beginReadingFrame()
    let attempt = reading == nil ? nil : readingFrame?.attempt
    worker.draw(
      surface: observingFirstFrame(surface ?? { source.acquire() }), focused: inputFocused,
      blinkPhase: phase % 2 == 0, suppressCursor: readOnlyOutput || hasMarkedText(),
      force: force, reading: reading
    ) {
      [weak self] result, registered in
      guard let self else {
        completed?(nil)
        return
      }
      if !registered, let attempt, self.readingFrame?.attempt == attempt {
        // A missing drawable or a cached repaint during a VT hold can retry
        // on the next regular wake. Submission alone never confirms reading.
        self.readingFrame?.attempt = nil
      }
      if revision == self.bindingRevision, submittedSurface == self.surface {
        self.didDraw(result, phase: phase)
        completed?(result)
      } else {
        completed?(nil)
        self.rendering = false
        self.wake()
        self.drawWorkspaceFirstFrame()
      }
    }
  }

  func renderIdentity() async -> (ObjectIdentifier, UInt64)? {
    await worker?.renderIdentity()
  }

  private func didDraw(_ result: TerminalRenderer.Outcome?, phase: Int) {
    rendering = false
    guard !stopped, !failed else { return }
    guard let result else {
      showError()
      return
    }
    guard visible else { return }
    if case .submitted(let cursor) = result {
      if bindSignpostRevision == bindingRevision { endBindSignpost("first frame") }
      // The current session's frame was committed. WindowServer may skip
      // scanout, so uncover here without waiting for a presentation report.
      frameCover?.isHidden = true
      retriedMissingSurface = false
      let followedOutput = self.cursor?.atLiveEdge ?? true
      updateInputGeometry(cursor)
      if cursor.atLiveEdge != followedOutput {
        if !cursor.atLiveEdge { cancelReadingFrame() }
        onReadingFocusChanged?()
      }
    }
    if wantsFrame {
      wake()
      return
    }
    switch result {
    case .submitted: wake()  // Probe for Unchanged before going idle.
    case .noSurface:
      // A transient drawable failure gets one retry. If it persists, wait
      // for a dirty frame or for the window to become visible or change size.
      if !retriedMissingSurface {
        retriedMissingSurface = true
        scheduleWake(after: 0.05)
      }
    case .idle(let blinking):
      if trace {
        logger.notice(
          "paused count=\(self.ticks, privacy: .public) blink=\(blinking, privacy: .public)")
      }
      if blinking {
        // No display callbacks even between blink transitions. If encoding
        // straddled a boundary, catch up on the next refresh instead.
        let interval = Double(phase + 1) * Self.blinkHalfPeriod - CACurrentMediaTime()
        if interval <= 0 { wake() } else { scheduleWake(after: interval) }
      }
    }
  }

  private func scheduleWake(after delay: TimeInterval) {
    let timer = Timer(
      timeInterval: delay, target: self, selector: #selector(timerFired(_:)), userInfo: nil,
      repeats: false)
    self.timer = timer
    RunLoop.main.add(timer, forMode: .common)
  }

  @objc private func timerFired(_ timer: Timer) { wake() }

  private func stopCallbacks() {
    cancelReadingFrame()
    inputNoticeReset?.cancel()
    zoomTask?.cancel()
    reflowTask?.cancel()
    link?.invalidate()
    link = nil
    timer?.invalidate()
    timer = nil
    NotificationCenter.default.removeObserver(self)
  }

  func showNotice(_ notice: TerminalNotice) {
    guard !stopped, !failed else { return }
    switch notice {
    case .disconnected, .detached:
      cancelReadingFrame()
      disconnected = true
      resetInputState()
      setSessionNotice(notice)
    case .runtimeFailed:
      showError(workspace != nil ? "终端引擎出错" : notice.rawValue)
    case .daemonIncompatible:
      showError(notice.rawValue)
    case .inputFull, .inputRejected, .pasteUnavailable:
      guard !disconnected else { return }
      setSessionNotice(notice)
      inputNoticeReset = Task { [weak self] in
        try? await Task.sleep(for: .seconds(5))
        guard !Task.isCancelled else { return }
        self?.setSessionNotice(nil)
      }
    }
  }

  private func setSessionNotice(_ notice: TerminalNotice?) {
    inputNoticeReset?.cancel()
    inputNoticeReset = nil
    let changed = sessionNotice != notice
    sessionNotice = notice
    if let onWorkspaceStatusChanged {
      if changed { onWorkspaceStatusChanged() }
    } else if let notice {
      setNoticeLabel(notice.rawValue)
    } else {
      clearNoticeLabel()
    }
  }

  private func showError(_ message: String = "无法启动或渲染终端") {
    guard !stopped, !failed else { return }
    failed = true
    endBindSignpost("failed")
    frameCover?.isHidden = false
    if workspace != nil {
      workspaceFailure = "\(message)。请退出并重新打开 anyOne。"
    }
    if let onWorkspaceStatusChanged {
      onWorkspaceStatusChanged()
    } else {
      setNoticeLabel(workspaceFailure ?? message)
    }
    if let old = workspaceVisible { workspace?.submit(.setVisible(old, false)) }
    workspaceVisible = nil
    stopInput()
    stopCallbacks()
    if let worker {
      let closeSession = !disconnected
      pasteQueue.async { [weak self] in
        worker.stop(closeSession: closeSession) { self?.worker = nil }
      }
    }
  }

  private func clearNoticeLabel() {
    errorLabel?.removeFromSuperview()
    errorLabel = nil
  }

  private func setNoticeLabel(_ message: String) {
    if let errorLabel {
      errorLabel.stringValue = message
      return
    }
    let label = NSTextField(labelWithString: message)
    errorLabel = label
    label.translatesAutoresizingMaskIntoConstraints = false
    addSubview(label)
    NSLayoutConstraint.activate([
      label.centerXAnchor.constraint(equalTo: centerXAnchor),
      label.centerYAnchor.constraint(equalTo: centerYAnchor),
    ])
  }

  func stop(done: @escaping @MainActor @Sendable () -> Void) {
    stopped = true
    endBindSignpost("stopped")
    if let workspace {
      if let old = workspaceVisible { workspace.submit(.setVisible(old, false)) }
      if let observer = workspaceObserver { workspace.removeObserver(observer) }
      workspace.terminalEvent = nil
    }
    stopInput()
    stopCallbacks()
    // No more sends; let any in-flight input release its handle before the
    // render worker disconnects the runtime and joins IO.
    if let worker {
      pasteQueue.async { worker.stop(done: done) }
    } else {
      DispatchQueue.main.async { done() }
    }
    worker = nil
  }

  func bindInput(_ endpoint: TerminalInputSession) {
    let revision = bindingRevision
    var session = endpoint
    session.rejection = { [weak self] status in
      DispatchQueue.main.async {
        guard let self, self.bindingRevision == revision else { return }
        self.showNotice(status == AnyoneQueueFull.rawValue ? .inputFull : .inputRejected)
      }
    }
    let input = session
    inputSession = input
    sendInput = { [weak self] event in
      guard let self, self.acceptsWrites || event == .selectAll else { return }
      if self.pendingInput == 0, !event.needsBackground {
        input.send(event)
      } else {
        self.enqueueInput { input.send(event) }
      }
    }
    if inputFocused { reportTerminalFocus() }
  }

  func reportTerminalFocus() {
    guard acceptsWrites else { return }
    if workspace != nil, let input = inputSession {
      enqueueInput { input.send(.focus(true)) }
    } else {
      sendInput(.focus(true))
    }
  }

  func releaseTerminalFocus(reportBlur: Bool) {
    guard !pressedKeys.isEmpty || !heldButtons.isEmpty || reportBlur else { return }
    let releases = pressedKeys.values.map { TerminalInputEvent.key($0.released()) }
    if workspace != nil {
      guard let input = inputSession else { return }
      let buttons = heldButtons.values.map { event in
        var up = event
        up.action = UInt32(ANYONE_MOUSE_RELEASE)
        up.click_count = 0
        return up
      }
      heldButtons.removeAll(keepingCapacity: true)
      let writable = acceptsWrites
      // Capture the outgoing handle before rebinding installs the new one.
      enqueueInput {
        for up in buttons { input.mouse(up) }
        guard writable else { return }
        for event in releases { input.send(event) }
        if reportBlur { input.send(.focus(false)) }
      }
    } else {
      for event in releases { sendInput(event) }
      if reportBlur, acceptsWrites { sendInput(.focus(false)) }
    }
  }

  private func stopInput() {
    findBar?.dismiss(restoreFocus: false)
    inputSession = nil
    sendInput = { _ in }
    resetInputState()
  }

  private func resetInputState() {
    clearPressedKeys()
    interpreting = nil
    heldButtons.removeAll(keepingCapacity: true)
    queuedMousePresses.removeAll()
    setMouseMode(TerminalMouseMode())
    discardComposition()
  }

  func enqueueInput(_ work: @escaping @Sendable () -> Void) {
    pendingInput += 1
    pasteQueue.async { [weak self] in
      work()
      DispatchQueue.main.async {
        guard let self else { return }
        self.pendingInput -= 1
        if self.pendingInput == 0, let notify = self.onInputDrained {
          self.onInputDrained = nil
          notify()
        }
      }
    }
  }
}
