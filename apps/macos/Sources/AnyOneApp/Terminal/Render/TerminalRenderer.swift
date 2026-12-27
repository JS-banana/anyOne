import CAnyoneCore
import CoreGraphics
import Foundation
import Metal
import QuartzCore
import os

struct TerminalCursorGeometry: Equatable, Sendable {
  let cellFromTop: CGRect
  let visible: Bool
  let atLiveEdge: Bool
  let textFace: TerminalFonts.TextFace
  let foreground: UInt32
  let background: UInt32
  let metrics: CellMetrics
  let scale: CGFloat

  init(
    frame: AnyoneFrame, metrics: CellMetrics, scale: CGFloat, textFace: TerminalFonts.TextFace,
    cells: UnsafeBufferPointer<AnyoneRenderCell> = .init(start: nil, count: 0)
  ) {
    self.metrics = metrics
    self.scale = scale
    self.textFace = textFace
    let cursor = frame.cursor
    visible = cursor.visible
    atLiveEdge = frame.at_live_edge
    let col = cursor.wide_tail && cursor.x > 0 ? cursor.x - 1 : cursor.x
    cellFromTop = CGRect(
      x: CGFloat(metrics.inset.x + Int(col) * metrics.width) / scale,
      y: CGFloat(metrics.inset.y + Int(cursor.y) * metrics.height) / scale,
      width: CGFloat(metrics.width) / scale, height: CGFloat(metrics.height) / scale)
    let index = Int(cursor.y) * Int(frame.cols) + Int(col)
    let cell = col < frame.cols && cells.indices.contains(index) ? cells[index] : nil
    foreground = cell?.foreground ?? frame.foreground
    if let cell, cell.flags & UInt16(ANYONE_CELL_SELECTED) != 0 {
      background = frame.selection_background
    } else {
      background =
        cell.flatMap { $0.background >> 24 != 0 ? $0.background : nil } ?? frame.background
    }
  }

  func rect(in bounds: CGRect, flipped: Bool) -> CGRect {
    let y = flipped ? bounds.minY + cellFromTop.minY : bounds.maxY - cellFromTop.maxY
    return CGRect(
      x: bounds.minX + cellFromTop.minX, y: y,
      width: cellFromTop.width, height: cellFromTop.height)
  }
}

// The renderer, its runtime's atlas, and all uploads are confined to one
// serial queue (or one caller for a fixture). Only completion handlers touch
// slot semaphores from another thread. No AppKit view is touched here.
final class TerminalRenderer {
  static let pixelFormat: MTLPixelFormat = .bgra8Unorm
  // All supported Metal devices (Apple Silicon) allow at least 8192².
  struct AtlasLimits: Sendable {
    static let standard = Self(initial: 1024, maximum: 8192)
    let initial: Int
    let maximum: Int
  }

  let device: any MTLDevice
  private let atlasLimits: AtlasLimits
  private let commands: any MTLCommandQueue
  private let backgroundPipeline: any MTLRenderPipelineState
  private let glyphPipeline: any MTLRenderPipelineState

  private struct Uniforms {
    var cellSize: SIMD2<UInt32>
    var targetSize: SIMD2<UInt32>
    var origin: SIMD2<UInt32>
    var cols: UInt32
    var slotsPerRow: UInt32
    var cursor: SIMD2<UInt32>
    var cursorStyle: UInt32
    var cursorVisible: UInt32
    var cursorColor: UInt32
    var selectionBackground: UInt32
    var background: UInt32
    var stroke: UInt32
    var underlineY: UInt32
    var strikeY: UInt32
    var baselineY: UInt32
  }

  private final class Slot {
    let available = DispatchSemaphore(value: 1)
    var cells: (any MTLBuffer)?
  }

  typealias Presentation = @Sendable (CFTimeInterval) -> Void

  struct Surface {
    let texture: any MTLTexture
    var present: ((any MTLCommandBuffer, Presentation?) -> Void)?
  }

  enum Outcome: Sendable {
    case idle(blinking: Bool)
    case submitted(TerminalCursorGeometry)
    case noSurface
  }

  private let ring = [Slot(), Slot(), Slot()]
  private var next = 0
  private var latest: (slot: Int, info: AnyoneFrame)?
  private var frameSession: UInt64?
  private var pending = false
  private var paintedCursor: Bool?
  private var lastCommand: (any MTLCommandBuffer)?
  private var atlas: TerminalGlyphAtlas?
  private var atlasScale: CGFloat?
  private var atlasFont: TerminalFont?
  private(set) var generation: UInt64 = 0

