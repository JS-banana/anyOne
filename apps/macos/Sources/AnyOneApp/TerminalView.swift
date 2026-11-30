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
  // While live, only the serial queue accesses State. At deinit its last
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
    done: @escaping @MainActor @Sendable ((any MTLDevice)?) -> Void
  ) {
    queue.async {
      let device: (any MTLDevice)?
      do {
        let renderer = try TerminalRenderer(atlasLimits: atlasLimits)
        let fonts = TerminalFonts(scale: size.scale)
        let grid = size.grid(fonts.metrics)
        let runtime = try TerminalRuntime(events: events)
        let id = try runtime.spawn(argv, grid: grid, metrics: fonts.metrics)
        if visible { _ = anyone_session_set_visible(runtime.raw, id, true) }
        self.state = State(
          runtime: runtime, renderer: renderer, id: id, fonts: fonts, grid: grid, visible: visible)
        device = renderer.device
      } catch {
        device = nil
      }
      DispatchQueue.main.async { done(device) }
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

  init(argv: [String], atlasLimits: TerminalRenderer.AtlasLimits = .standard) {
    self.argv = argv
    self.atlasLimits = atlasLimits
    super.init(frame: .zero)
    wantsLayer = true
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
    if ready, visible, wantsFrame, !rendering { link?.isPaused = false }
  }

  override func layout() {
    super.layout()
    refreshSurface()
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
    if notification.name != NSWindow.didChangeOcclusionStateNotification { wake() }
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
        [weak self] device in
        guard let self, !self.stopped else { return }
        guard let device else {
          self.showError()
          return
        }
        self.metalLayer.device = device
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
      surface: surface ?? { source.acquire() }, focused: window?.isKeyWindow == true,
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
    stopCallbacks()
    if let worker { worker.stop(done: done) } else { DispatchQueue.main.async { done() } }
    worker = nil
  }
}
