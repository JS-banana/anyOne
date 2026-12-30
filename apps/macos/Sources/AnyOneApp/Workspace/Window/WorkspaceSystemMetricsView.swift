import AppKit
import CoreText
import QuartzCore

/// A fixed-size sibling of the title-bar host. Sampling changes only its layers.
@MainActor
final class WorkspaceSystemMetricsView: NSView {
  static let compactWidth: CGFloat = 127
  private static let graphSpace: CGFloat = 37
  private static let rateWidth: CGFloat = 68
  static let width = compactWidth + graphSpace + rateWidth * 2
  private let cpu = NSView()
  private let memory = NSView()
  private let download = NSView()
  private let upload = NSView()
  private let cpuText = CALayer()
  private let memoryText = CALayer()
  private let downText = CALayer()
  private let upText = CALayer()
  private let graph = CAShapeLayer()
  private let divider = CALayer()
  private(set) var metrics = WorkspaceSnapshot.SystemMetrics()
  private var detail: WorkspaceTitleBarContent.Detail = .full
  private let font = NSFont.monospacedSystemFont(ofSize: 10, weight: .medium) as CTFont
  private var textScale: CGFloat = 2
  private var cpuLabels: [Int: CGImage] = [:]
  private let cpuColor = Theme.cpu.native
  private let memoryColor = Theme.memory.native
  private let labelColor = Theme.metricsLabel.native

  init() {
    super.init(frame: .zero)
    wantsLayer = true
    for (view, text) in [
      (cpu, cpuText), (memory, memoryText), (download, downText), (upload, upText),
    ] {
      view.wantsLayer = true
      view.setAccessibilityElement(true)
      view.setAccessibilityRole(.staticText)
      text.contentsScale = textScale
      text.actions = ["contents": NSNull(), "bounds": NSNull(), "position": NSNull()]
      view.layer?.addSublayer(text)
      addSubview(view)
    }
    graph.actions = ["path": NSNull(), "hidden": NSNull()]
    graph.strokeColor = cpuColor.cgColor
    graph.fillColor = nil
    graph.lineWidth = 1
    graph.lineCap = .round
    graph.lineJoin = .round
    graph.frame = CGRect(x: 55, y: WorkspaceToolbarLayout.height / 2 - 6, width: 32, height: 12)
    cpu.layer?.addSublayer(graph)
    divider.actions = ["hidden": NSNull()]
    divider.backgroundColor = NSColor.labelColor.withAlphaComponent(0.13).cgColor
    layer?.addSublayer(divider)
    updateVisibility()
  }

  required init?(coder: NSCoder) { nil }

  // The compact title borrows the graph's space. Keep only the visible
  // metric labels in the hit path so the underlying quotas remain clickable.
  override func hitTest(_ point: NSPoint) -> NSView? {
    let hit = super.hitTest(point)
    return hit === self ? nil : hit
  }

  override func viewDidChangeEffectiveAppearance() {
    super.viewDidChangeEffectiveAppearance()
    effectiveAppearance.performAsCurrentDrawingAppearance {
      graph.strokeColor = cpuColor.cgColor
      divider.backgroundColor = NSColor.labelColor.withAlphaComponent(0.13).cgColor
      cpuLabels.removeAll(keepingCapacity: true)
      if detail != .minimal { updateLabels(previous: WorkspaceSnapshot.SystemMetrics()) }
    }
  }

  override func viewDidChangeBackingProperties() {
    super.viewDidChangeBackingProperties()
    let scale = window?.backingScaleFactor ?? 2
    guard scale != textScale else { return }
    textScale = scale
    cpuLabels.removeAll(keepingCapacity: true)
    cpuText.contentsScale = scale
    memoryText.contentsScale = scale
    downText.contentsScale = scale
    upText.contentsScale = scale
    if detail != .minimal { updateLabels(previous: WorkspaceSnapshot.SystemMetrics()) }
  }

