import AppKit
import QuartzCore

/// A fixed-size sibling of the title-bar host. Sampling changes only its layers.
@MainActor
final class WorkspaceSystemMetricsView: NSView {
  static let width: CGFloat = 164
  private let cpu = NSView()
  private let memory = NSView()
  private let cpuText = CATextLayer()
  private let memoryText = CATextLayer()
  private let graph = CAShapeLayer()
  private let divider = CALayer()
  private(set) var metrics = WorkspaceSnapshot.SystemMetrics()
  private var detail: WorkspaceTitleBarContent.Detail = .full
  private let font = NSFont.monospacedSystemFont(ofSize: 10, weight: .medium)
  private let cpuColor = NSColor(srgbRed: 0.67, green: 0.81, blue: 1, alpha: 1)
  private let memoryColor = NSColor(srgbRed: 0.82, green: 0.71, blue: 0.94, alpha: 1)
  private let labelColor = NSColor(srgbRed: 0.62, green: 0.64, blue: 0.69, alpha: 1)

  init() {
    super.init(frame: .zero)
    wantsLayer = true
    for (view, text) in [(cpu, cpuText), (memory, memoryText)] {
      view.wantsLayer = true
      view.setAccessibilityElement(true)
      view.setAccessibilityRole(.staticText)
      text.alignmentMode = .right
      view.layer?.addSublayer(text)
      addSubview(view)
    }
    graph.strokeColor = cpuColor.cgColor
    graph.fillColor = nil
    graph.lineWidth = 1
    graph.lineCap = .round
    graph.lineJoin = .round
    graph.frame = CGRect(x: 55, y: 14, width: 32, height: 12)
    cpu.layer?.addSublayer(graph)
    divider.backgroundColor = NSColor(white: 1, alpha: 0.13).cgColor
    layer?.addSublayer(divider)
    updateVisibility()
  }

  required init?(coder: NSCoder) { nil }

  override func viewDidChangeBackingProperties() {
    super.viewDidChangeBackingProperties()
    let scale = window?.backingScaleFactor ?? 1
    cpuText.contentsScale = scale
    memoryText.contentsScale = scale
  }

  func setDetail(_ detail: WorkspaceTitleBarContent.Detail) {
    guard self.detail != detail else { return }
    self.detail = detail
    CATransaction.begin()
    CATransaction.setDisableActions(true)
    updateVisibility()
    CATransaction.commit()
  }

  func update(_ metrics: WorkspaceSnapshot.SystemMetrics) {
    guard self.metrics != metrics else { return }
    let old = self.metrics
    self.metrics = metrics
    CATransaction.begin()
    CATransaction.setDisableActions(true)
    if let percent = metrics.cpuPercent.map({ String(format: "%.0f%%", $0) }),
      percent != old.cpuPercent.map({ String(format: "%.0f%%", $0) })
    {
      cpuText.string = label("CPU", value: percent, color: cpuColor)
      cpu.setAccessibilityLabel("系统 CPU \(percent)")
    }
    if metrics.memUsedBytes > 0 {
      let used = WorkspaceTitleBarContent.gibibytes(metrics.memUsedBytes, places: 1)
      let total = WorkspaceTitleBarContent.gibibytes(metrics.memTotalBytes, places: 0)
      let hasTotal = metrics.memTotalBytes > 0
      let help = hasTotal ? "已用 \(used) GB / 共 \(total) GB" : "已用 \(used) GB"
      if memory.toolTip != help {
        memoryText.string = label("MEM", value: "\(used)G", color: memoryColor)
        memory.toolTip = help
        memory.setAccessibilityLabel(
          hasTotal ? "内存已用 \(used) GB，共 \(total) GB" : "内存已用 \(used) GB")
      }
    }
    if old.cpuHistory != metrics.cpuHistory {
      graph.path = Self.path(metrics.cpuHistory)
    }
    if (old.cpuPercent == nil) != (metrics.cpuPercent == nil)
      || (old.memUsedBytes == 0) != (metrics.memUsedBytes == 0)
    {
      updateVisibility()
    }
    CATransaction.commit()
  }

  private func updateVisibility() {
    let showCPU = metrics.cpuPercent != nil
    let showMemory = metrics.memUsedBytes > 0
    let showGraph = detail == .full
    isHidden = detail == .minimal
    cpu.isHidden = !showCPU
    memory.isHidden = !showMemory
    graph.isHidden = !showGraph
    divider.isHidden = !showCPU || !showMemory

    // Both label slots are wide enough for their longest normal values.
    let memoryWidth: CGFloat = 62
    let cpuWidth: CGFloat = showGraph ? 87 : 50
    let separator: CGFloat = 15
    let memoryLeft = Self.width - memoryWidth
    let cpuRight = showMemory ? memoryLeft - separator : Self.width
    memory.frame = CGRect(x: memoryLeft, y: 0, width: memoryWidth, height: 40)
    cpu.frame = CGRect(x: cpuRight - cpuWidth, y: 0, width: cpuWidth, height: 40)
    memoryText.frame = CGRect(x: 0, y: 12, width: memoryWidth, height: 15)
    cpuText.frame = CGRect(x: 0, y: 12, width: 50, height: 15)
    divider.frame = CGRect(x: memoryLeft - 8, y: 13.5, width: 1, height: 13)
  }

  private func label(_ name: String, value: String, color: NSColor) -> NSAttributedString {
    let text = NSMutableAttributedString(
      string: "\(name) ", attributes: [.font: font, .foregroundColor: labelColor])
    text.append(
      NSAttributedString(string: value, attributes: [.font: font, .foregroundColor: color]))
    return text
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