  init(atlasLimits: AtlasLimits = .standard) throws {
    self.atlasLimits = atlasLimits
    guard let device = MTLCreateSystemDefaultDevice(), let queue = device.makeCommandQueue() else {
      throw TerminalRenderError.resource
    }
    self.device = device
    commands = queue
    let library = try device.makeDefaultLibrary(bundle: .module)
    func pipeline(vertex: String, fragment: String, blends: Bool) throws
      -> any MTLRenderPipelineState
    {
      guard let vertex = library.makeFunction(name: vertex),
        let fragment = library.makeFunction(name: fragment)
      else { throw TerminalRenderError.resource }
      let descriptor = MTLRenderPipelineDescriptor()
      descriptor.vertexFunction = vertex
      descriptor.fragmentFunction = fragment
      let color = descriptor.colorAttachments[0]!
      color.pixelFormat = Self.pixelFormat
      color.isBlendingEnabled = blends
      color.sourceRGBBlendFactor = .one
      color.destinationRGBBlendFactor = .oneMinusSourceAlpha
      color.sourceAlphaBlendFactor = .one
      color.destinationAlphaBlendFactor = .oneMinusSourceAlpha
      return try device.makeRenderPipelineState(descriptor: descriptor)
    }
    backgroundPipeline = try pipeline(
      vertex: "terminalBackground", fragment: "terminalSolid", blends: false)
    glyphPipeline = try pipeline(vertex: "terminalGlyph", fragment: "terminalInk", blends: true)
  }

  func configure(runtime: OpaquePointer, fonts: TerminalFonts) throws {
    guard
      atlas?.slots.metrics != fonts.metrics || atlasScale != fonts.scale || atlasFont != fonts.size
    else { return }
    try replaceAtlas(runtime: runtime, metrics: fonts.metrics, edge: atlasLimits.initial)
    atlasScale = fonts.scale
    atlasFont = fonts.size
  }

  private func replaceAtlas(runtime: OpaquePointer, metrics: CellMetrics, edge: Int) throws {
    // Don't overlap potentially large old/new textures. Nothing on main waits.
    lastCommand?.waitUntilCompleted()
    lastCommand = nil
    atlas = nil
    atlas = try TerminalGlyphAtlas(device: device, metrics: metrics, edge: edge)
    try reset(runtime: runtime)
  }

  private func reset(runtime: OpaquePointer) throws {
    let slots = atlas!.slots
    generation = anyone_glyphs_reset(runtime, UInt16(slots.columns), UInt16(slots.rows))
    guard generation != 0 else { throw TerminalRenderError.frame }
    latest = nil
    paintedCursor = nil
    pending = false
  }