  func setDetail(_ detail: WorkspaceTitleBarContent.Detail) {
    guard self.detail != detail else { return }
    let wasHidden = self.detail == .minimal
    self.detail = detail
    if wasHidden || detail == .full {
      updateLabels(previous: WorkspaceSnapshot.SystemMetrics())
      graph.path = Self.path(metrics.cpuHistory)
    }
    updateVisibility()
  }

  func update(_ metrics: WorkspaceSnapshot.SystemMetrics) {
    guard self.metrics != metrics else { return }
    let old = self.metrics
    self.metrics = metrics
    guard detail != .minimal else { return }
    updateLabels(previous: old)
    if old.cpuHistory != metrics.cpuHistory {
      graph.path = Self.path(metrics.cpuHistory)
    }
    if (old.cpuPercent == nil) != (metrics.cpuPercent == nil)
      || (old.memUsedBytes == 0) != (metrics.memUsedBytes == 0)
      || (old.network == nil) != (metrics.network == nil)
    {
      updateVisibility()
    }
  }

  private func updateLabels(previous: WorkspaceSnapshot.SystemMetrics) {
    if let percent = metrics.cpuPercent.map(Self.roundedPercent),
      percent != previous.cpuPercent.map(Self.roundedPercent)
    {
      let text = "\(percent)%"
      if cpuLabels[percent] == nil {
        if cpuLabels.count == 24 { cpuLabels.removeAll(keepingCapacity: true) }
        cpuLabels[percent] = labelImage("CPU", value: text, color: cpuColor, width: 50)
      }
      cpuText.contents = cpuLabels[percent]
      cpu.setAccessibilityLabel("系统 CPU \(text)")
    }

    let used = Self.memoryUnits(metrics.memUsedBytes, multiplier: 10)
    let total = Self.memoryUnits(metrics.memTotalBytes, multiplier: 1)
    let useChanged =
      used != Self.memoryUnits(previous.memUsedBytes, multiplier: 10)
      || (metrics.memUsedBytes == 0) != (previous.memUsedBytes == 0)
    let totalChanged =
      total != Self.memoryUnits(previous.memTotalBytes, multiplier: 1)
      || (metrics.memTotalBytes == 0) != (previous.memTotalBytes == 0)
    if metrics.memUsedBytes > 0, useChanged || totalChanged {
      let text = "\(used / 10).\(used % 10)"
      let hasTotal = metrics.memTotalBytes > 0
      if useChanged {
        memoryText.contents = labelImage("MEM", value: "\(text)G", color: memoryColor, width: 62)
      }
      memory.toolTip = hasTotal ? "已用 \(text) GB / 共 \(total) GB" : "已用 \(text) GB"
      memory.setAccessibilityLabel(
        hasTotal ? "内存已用 \(text) GB，共 \(total) GB" : "内存已用 \(text) GB")
    }
    if detail == .full, let rates = metrics.network, rates != previous.network {
      let down = Self.rate(rates.down)
      let up = Self.rate(rates.up)
      downText.contents = labelImage("↓", value: down, color: cpuColor, width: Self.rateWidth)
      upText.contents = labelImage("↑", value: up, color: memoryColor, width: Self.rateWidth)
      download.setAccessibilityLabel("下载 \(down)")
      upload.setAccessibilityLabel("上传 \(up)")
      download.toolTip = "本机 en 接口 · 下载 \(down) · 上传 \(up)"
      upload.toolTip = download.toolTip
    }
  }

  static func rate(_ bytes: UInt64) -> String {
    if bytes < 1000 { return "\(bytes)B/s" }
    var value = Double(bytes) / 1000
    var unit = "K"
    for next in ["M", "G", "T"] where value >= 999.5 {
      value /= 1000
      unit = next
    }
    return String(format: value < 99.95 ? "%.1f" : "%.0f", value) + unit + "B/s"
  }

  private static func roundedPercent(_ percent: Float) -> Int {
    Int(percent.rounded(.toNearestOrEven))
  }

