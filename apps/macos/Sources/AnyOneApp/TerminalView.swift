import AppKit
import CAnyoneCore
import QuartzCore
import os

@MainActor
final class TerminalView: NSView {
  private let launch: TerminalLaunch
  private let daemonURL: URL?
  private let atlasLimits: TerminalRenderer.AtlasLimits
  private var worker: LiveTerminal?
  private var link: CADisplayLink?
  private var timer: Timer?
  private var surface: TerminalSurfaceSize?
  private var visible = false
  private var ready = false
  private var rendering = false
  private var wantsFrame = false
  private var forceFrame = false
  private var stopped = false
  private var disconnected = false
  private(set) var failed = false
  private var errorLabel: NSTextField?
  private var ticks = 0
  private let trace =
    getenv("ANYONE_TRACE_DISPLAY_LINK").map { String(cString: $0) == "1" } ?? false
  let logger = Logger(subsystem: "anyOne", category: "TerminalDisplayLink")

  struct KeyInterpretation {
    var usedMarkedText: Bool
    var commits: [String] = []
  }
  var interpreting: KeyInterpretation?
  var pressedKeys: [UInt16: TerminalKey] = [:]
  var optionAsAlt = UInt32(AnyoneAltBoth.rawValue)
  var marked = NSAttributedString(string: "")
  var markedSelection = NSRange(location: 0, length: 0)
  let preedit = TerminalPreedit(frame: .zero)
  var cursor: TerminalCursorGeometry?
  var mouseMode = TerminalMouseMode()
  var mouseShiftHeld = false
  var motionTracking: NSTrackingArea?
  var queuedMousePresses: [UInt32: QueuedMousePress] = [:]
  var inputFocused = false
  var inputSession: TerminalInputSession?
  var acceptsWrites: Bool { !disconnected && !stopped && !failed }
  private let pasteQueue = DispatchQueue(
    label: "anyone.paste", qos: .utility, autoreleaseFrequency: .workItem)
  private var pendingInput = 0
  var hasPendingInput: Bool { pendingInput != 0 }
  var confirmingPaste = false
  var sendInput: (TerminalInputEvent) -> Void = { _ in }
  var preeditVisible: Bool { !preedit.isHidden }

  convenience init(
    argv: [String], cwd: String? = nil, daemonURL: URL? = nil,
    atlasLimits: TerminalRenderer.AtlasLimits = .standard
  ) {
    self.init(launch: .spawn(argv, cwd: cwd), daemonURL: daemonURL, atlasLimits: atlasLimits)
  }

