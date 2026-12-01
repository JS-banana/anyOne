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
    _ argv: [String], cwd: String?, size: TerminalSurfaceSize, visible: Bool,
    events: TerminalEvents,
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
        let id = try runtime.spawn(argv, cwd: cwd, grid: grid, metrics: fonts.metrics)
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
  private let cwd: String?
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
  private var pressedKeys: [UInt16: TerminalKey] = [:]
  private var marked = NSAttributedString(string: "")
  private var markedSelection = NSRange(location: 0, length: 0)
  private let preedit = PreeditLabel(labelWithString: "")
  private var cursor: TerminalCursorGeometry?
  private var inputFocused = false
  private var inputSession: TerminalInputSession?
  private let pasteQueue = DispatchQueue(
    label: "anyone.paste", qos: .utility, autoreleaseFrequency: .workItem)
  private var pendingInput = 0
  private var confirmingPaste = false
  var sendInput: (TerminalInputEvent) -> Void = { _ in }
  var preeditVisible: Bool { !preedit.isHidden }

  init(argv: [String], cwd: String? = nil, atlasLimits: TerminalRenderer.AtlasLimits = .standard) {
    self.argv = argv
    self.cwd = cwd
    self.atlasLimits = atlasLimits
    super.init(frame: .zero)
    wantsLayer = true
    registerForDraggedTypes(TerminalPaste.dragTypes)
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
        argv, cwd: cwd, size: size, visible: showing,
        events: TerminalEvents { [weak self] in self?.wake() },
        atlasLimits: atlasLimits
      ) {
        [weak self] started in
        guard let self, !self.stopped else { return }
        guard let (device, input) = started else {
          self.showError()
          return
        }
        self.metalLayer.device = device
        self.inputSession = input
        self.sendInput = { [weak self] event in
          guard let self else { return }
          if self.pendingInput == 0, !event.needsBackground {
            input.send(event)
          } else {
            self.enqueueInput { input.send(event) }
          }
        }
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
    stopInput()
    stopCallbacks()
    if let worker {
      pasteQueue.async { [weak self] in
        worker.stop { self?.worker = nil }
      }
    }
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
    stopInput()
    stopCallbacks()
    // No more sends; let any in-flight input release its handle before the
    // render worker closes the session and joins IO.
    if let worker {
      pasteQueue.async { worker.stop(done: done) }
    } else {
      DispatchQueue.main.async { done() }
    }
    worker = nil
  }

  private func stopInput() {
    inputSession = nil
    sendInput = { _ in }
    discardComposition()
  }

  private func discardComposition() {
    guard hasMarkedText() else { return }
    inputContext?.discardMarkedText()
    clearMarkedText()
  }

  private func enqueueInput(_ work: @escaping @Sendable () -> Void) {
    pendingInput += 1
    pasteQueue.async { [weak self] in
      work()
      DispatchQueue.main.async { self?.pendingInput -= 1 }
    }
  }

  override func performKeyEquivalent(with event: NSEvent) -> Bool {
    guard window?.firstResponder === self, event.type == .keyDown else {
      return super.performKeyEquivalent(with: event)
    }
    let flags = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
    if flags.subtracting(.capsLock) == .command,
      event.charactersIgnoringModifiers?.lowercased() == "v"
    {
      paste(nil)
      return true
    }
    // AppKit may otherwise use Ctrl+Tab for focus navigation or window tabs.
    if flags.contains(.control), !flags.contains(.command) {
      keyDown(with: event)
      return true
    }
    return super.performKeyEquivalent(with: event)
  }

  @objc func paste(_ sender: Any?) {
    guard inputSession != nil, !confirmingPaste else { return }
    discardComposition()
    let board = NSPasteboard.general
    let name = board.name.rawValue
    let changeCount = board.changeCount
    submitPaste {
      let board = NSPasteboard(name: .init(name))
      // Do not paste a replacement clipboard if it changed behind the queue.
      guard board.changeCount == changeCount else { return nil }
      let payload = TerminalPaste.read(board)?.resolve()
      return board.changeCount == changeCount ? payload : nil
    }
  }

  override func draggingEntered(_ sender: any NSDraggingInfo) -> NSDragOperation {
    guard inputSession != nil, !confirmingPaste, sender.draggingSourceOperationMask.contains(.copy),
      sender.draggingPasteboard.availableType(from: TerminalPaste.dragTypes) != nil
    else { return [] }
    return .copy
  }

  override func performDragOperation(_ sender: any NSDraggingInfo) -> Bool {
    // The drag board expires after the drop. Capture strings now but resolve
    // file references on the paste queue, never on AppKit's drag callback.
    guard inputSession != nil, !confirmingPaste, sender.draggingSourceOperationMask.contains(.copy),
      let snapshot = TerminalPaste.read(sender.draggingPasteboard, acceptsImage: false)
    else { return false }
    discardComposition()
    submitPaste { snapshot.resolve() }
    return true
  }

  private func submitPaste(
    allowUnsafe: Bool = false, payload read: @escaping @Sendable () -> TerminalPaste?
  ) {
    guard let input = inputSession else { return }
    enqueueInput { [weak self] in
      guard let payload = read() else { return }
      let status = input.paste(payload, allowUnsafe: allowUnsafe)
      DispatchQueue.main.async {
        self?.pasteFinished(status, payload: payload, allowUnsafe: allowUnsafe)
      }
    }
  }

  private func pasteFinished(_ status: UInt32, payload: TerminalPaste, allowUnsafe: Bool) {
    guard inputSession != nil else { return }
    if status == UInt32(AnyoneUnsafe.rawValue), !allowUnsafe {
      TerminalPaste.confirmUnsafe(status, ask: presentPasteWarning) { [weak self] in
        self?.submitPaste(allowUnsafe: true) { payload }
      }
    } else if status != UInt32(AnyoneOk.rawValue) {
      logger.error("paste failed (status=\(status))")
    }
  }

  private func presentPasteWarning(reply: @escaping @MainActor (Bool) -> Void) {
    // Ignore a second request (including queued unsafe results) while the
    // first confirmation is on screen.
    guard let window, !confirmingPaste else {
      reply(false)
      return
    }
    confirmingPaste = true
    let alert = NSAlert()
    alert.alertStyle = .warning
    alert.messageText = "粘贴内容包含换行或控制字符，确认粘贴到终端？"
    alert.informativeText = "确认后，其中的控制字符会被替换为空格。"
    alert.addButton(withTitle: "取消").keyEquivalent = "\u{1b}"
    alert.addButton(withTitle: "粘贴")
    alert.beginSheetModal(for: window) { [weak self] response in
      self?.confirmingPaste = false
      reply(response == .alertSecondButtonReturn)
    }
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
    setInputFocused(
      window?.isKeyWindow == true && (firstResponder ?? (window?.firstResponder === self)))
  }

  func setInputFocused(_ focused: Bool) {
    guard focused != inputFocused else { return }
    inputFocused = focused
    if !focused {
      for key in pressedKeys.values { sendInput(.key(key.released())) }
      pressedKeys.removeAll(keepingCapacity: true)
      discardComposition()
    }
    sendInput(.focus(focused))
    wake()
  }

  override func keyDown(with event: NSEvent) {
    handleKeyDown(event) { interpretKeyEvents([$0]) }
  }

  func handleKeyDown(_ event: NSEvent, interpret: (NSEvent) -> Void) {
    guard !event.modifierFlags.contains(.command) else { return }
    let hasPreedit = hasMarkedText()
    // With no composition to protect, an Alt shortcut must not become a
    // plain letter or punctuation event in the current input method.
    if event.modifierFlags.contains(.option), !hasPreedit {
      forwardKeyDown(event)
      return
    }
    let translated = TerminalKey.interpretingOptionAsAlt(event)
    interpreting = KeyInterpretation(usedMarkedText: hasPreedit)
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
    forwardKeyDown(event, insertedText: inserted.isEmpty ? nil : inserted)
  }

  private func forwardKeyDown(_ event: NSEvent, insertedText: String? = nil) {
    // A repeat after focus/composition changes can be the first event we see.
    let repeated = event.isARepeat && pressedKeys[event.keyCode] != nil
    let action = repeated ? UInt32(ANYONE_KEY_REPEAT) : UInt32(ANYONE_KEY_PRESS)
    let key = TerminalKey(event, action: action, insertedText: insertedText)
    if !repeated { pressedKeys[key.keyCode] = key }
    sendInput(.key(key))
  }

  override func keyUp(with event: NSEvent) { releaseKey(with: event) }

  private func releaseKey(with event: NSEvent) {
    guard let key = pressedKeys.removeValue(forKey: event.keyCode) else { return }
    // The encoder sees the current Kitty event-reporting flag on the IO thread.
    sendInput(.key(key.released(with: event)))
  }

  override func flagsChanged(with event: NSEvent) {
    guard let action = TerminalKey.modifierAction(event) else { return }
    if action == UInt32(ANYONE_KEY_RELEASE) {
      releaseKey(with: event)
    } else if !event.modifierFlags.contains(.command), pressedKeys[event.keyCode] == nil {
      let key = TerminalKey(event, action: action, composing: hasMarkedText())
      pressedKeys[key.keyCode] = key
      sendInput(.key(key))
    }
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
      clearMarkedText()
    } else {
      interpreting?.usedMarkedText = true
      marked = NSAttributedString(string: text)
      let start = min(max(0, selectedRange.location), marked.length)
      let count = min(max(0, selectedRange.length), marked.length - start)
      markedSelection = NSRange(location: start, length: count)
      updatePreedit()
    }
  }

  // Like Ghostty, unmarkText discards preedit; only insertText commits it.
  func unmarkText() { clearMarkedText() }

  private func clearMarkedText() {
    guard hasMarkedText() else { return }
    marked = NSAttributedString(string: "")
    markedSelection = NSRange(location: 0, length: 0)
    preedit.isHidden = true
  }

  func insertText(_ string: Any, replacementRange: NSRange) {
    guard let text = Self.inputString(string) else { return }
    clearMarkedText()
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
    guard range.location >= 0, range.location < marked.length, range.length >= 0 else {
      actualRange?.pointee = NSRange(location: NSNotFound, length: 0)
      return nil
    }
    let accepted = NSRange(
      location: range.location, length: min(range.length, marked.length - range.location))
    actualRange?.pointee = accepted
    return marked.attributedSubstring(from: accepted)
  }

  func characterIndex(for point: NSPoint) -> Int { NSNotFound }

  func firstRect(forCharacterRange range: NSRange, actualRange: NSRangePointer?) -> NSRect {
    actualRange?.pointee = hasMarkedText() ? markedRange() : NSRange(location: 0, length: 0)
    let inset = CellMetrics.insetPoints
    let x = bounds.minX + CGFloat(inset.x)
    let y = isFlipped ? bounds.minY + CGFloat(inset.y) : bounds.maxY - CGFloat(inset.y) - 1
    let rect =
      cursor?.rect(in: bounds, flipped: isFlipped) ?? NSRect(x: x, y: y, width: 1, height: 1)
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