  static func memoryUnits(_ bytes: UInt64, multiplier: Double) -> UInt64 {
    UInt64((Double(bytes) / Double(1 << 30) * multiplier).rounded(.toNearestOrEven))
  }

  private func updateVisibility() {
    let showCPU = metrics.cpuPercent != nil
    let showMemory = metrics.memUsedBytes > 0
    let showGraph = detail == .full
    isHidden = detail == .minimal
    cpu.isHidden = !showCPU
    memory.isHidden = !showMemory
    download.isHidden = !showGraph || metrics.network == nil
    upload.isHidden = download.isHidden
    graph.isHidden = !showGraph
    divider.isHidden = !showCPU || !showMemory

    // Both label slots are wide enough for their longest normal values.
    let memoryWidth: CGFloat = 62
    let cpuWidth: CGFloat = showGraph ? 50 + Self.graphSpace : 50
    let height = WorkspaceToolbarLayout.height
    let labelY = (height - 16) / 2
    let separator: CGFloat = 15
    let right = showGraph ? Self.width - Self.rateWidth * 2 : Self.width
    let memoryLeft = right - memoryWidth
    let cpuRight = showMemory ? memoryLeft - separator : right
    memory.frame = CGRect(x: memoryLeft, y: 0, width: memoryWidth, height: height)
    cpu.frame = CGRect(x: cpuRight - cpuWidth, y: 0, width: cpuWidth, height: height)
    memoryText.frame = CGRect(x: 0, y: labelY, width: memoryWidth, height: 15)
    cpuText.frame = CGRect(x: 0, y: labelY, width: 50, height: 15)
    download.frame = CGRect(x: right, y: 0, width: Self.rateWidth, height: height)
    upload.frame = download.frame.offsetBy(dx: Self.rateWidth, dy: 0)
    downText.frame = CGRect(x: 0, y: labelY, width: Self.rateWidth, height: 15)
    upText.frame = downText.frame
    divider.frame = CGRect(x: memoryLeft - 8, y: (height - 13) / 2, width: 1, height: 13)
  }

  // Publish pixels directly. CATextLayer prepares its own backing store and
  // re-typesets on each change, even with a fixed-size view around it.
  private func labelImage(
    _ name: String, value: String, color: NSColor, width: CGFloat
  ) -> CGImage? {
    let colorSpace = CGColorSpace(name: CGColorSpace.sRGB)!
    guard
      let context = CGContext(
        data: nil, width: Int(width * textScale), height: Int(15 * textScale),
        bitsPerComponent: 8, bytesPerRow: 0, space: colorSpace,
        bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
    else { return nil }
    context.scaleBy(x: textScale, y: textScale)
    let prefix = line("\(name) ", color: labelColor)
    let suffix = line(value, color: color)
    let prefixWidth = CTLineGetTypographicBounds(prefix, nil, nil, nil)
    let suffixWidth = CTLineGetTypographicBounds(suffix, nil, nil, nil)
    context.textPosition = CGPoint(x: width - prefixWidth - suffixWidth, y: 4)
    CTLineDraw(prefix, context)
    context.textPosition = CGPoint(x: width - suffixWidth, y: 4)
    CTLineDraw(suffix, context)
    return context.makeImage()
  }

  private func line(_ text: String, color: NSColor) -> CTLine {
    CTLineCreateWithAttributedString(
      NSAttributedString(
        string: text,
        attributes: [
          NSAttributedString.Key(kCTFontAttributeName as String): font,
          NSAttributedString.Key(kCTForegroundColorAttributeName as String): color.cgColor,
        ]))
  }

  private static func path(_ samples: [Float]) -> CGPath? {
    guard samples.count >= 2 else { return nil }
    let path = CGMutablePath()
    let step = 31.0 / 29
    let offset = Double(30 - samples.count) * step
    for (index, percent) in samples.enumerated() {
      let point = CGPoint(x: offset + Double(index) * step, y: 11 * Double(percent) / 100)
      if index == 0 { path.move(to: point) } else { path.addLine(to: point) }
    }
    return path
  }
}
