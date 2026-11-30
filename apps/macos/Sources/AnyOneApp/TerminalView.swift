import AppKit
import CAnyoneCore
import Metal
import QuartzCore
import os

struct TerminalSurfaceSize: Equatable, Sendable {
  let width: Int
  let height: Int
  let scale: CGFloat

  func grid(_ metrics: CellMetrics) -> TerminalGrid {
    metrics.grid(pixelWidth: width, pixelHeight: height)
  }
}

// Only nextDrawable crosses threads; AppKit owns the layer's configuration.
private struct DrawableSource: @unchecked Sendable {
  let layer: CAMetalLayer

  func acquire() -> TerminalRenderer.Surface? {
    guard let drawable = layer.nextDrawable() else { return nil }
    return TerminalRenderer.Surface(texture: drawable.texture, drawable: drawable)
  }
}

// State and all core/Metal work stay on queue.
private final class LiveTerminal: @unchecked Sendable {
  // While live, only the serial queue accesses State. The main thread
  // receives a separate immutable input handle (no renderer/VT access).
  // At deinit the state's last
  // owner is transferred to the queue solely to close and release it.
  private struct State: @unchecked Sendable {
    let runtime: TerminalRuntime
    let renderer: TerminalRenderer
    let id: UInt64
    var fonts: TerminalFonts
    var grid: TerminalGrid
    var visible: Bool

    func close() { _ = anyone_session_close(runtime.raw, id) }
  }
  private let queue = DispatchQueue(
    label: "anyone.render", qos: .utility, autoreleaseFrequency: .workItem)
  private var state: State?

  deinit {
    if let state = self.state {
      self.state = nil
      queue.async { state.close() }
    }
  }

  func start(
    _ argv: [String], size: TerminalSurfaceSize, visible: Bool, events: TerminalEvents,
    atlasLimits: TerminalRenderer.AtlasLimits,
    done: @escaping @MainActor @Sendable (((any MTLDevice), TerminalInputSession)?) -> Void
  ) {
    queue.async {
      let ready: ((any MTLDevice), TerminalInputSession)?
      do {
        let renderer = try TerminalRenderer(atlasLimits: atlasLimits)
        let fonts = TerminalFonts(scale: size.scale)
        let grid = size.grid(fonts.metrics)
        let runtime = try TerminalRuntime(events: events)
        let id = try runtime.spawn(argv, grid: grid, metrics: fonts.metrics)
        if visible { _ = anyone_session_set_visible(runtime.raw, id, true) }
        self.state = State(
          runtime: runtime, renderer: renderer, id: id, fonts: fonts, grid: grid, visible: visible)
        ready = (renderer.device, TerminalInputSession(runtime: runtime, id: id))
      } catch {
        ready = nil
      }
      DispatchQueue.main.async { done(ready) }
    }
  }

  func update(_ size: TerminalSurfaceSize, visible: Bool) {
    queue.async {
      guard var state = self.state else { return }
      if size.width > 0, size.height > 0 {
        let metrics = state.fonts.metrics
        if state.fonts.scale != size.scale { state.fonts = TerminalFonts(scale: size.scale) }
        let newMetrics = state.fonts.metrics
        let grid = size.grid(newMetrics)
        if grid != state.grid || newMetrics != metrics {
          _ = anyone_session_resize(
            state.runtime.raw, state.id, grid.cols, grid.rows, UInt16(newMetrics.width),
            UInt16(newMetrics.height))
          state.grid = grid
        }
      }
      if state.visible != visible {
        _ = anyone_session_set_visible(state.runtime.raw, state.id, visible)
        state.visible = visible
      }
      self.state = state
    }
  }

  func draw(
    surface: @escaping @Sendable () -> TerminalRenderer.Surface?,
    focused: Bool, blinkPhase: Bool, force: Bool,
    done: @escaping @MainActor @Sendable (TerminalRenderer.Outcome?) -> Void
  ) {
    queue.async {
      let result: TerminalRenderer.Outcome?
      if let s = self.state, s.visible {
        do {
          try s.renderer.configure(runtime: s.runtime.raw, fonts: s.fonts)
          result = try s.renderer.draw(
            runtime: s.runtime.raw, id: s.id, grid: s.grid, fonts: s.fonts,
            focused: focused, blinkPhase: blinkPhase, force: force, surface: surface)
        } catch {
          result = nil
        }
      } else {
        result = .idle(blinking: false)
      }
      DispatchQueue.main.async { done(result) }
    }
  }

  func stop(done: @escaping @MainActor @Sendable () -> Void) {
    queue.async {
      self.state?.close()
      self.state = nil  // Joins IO after closing the process group.
      DispatchQueue.main.async { done() }
    }
  }
}