  init(
    launch: TerminalLaunch, daemonURL: URL? = nil,
    atlasLimits: TerminalRenderer.AtlasLimits = .standard
  ) {
    self.launch = launch
    self.daemonURL = daemonURL
    self.atlasLimits = atlasLimits
    super.init(frame: .zero)
    wantsLayer = true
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

  private func refreshSurface() {
    guard !stopped, !failed else { return }
    let scale = window?.backingScaleFactor ?? 1
    let size = TerminalSurfaceSize(
      width: Int((bounds.width * scale).rounded()), height: Int((bounds.height * scale).rounded()),
      scale: scale)
    let attached = window != nil && size.width > 0 && size.height > 0
    let showing =
      attached && window?.occlusionState.contains(.visible) == true && !isHiddenOrHasHiddenAncestor
    updateSurface(size, attached: attached, showing: showing)
  }

  func updateSurface(_ size: TerminalSurfaceSize, attached: Bool, showing: Bool) {
    guard !stopped, !failed else { return }
    guard surface != size || visible != showing || (worker == nil && attached) else { return }
    surface = size
    visible = showing
    if size.width > 0, size.height > 0 {
      metalLayer.contentsScale = size.scale
      metalLayer.drawableSize = CGSize(width: size.width, height: size.height)
    }
    if let worker {
      worker.update(size, visible: showing)
    } else if attached {
      let worker = LiveTerminal()
      self.worker = worker
      worker.start(
        launch, size: size, visible: showing,
        events: TerminalEvents(
          dirty: { [weak self] in self?.wake() },
          mouseMode: { [weak self] _, mode in
            guard let self, !self.stopped, !self.failed, !self.disconnected else { return }
            self.setMouseMode(mode)
          },
          notice: { [weak self] _, notice in self?.showNotice(notice) }),
        daemonURL: daemonURL, atlasLimits: atlasLimits
      ) {
        [weak self] started in
        guard let self, !self.stopped, !self.failed else { return }
        switch started {
        case .success(let (device, input)):
          self.metalLayer.device = device
          self.bindInput(input)
          self.ready = true
          self.wake(force: true)
        case .failure(let error):
          if let message = (error as? TerminalSessionError)?.attachMessage {
            self.showError(message)
          } else {
            self.showError()
          }
        }
      }
    }
    if showing {
      wake(force: true)
    } else {
      timer?.invalidate()
      timer = nil
      link?.isPaused = true
    }
  }

  func wake(force: Bool = false) {
    guard !stopped, !failed else { return }
    wantsFrame = true
    forceFrame = forceFrame || force
    timer?.invalidate()
    timer = nil
    if ready, visible, !rendering { link?.isPaused = false }
  }

  private static let blinkHalfPeriod: CFTimeInterval = 0.5

  @objc private func tick(_ link: CADisplayLink) {
    ticks += 1
    if trace { logger.notice("tick count=\(self.ticks)") }
    link.isPaused = true  // At most one render request in flight.
    requestFrame()
  }

  func requestFrame(surface: (@Sendable () -> TerminalRenderer.Surface?)? = nil) {
    guard ready, visible, !rendering, !failed, !stopped, let worker else { return }
    rendering = true
    wantsFrame = false
    let force = forceFrame
    forceFrame = false
    let phase = Int(CACurrentMediaTime() / Self.blinkHalfPeriod)
    let source = DrawableSource(layer: metalLayer)
    worker.draw(
      surface: surface ?? { source.acquire() }, focused: inputFocused,
      blinkPhase: phase % 2 == 0, suppressCursor: hasMarkedText(), force: force
    ) {
      [weak self] result in
      self?.didDraw(result, phase: phase)
    }
  }

  private func didDraw(_ result: TerminalRenderer.Outcome?, phase: Int) {
    rendering = false
    guard !stopped, !failed else { return }
    guard let result else {
      showError()
      return
    }
    guard visible else { return }
    if case .presented(let cursor) = result { updateInputGeometry(cursor) }
    if wantsFrame {
      wake()
      return
    }
    switch result {
    case .presented: wake()  // Probe for Unchanged before going idle.
    case .noSurface: scheduleWake(after: 0.05)
    case .idle(let blinking):
      if trace { logger.notice("paused count=\(self.ticks) blink=\(blinking)") }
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
    link?.invalidate()
    link = nil
    timer?.invalidate()
    timer = nil
    NotificationCenter.default.removeObserver(self)
  }

  func showNotice(_ notice: TerminalNotice) {
    guard !stopped else { return }
    if notice == .disconnected || notice == .detached {
      guard !failed else { return }
      disconnected = true
      resetInputState()
      setNoticeLabel(notice.rawValue)
    } else {
      showError(notice.rawValue)
    }
  }

  private func showError(_ message: String = "无法启动或渲染终端") {
    guard !stopped else { return }
    setNoticeLabel(message)
    guard !failed else { return }
    failed = true
    stopInput()
    stopCallbacks()
    if let worker {
      let closeSession = !disconnected
      pasteQueue.async { [weak self] in
        worker.stop(closeSession: closeSession) { self?.worker = nil }
      }
    }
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

  func bindInput(_ input: TerminalInputSession) {
    inputSession = input
    sendInput = { [weak self] event in
      guard let self, self.acceptsWrites || event == .selectAll else { return }
      if self.pendingInput == 0, !event.needsBackground {
        input.send(event)
      } else {
        self.enqueueInput { input.send(event) }
      }
    }
    if inputFocused, acceptsWrites { sendInput(.focus(true)) }
  }

  private func stopInput() {
    inputSession = nil
    sendInput = { _ in }
    resetInputState()
  }

  private func resetInputState() {
    pressedKeys.removeAll(keepingCapacity: true)
    interpreting = nil
    queuedMousePresses.removeAll()
    setMouseMode(TerminalMouseMode())
    discardComposition()
  }

  func enqueueInput(_ work: @escaping @Sendable () -> Void) {
    pendingInput += 1
    pasteQueue.async { [weak self] in
      work()
      DispatchQueue.main.async { self?.pendingInput -= 1 }
    }
  }
}