  func draw(
    runtime: OpaquePointer, id: UInt64, grid: TerminalGrid, fonts: TerminalFonts,
    focused: Bool, blinkPhase: Bool, suppressCursor: Bool = false, force: Bool = false,
    cursorStyleOverride: UInt8? = nil, takePresentation: (() -> Presentation)? = nil,
    surface: () -> Surface?
  ) throws -> Outcome {
    guard atlas != nil else { throw TerminalRenderError.resource }
    // Skip the interval state entirely unless signposts are being recorded.
    let signposter = Log.terminalSignposter
    let signpost = signposter.isEnabled ? signposter.beginInterval("DrawFrame") : nil
    defer { if let signpost { signposter.endInterval("DrawFrame", signpost) } }
    let switching = frameSession != id
    if switching {
      // The ring contains the previous session's cells. Re-copy the new
      // session's cached frame even if it has no VT dirt; keep the atlas.
      latest = nil
      paintedCursor = nil
      pending = false
      frameSession = id
    }
    if switching || takePresentation != nil {
      // A receipt needs a copy made after the request. A forced repaint of
      // cached cells alone can still be showing the previous synchronized block.
      _ = anyone_session_request_frame_copy(runtime, id)
    }
    var copied = false
    let slot = ring[next]
    slot.available.wait()
    do {
      defer { slot.available.signal() }
      var capacity = Self.cellBytes(grid.cols, grid.rows)
      var info = AnyoneFrame()
      var didReset = false
      while true {
        if slot.cells == nil || slot.cells!.length < capacity {
          slot.cells = device.makeBuffer(length: capacity, options: .storageModeShared)
        }
        guard let cells = slot.cells else { throw TerminalRenderError.resource }
        let result = anyone_render_frame(
          runtime, id, cells.contents().assumingMemoryBound(to: AnyoneRenderCell.self),
          cells.length, &info)
        switch result {
        case UInt32(AnyoneUnchanged.rawValue): break
        case UInt32(AnyoneBufferTooSmall.rawValue):
          capacity = Self.cellBytes(info.cols, info.rows)
          continue
        case UInt32(AnyoneAtlasFull.rawValue):
          // Small terminals usually fit at 1024². Grow once before repacking:
          // two disjoint CJK screens can fit separately but otherwise evict
          // each other on every switch. Above 2048², always try repacking.
          let edge = atlas!.edge
          if didReset || edge < min(2048, atlasLimits.maximum) {
            let nextEdge = min(edge * 2, atlasLimits.maximum)
            guard nextEdge > edge else { throw TerminalRenderError.atlasFull }
            try replaceAtlas(runtime: runtime, metrics: fonts.metrics, edge: nextEdge)
            didReset = true
          } else {
            try reset(runtime: runtime)
            didReset = true
          }
          continue
        case UInt32(AnyoneDrawn.rawValue):
          guard info.generation == generation else { throw TerminalRenderError.frame }
          if info.missing_count != 0 {
            // CPU replace(region:) and flag writes must not race the GPU.
            // Single command queue: completing the latest read covers all prior reads.
            lastCommand?.waitUntilCompleted()
            for glyph in UnsafeBufferPointer(start: info.missing, count: info.missing_count) {
              try atlas!.upload(glyph, fonts: fonts)
            }
          }
          info.missing = nil
          info.missing_count = 0
          latest = (next, info)
          copied = true
          next = (next + 1) % ring.count
          pending = true
        case UInt32(AnyoneRenderUnknownSession.rawValue):
          // Workspace close/release can win the race with the next snapshot.
          return .idle(blinking: false)
        default: throw TerminalRenderError.frame
        }
        break
      }
    }
    guard let latest else { return .idle(blinking: false) }
    var info = latest.info
    if let cursorStyleOverride { info.cursor.style = cursorStyleOverride }
    let cursorEnabled = info.cursor.visible && !suppressCursor
    let blinking = focused && cursorEnabled && info.cursor.blinking
    let showCursor = cursorEnabled && (!blinking || blinkPhase)
    pending = pending || force || paintedCursor != showCursor
    guard pending else { return .idle(blinking: blinking) }
    guard let target = surface() else { return .noSurface }
    let drawingSlot = ring[latest.slot]
    drawingSlot.available.wait()
    do {
      let cells = UnsafeBufferPointer(
        start: drawingSlot.cells!.contents().assumingMemoryBound(to: AnyoneRenderCell.self),
        count: Int(info.cols) * Int(info.rows))
      let cursor = TerminalCursorGeometry(
        frame: info, metrics: fonts.metrics, scale: fonts.scale, textFace: fonts.textFace,
        cells: cells)
      let command = try encode(
        target, info: info, slot: drawingSlot, showCursor: showCursor, atlas: atlas!,
        presented: copied && info.at_live_edge && target.present != nil ? takePresentation?() : nil)
      lastCommand = command
      pending = false
      paintedCursor = showCursor
      return .submitted(cursor)
    } catch {
      drawingSlot.available.signal()
      throw error
    }
  }

  private static func cellBytes(_ cols: UInt16, _ rows: UInt16) -> Int {
    Int(cols) * Int(rows) * MemoryLayout<AnyoneRenderCell>.stride
  }