@MainActor
final class TerminalView: NSView {
  private let argv: [String]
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
  private(set) var failed = false
  private var ticks = 0
  private let trace =
    getenv("ANYONE_TRACE_DISPLAY_LINK").map { String(cString: $0) == "1" } ?? false
  private let logger = Logger(subsystem: "anyOne", category: "TerminalDisplayLink")

  private struct KeyInterpretation {
    var usedMarkedText: Bool
    var commits: [String] = []
  }
  private var interpreting: KeyInterpretation?
  private var pressedKeys: Set<UInt16> = []
  private var marked = NSAttributedString(string: "")
  private var markedSelection = NSRange(location: NSNotFound, length: 0)
  private let preedit = PreeditLabel(labelWithString: "")
  private var cursor: TerminalCursorGeometry?
  private var inputFocused = false
  var sendInput: (TerminalInputEvent) -> Void = { _ in }
  var preeditVisible: Bool { !preedit.isHidden }

  init(argv: [String], atlasLimits: TerminalRenderer.AtlasLimits = .standard) {
    self.argv = argv
    self.atlasLimits = atlasLimits
    super.init(frame: .zero)
    wantsLayer = true
    preedit.isHidden = true
    preedit.drawsBackground = true
    preedit.lineBreakMode = .byClipping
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
        argv, size: size, visible: showing, events: TerminalEvents { [weak self] in self?.wake() },
        atlasLimits: atlasLimits
      ) {
        [weak self] started in
        guard let self, !self.stopped else { return }
        guard let (device, input) = started else {
          self.showError()
          return
        }
        self.metalLayer.device = device
        self.sendInput = { input.send($0) }
        if self.inputFocused { self.sendInput(.focus(true)) }
        self.ready = true
        self.wake(force: true)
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

  private func wake(force: Bool = false) {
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
      blinkPhase: phase % 2 == 0, force: force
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

  private func showError() {
    failed = true
    sendInput = { _ in }
    unmarkText()
    stopCallbacks()
    worker?.stop {}
    let label = NSTextField(labelWithString: "无法启动或渲染终端")
    label.translatesAutoresizingMaskIntoConstraints = false
    addSubview(label)
    NSLayoutConstraint.activate([
      label.centerXAnchor.constraint(equalTo: centerXAnchor),
      label.centerYAnchor.constraint(equalTo: centerYAnchor),
    ])
  }

  func stop(done: @escaping @MainActor @Sendable () -> Void) {
    stopped = true
    sendInput = { _ in }
    unmarkText()
    stopCallbacks()
    if let worker { worker.stop(done: done) } else { DispatchQueue.main.async { done() } }
    worker = nil
  }

  override var acceptsFirstResponder: Bool { true }

  override func becomeFirstResponder() -> Bool {
    guard super.becomeFirstResponder() else { return false }
    updateInputFocus(firstResponder: true)
    return true
  }

  override func resignFirstResponder() -> Bool {
    guard super.resignFirstResponder() else { return false }
    updateInputFocus(firstResponder: false)
    return true
  }

  override func mouseDown(with event: NSEvent) {
    window?.makeFirstResponder(self)
  }

  private func updateInputFocus(firstResponder: Bool? = nil) {
    let focused =
      window?.isKeyWindow == true && (firstResponder ?? (window?.firstResponder === self))
    guard focused != inputFocused else { return }
    inputFocused = focused
    if !focused { pressedKeys.removeAll(keepingCapacity: true) }
    sendInput(.focus(focused))
    wake()
  }

  override func keyDown(with event: NSEvent) {
    handleKeyDown(event) { interpretKeyEvents([$0]) }
  }

  func handleKeyDown(_ event: NSEvent, interpret: (NSEvent) -> Void) {
    guard !event.modifierFlags.contains(.command) else { return }
    let translated = TerminalKey.interpretingOptionAsAlt(event)
    interpreting = KeyInterpretation(usedMarkedText: hasMarkedText())
    interpret(translated)
    guard let result = interpreting else { return }
    interpreting = nil
    let inserted = result.commits.joined()
    if result.usedMarkedText
      || (!inserted.isEmpty && TerminalKey.isPrintable(inserted)
        && inserted != translated.characters)
    {
      if !inserted.isEmpty { sendInput(.text(inserted)) }
      return
    }
    let action = event.isARepeat ? UInt32(ANYONE_KEY_REPEAT) : UInt32(ANYONE_KEY_PRESS)
    let key = TerminalKey(event, action: action, insertedText: inserted.isEmpty ? nil : inserted)
    pressedKeys.insert(event.keyCode)
    sendInput(.key(key))
  }

  override func keyUp(with event: NSEvent) {
    guard pressedKeys.remove(event.keyCode) != nil, !event.modifierFlags.contains(.command) else {
      return
    }
    // The encoder sees the current Kitty event-reporting flag on the IO thread.
    sendInput(.key(TerminalKey(event, action: UInt32(ANYONE_KEY_RELEASE))))
  }

  override func flagsChanged(with event: NSEvent) {
    guard !event.modifierFlags.contains(.command), let action = TerminalKey.modifierAction(event)
    else { return }
    sendInput(.key(TerminalKey(event, action: action, composing: hasMarkedText())))
  }
}

// AppKit calls its text input client on the UI thread; the ObjC protocol
// itself is not annotated with @MainActor in the SDK.
extension TerminalView: @preconcurrency NSTextInputClient {
  func hasMarkedText() -> Bool { marked.length != 0 }
  func markedRange() -> NSRange {
    hasMarkedText()
      ? NSRange(location: 0, length: marked.length)
      : NSRange(location: NSNotFound, length: 0)
  }
  func selectedRange() -> NSRange { markedSelection }
  func validAttributesForMarkedText() -> [NSAttributedString.Key] { [] }

  func setMarkedText(_ string: Any, selectedRange: NSRange, replacementRange: NSRange) {
    guard let text = Self.inputString(string) else { return }
    if text.isEmpty {
      unmarkText()
    } else {
      interpreting?.usedMarkedText = true
      marked = NSAttributedString(string: text)
      markedSelection = selectedRange
      updatePreedit()
    }
  }

  func unmarkText() {
    guard hasMarkedText() else { return }
    marked = NSAttributedString(string: "")
    markedSelection = NSRange(location: NSNotFound, length: 0)
    preedit.isHidden = true
  }

  func insertText(_ string: Any, replacementRange: NSRange) {
    guard let text = Self.inputString(string) else { return }
    unmarkText()
    guard !text.isEmpty else { return }
    if interpreting != nil {
      interpreting?.commits.append(text)
    } else {
      sendInput(.text(text))
    }
  }

  override func doCommand(by selector: Selector) {
    // AppKit must not execute text commands; without an IME commit the
    // original physical key is sent and encoded under the current VT modes.
  }

  func attributedSubstring(
    forProposedRange range: NSRange, actualRange: NSRangePointer?
  ) -> NSAttributedString? {
    let found = hasMarkedText() && range.location < marked.length
    let accepted =
      found
      ? NSRange(location: range.location, length: min(range.length, marked.length - range.location))
      : NSRange(location: NSNotFound, length: 0)
    actualRange?.pointee = accepted
    return found ? marked.attributedSubstring(from: accepted) : nil
  }

  func characterIndex(for point: NSPoint) -> Int { NSNotFound }

  func firstRect(forCharacterRange range: NSRange, actualRange: NSRangePointer?) -> NSRect {
    actualRange?.pointee = hasMarkedText() ? markedRange() : NSRange(location: 0, length: 0)
    guard let cursor else { return .zero }
    let rect = cursor.rect(in: bounds, flipped: isFlipped)
    guard let window else { return rect }
    return window.convertToScreen(convert(rect, to: nil))
  }

  func updateInputGeometry(_ cursor: TerminalCursorGeometry) {
    guard self.cursor != cursor else { return }
    self.cursor = cursor
    if hasMarkedText() { updatePreedit() }
  }

  private func updatePreedit() {
    guard let cursor else { return }
    var rect = cursor.rect(in: bounds, flipped: isFlipped)
    preedit.attributedStringValue = NSAttributedString(
      string: marked.string,
      attributes: [
        .font: NSFont.monospacedSystemFont(ofSize: TerminalFonts.pointSize, weight: .regular),
        .foregroundColor: Self.color(cursor.foreground),
        .underlineStyle: NSUnderlineStyle.single.rawValue,
      ])
    preedit.backgroundColor = Self.color(cursor.background)
    rect.size.width = min(
      max(rect.width, ceil(preedit.attributedStringValue.size().width) + 4),
      max(0, bounds.maxX - rect.minX))
    preedit.frame = rect
    preedit.isHidden = false
    inputContext?.invalidateCharacterCoordinates()
  }

  private static func inputString(_ value: Any) -> String? {
    (value as? NSAttributedString)?.string ?? value as? String
  }

  private static func color(_ rgba: UInt32) -> NSColor {
    NSColor(
      srgbRed: CGFloat(rgba & 255) / 255, green: CGFloat(rgba >> 8 & 255) / 255,
      blue: CGFloat(rgba >> 16 & 255) / 255, alpha: 1)
  }
}

private final class PreeditLabel: NSTextField {
  override func hitTest(_ point: NSPoint) -> NSView? { nil }
}
