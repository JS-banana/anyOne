import CAnyoneCore
import Metal
import QuartzCore
import os

// Only nextDrawable crosses threads; AppKit owns the layer's configuration.
struct DrawableSource: @unchecked Sendable {
  let layer: CAMetalLayer

  func acquire() -> TerminalRenderer.Surface? {
    guard let drawable = layer.nextDrawable() else { return nil }
    return TerminalRenderer.Surface(texture: drawable.texture) { command, presented in
      if let presented {
        drawable.addPresentedHandler { presented($0.presentedTime) }
      }
      command.present(drawable)
    }
  }
}

// State and all core/Metal work stay on queue.
final class LiveTerminal: @unchecked Sendable {
  // While live, only the serial queue accesses State. The main thread
  // receives a separate immutable input handle (no renderer/VT access).
  // At deinit the state's last owner is transferred to the queue for release.
  private struct State: @unchecked Sendable {
    let runtime: TerminalRuntime
    let renderer: TerminalRenderer
    var id: UInt64?
    var fonts: TerminalFonts
    var grid: TerminalGrid
    var visible: Bool
    let spawned: Bool
    let inWorkspace: Bool

    func resize() {
      guard let id else { return }
      let metrics = fonts.metrics
      _ = anyone_session_resize(
        runtime.raw, id, grid.cols, grid.rows, UInt16(metrics.width), UInt16(metrics.height))
    }

    func close() {
      if spawned, let id { _ = anyone_session_close(runtime.raw, id) }
    }
  }
  private let queue = DispatchQueue(
    label: "anyone.render", qos: .utility, autoreleaseFrequency: .workItem)
  private var state: State?

  // The render queue may be blocked in spawn or attach. Expose only that runtime so
  // stop can request cancellation without racing its ARC-owned handle.
  private struct Startup: Sendable {
    var stopping = false
    var runtime: TerminalRuntime?
  }
  private let startup = OSAllocatedUnfairLock(initialState: Startup())

  deinit {
    if let state = self.state {
      self.state = nil
      queue.async { withExtendedLifetime(state) {} }
    }
  }

  func start(
    _ launch: TerminalLaunch, size: TerminalSurfaceSize, visible: Bool,
    style: TerminalStyle = TerminalStyle(),
    events: TerminalEvents, daemonURL: URL?, home: URL? = nil,
    atlasLimits: TerminalRenderer.AtlasLimits,
    done:
      @escaping @MainActor @Sendable (Result<((any MTLDevice), TerminalInputSession), any Error>)
      -> Void
  ) {
    queue.async {
      let ready: Result<((any MTLDevice), TerminalInputSession), any Error>
      do {
        let renderer = try TerminalRenderer(atlasLimits: atlasLimits)
        let fonts = TerminalFonts(scale: size.scale, size: size.fontSize)
        let grid = size.grid(fonts.metrics)
        let runtime: TerminalRuntime
        let id: UInt64
        let spawned: Bool
        let inWorkspace: Bool
        if case .workspace(let shared, let coreID) = launch {
          runtime = shared
          id = coreID
          spawned = false
          inWorkspace = true
        } else {
          runtime = try TerminalRuntime(events: events, daemonURL: daemonURL, home: home)
          guard style.apply(to: runtime) else { throw TerminalSessionError.runtime }
          let mayStart = self.startup.withLock {
            guard !$0.stopping else { return false }
            $0.runtime = runtime
            return true
          }
          guard mayStart else { throw TerminalSessionError.runtime }
          defer { self.startup.withLock { $0.runtime = nil } }
          inWorkspace = false
          switch launch {
          case .spawn(let argv, let cwd):
            id = try runtime.spawn(argv, cwd: cwd, grid: grid, metrics: fonts.metrics)
            spawned = true
          case .attach(let uuid):
            id = try runtime.attach(uuid, grid: grid, metrics: fonts.metrics)
            spawned = false
          case .workspace: preconditionFailure("workspace runtime handled above")
          }
          if visible { _ = anyone_session_set_visible(runtime.raw, id, true) }
        }
        let state = State(
          runtime: runtime, renderer: renderer, id: id, fonts: fonts, grid: grid,
          visible: visible, spawned: spawned, inWorkspace: inWorkspace)
        if inWorkspace { state.resize() }
        self.state = state
        ready = .success((renderer.device, TerminalInputSession(runtime: runtime, id: id)))
      } catch {
        ready = .failure(error)
      }
      DispatchQueue.main.async { done(ready) }
    }
  }