  private func encode(
    _ target: Surface, info: AnyoneFrame, slot: Slot, showCursor: Bool, atlas: TerminalGlyphAtlas,
    presented: Presentation?
  ) throws -> any MTLCommandBuffer {
    let metrics = atlas.slots.metrics
    let pass = MTLRenderPassDescriptor()
    let attachment = pass.colorAttachments[0]!
    attachment.texture = target.texture
    attachment.loadAction = .clear
    attachment.storeAction = .store
    let bg = info.background
    attachment.clearColor = MTLClearColor(
      red: Double(bg & 255) / 255, green: Double(bg >> 8 & 255) / 255,
      blue: Double(bg >> 16 & 255) / 255, alpha: 1)
    guard let command = commands.makeCommandBuffer(),
      let encoder = command.makeRenderCommandEncoder(descriptor: pass)
    else { throw TerminalRenderError.resource }
    let cursor = info.cursor
    var params = Uniforms(
      cellSize: SIMD2(UInt32(metrics.width), UInt32(metrics.height)),
      targetSize: SIMD2(UInt32(target.texture.width), UInt32(target.texture.height)),
      origin: SIMD2(UInt32(metrics.inset.x), UInt32(metrics.inset.y)),
      cols: UInt32(info.cols), slotsPerRow: UInt32(atlas.slots.columns),
      cursor: SIMD2(
        UInt32(cursor.wide_tail && cursor.x > 0 ? cursor.x - 1 : cursor.x), UInt32(cursor.y)),
      cursorStyle: UInt32(cursor.style), cursorVisible: showCursor ? 1 : 0,
      cursorColor: cursor.color, selectionBackground: info.selection_background,
      background: info.background,
      stroke: UInt32(metrics.stroke), underlineY: UInt32(metrics.underlineY),
      strikeY: UInt32(metrics.strikeY), baselineY: UInt32(metrics.height - metrics.baseline))
    let width = target.texture.width - 2 * metrics.inset.x
    let height = target.texture.height - 2 * metrics.inset.y
    if width > 0, height > 0 {
      // Keep padding clear even when the drawable resizes before the PTY.
      encoder.setScissorRect(
        MTLScissorRect(x: metrics.inset.x, y: metrics.inset.y, width: width, height: height))
      let count = Int(info.cols) * Int(info.rows)
      encoder.setVertexBuffer(slot.cells, offset: 0, index: 0)
      encoder.setVertexBytes(&params, length: MemoryLayout<Uniforms>.stride, index: 1)
      encoder.setRenderPipelineState(backgroundPipeline)
      encoder.drawPrimitives(type: .triangle, vertexStart: 0, vertexCount: 6, instanceCount: count)
      encoder.setRenderPipelineState(glyphPipeline)
      encoder.setFragmentBytes(&params, length: MemoryLayout<Uniforms>.stride, index: 1)
      encoder.setFragmentBuffer(atlas.colorFlags, offset: 0, index: 2)
      encoder.setFragmentTexture(atlas.texture, index: 0)
      encoder.drawPrimitives(type: .triangle, vertexStart: 0, vertexCount: 6, instanceCount: count)
    }
    encoder.endEncoding()
    target.present?(command, presented)
    let available = slot.available
    command.addCompletedHandler { _ in available.signal() }
    command.commit()
    return command
  }

  func image(
    runtime: OpaquePointer, id: UInt64, grid: TerminalGrid, fonts: TerminalFonts,
    // The offscreen tests can exercise hollow-block rendering, which has no DECSCUSR code.
    suppressCursor: Bool = false, cursorStyleOverride: UInt8? = nil
  ) throws -> CGImage {
    let metrics = fonts.metrics
    try configure(runtime: runtime, fonts: fonts)
    let size = metrics.surfaceSize(grid)
    let (width, height) = (size.x, size.y)
    // Bound also the CPU readback, independent of the driver's texture limit.
    guard width <= 8192, height <= 8192 else { throw TerminalRenderError.resource }
    let descriptor = MTLTextureDescriptor.texture2DDescriptor(
      pixelFormat: Self.pixelFormat, width: width, height: height, mipmapped: false)
    descriptor.storageMode = .shared
    descriptor.usage = .renderTarget
    guard let texture = device.makeTexture(descriptor: descriptor) else {
      throw TerminalRenderError.resource
    }
    func drawImage() throws -> Outcome {
      try draw(
        runtime: runtime, id: id, grid: grid, fonts: fonts, focused: false, blinkPhase: true,
        suppressCursor: suppressCursor, force: true, cursorStyleOverride: cursorStyleOverride
      ) {
        Surface(texture: texture)
      }
    }
    let deadline = CACurrentMediaTime() + 1.2
    var result = try drawImage()
    while case .idle = result {
      // The stream can end inside a hold. Probe until the core's timeout
      // rather than depending on one sleep at exactly the hold boundary.
      let remaining = deadline - CACurrentMediaTime()
      guard remaining > 0 else { break }
      Thread.sleep(forTimeInterval: min(0.02, remaining))
      result = try drawImage()
    }
    guard case .submitted = result, let command = lastCommand else {
      throw TerminalRenderError.frame
    }
    command.waitUntilCompleted()
    guard command.status == .completed else { throw TerminalRenderError.frame }
    let row = width * 4
    var data = Data(count: row * height)
    data.withUnsafeMutableBytes { bytes in
      texture.getBytes(
        bytes.baseAddress!, bytesPerRow: row,
        from: MTLRegionMake2D(0, 0, width, height), mipmapLevel: 0)
    }
    let bitmap = CGBitmapInfo.byteOrder32Little.union(
      CGBitmapInfo(rawValue: CGImageAlphaInfo.premultipliedFirst.rawValue))
    guard let provider = CGDataProvider(data: data as CFData),
      let space = CGColorSpace(name: CGColorSpace.sRGB),
      let image = CGImage(
        width: width, height: height, bitsPerComponent: 8, bitsPerPixel: 32,
        bytesPerRow: row, space: space, bitmapInfo: bitmap, provider: provider,
        decode: nil, shouldInterpolate: false, intent: .defaultIntent)
    else { throw TerminalRenderError.resource }
    return image
  }
}

enum TerminalRenderError: Error {
  case resource, frame, atlasFull
}