  func rebind(to id: UInt64?, done: (@MainActor @Sendable () -> Void)? = nil) {
    queue.async {
      guard var state = self.state else { return }
      state.id = id
      state.resize()
      self.state = state
      if id != nil, let done { DispatchQueue.main.async(execute: done) }
    }
  }

  func applyStandaloneStyle(_ style: TerminalStyle) {
    queue.async {
      guard let state = self.state, !state.inWorkspace else { return }
      style.apply(to: state.runtime)
    }
  }

  func update(_ size: TerminalSurfaceSize, visible: Bool) {
    queue.async {
      guard var state = self.state else { return }
      if size.width > 0, size.height > 0 {
        let metrics = state.fonts.metrics
        if state.fonts.scale != size.scale || state.fonts.size != size.fontSize {
          state.fonts = TerminalFonts(scale: size.scale, size: size.fontSize)
        }
        let newMetrics = state.fonts.metrics
        let grid = size.grid(newMetrics)
        if grid != state.grid || newMetrics != metrics {
          state.grid = grid
          state.resize()
        }
      }
      if state.visible != visible {
        if !state.inWorkspace, let id = state.id {
          _ = anyone_session_set_visible(state.runtime.raw, id, visible)
        }
        state.visible = visible
      }
      self.state = state
    }
  }

  typealias Reading = (coreID: UInt64, presented: TerminalRenderer.Presentation)

  func draw(
    surface: @escaping @Sendable () -> TerminalRenderer.Surface?,
    focused: Bool, blinkPhase: Bool, suppressCursor: Bool, force: Bool,
    reading: Reading?,
    done: @escaping @MainActor @Sendable (TerminalRenderer.Outcome?, Bool) -> Void
  ) {
    queue.async {
      let result: TerminalRenderer.Outcome?
      var registered = false
      if let s = self.state, s.visible, let id = s.id {
        do {
          let takePresentation: (() -> TerminalRenderer.Presentation)?
          if let reading, reading.coreID == id {
            takePresentation = {
              registered = true
              return reading.presented
            }
          } else {
            takePresentation = nil
          }
          try s.renderer.configure(runtime: s.runtime.raw, fonts: s.fonts)
          result = try s.renderer.draw(
            runtime: s.runtime.raw, id: id, grid: s.grid, fonts: s.fonts,
            focused: focused, blinkPhase: blinkPhase, suppressCursor: suppressCursor,
            force: force, takePresentation: takePresentation, surface: surface)
        } catch {
          result = nil
        }
      } else {
        result = .idle(blinking: false)
      }
      DispatchQueue.main.async { [registered] in done(result, registered) }
    }
  }

  func renderIdentity() async -> (ObjectIdentifier, UInt64)? {
    await withCheckedContinuation { done in
      queue.async {
        done.resume(
          returning: self.state.map { (ObjectIdentifier($0.renderer), $0.renderer.generation) })
      }
    }
  }

  func stop(closeSession: Bool = false, done: @escaping @MainActor @Sendable () -> Void) {
    let startupStop = DispatchGroup()
    if !closeSession {
      let starting = startup.withLock {
        $0.stopping = true
        return $0.runtime != nil
      }
      if starting {
        startupStop.enter()
        DispatchQueue.global(qos: .utility).async {
          var runtime = self.startup.withLock { $0.runtime }
          runtime?.requestStop()
          // The background reference may be the last owner. Release it
          // (including Rust's IO join) before unblocking the render queue.
          runtime = nil
          startupStop.leave()
        }
      }
    }
    queue.async {
      startupStop.wait()
      if closeSession { self.state?.close() }
      self.state = nil  // Joins IO and disconnects; normal App exit keeps the session.
      DispatchQueue.main.async { done() }
    }
  }
}
