import SwiftUI

struct WorkspaceTitleBar: View {
  typealias Detail = WorkspaceTitleBarContent.Detail
  typealias Quota = WorkspaceTitleBarContent.Quota
  var content = WorkspaceTitleBarContent()
  var onDetailChange: (Detail) -> Void = { _ in }

  private let projectColor = Color(red: 0.70, green: 0.86, blue: 0.72)
  private let branchColor = Color(red: 0.90, green: 0.65, blue: 0.75)
  private let modelColor = Color(red: 0.67, green: 0.81, blue: 1)
  private let usedColor = Color(red: 0.73, green: 0.87, blue: 0.68)
  private let tokenColor = Color(red: 0.98, green: 0.77, blue: 0.60)
  private let speedColor = Color(red: 0.52, green: 0.86, blue: 0.88)
  private let memoryColor = Color(red: 0.82, green: 0.71, blue: 0.94)

  var body: some View {
    GeometryReader { geometry in
      // Symmetric side regions keep the capsule centered and leave the native
      // window controls and sidebar toggle clear.
      let sideWidth = geometry.size.width * 0.25 + 5
      ViewThatFits(in: .horizontal) {
        row(.full, sideWidth: sideWidth)
        row(.compact, sideWidth: sideWidth)
        row(.minimal, sideWidth: sideWidth)
      }
      .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
    .overlay(alignment: .bottom) {
      Rectangle().fill(.white.opacity(0.08)).frame(height: 1)
    }
  }

  private func row(_ detail: Detail, sideWidth: CGFloat) -> some View {
    HStack(spacing: 0) {
      project(branchWidth: max(0, (sideWidth - 124) * 0.55))
        .padding(.leading, 116)
        .padding(.trailing, 8)
        .frame(width: sideWidth, alignment: .leading)
      Spacer(minLength: 0)
      if let session = content.session {
        capsule(session, detail: detail)
          .fixedSize(horizontal: detail != .minimal, vertical: false)
      }
      Spacer(minLength: 0)
      Group {
        if detail != .minimal { system(showHistory: detail == .full) }
      }
      .padding(.leading, 8)
      .padding(.trailing, 16)
      .frame(width: sideWidth, alignment: .trailing)
    }
    .onAppear { onDetailChange(detail) }
  }

  private func project(branchWidth: CGFloat) -> some View {
    HStack(spacing: 6) {
      if let name = content.project {
        Text(name)
          .font(.system(size: 12, weight: .semibold))
          .foregroundStyle(projectColor)
          .truncationMode(.middle)
          .help(name)
          .accessibilityLabel("项目 \(name)")
      }
      if let branch = content.branch {
        HStack(spacing: 3) {
          Image(systemName: "arrow.triangle.branch")
            .accessibilityHidden(true)
          Text(branch).truncationMode(.middle)
        }
        .font(.system(size: 10, weight: .medium, design: .monospaced))
        .foregroundStyle(branchColor)
        .frame(maxWidth: branchWidth, alignment: .leading)
        .layoutPriority(1)
        .help(branch)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("分支 \(branch)")
      }
    }
    .lineLimit(1)
  }

  private func capsule(_ session: WorkspaceTitleBarContent.Session, detail: Detail) -> some View {
    HStack(spacing: 8) {
      identity(session, showEffort: detail != .minimal)
      ForEach(session.segments(for: detail)) { segment in
        rule
        metric(segment, showCountdown: detail == .full)
          .fixedSize(horizontal: true, vertical: false)
      }
    }
    .font(.system(size: 11, weight: .medium, design: .monospaced))
    .lineLimit(1)
    .padding(.horizontal, 11)
    .frame(height: 27)
    .background(modelColor.opacity(0.065), in: Capsule())
    .overlay(Capsule().strokeBorder(speedColor.opacity(0.25)))
  }

  private var rule: some View {
    Rectangle()
      .fill(.white.opacity(0.13))
      .frame(width: 1, height: 13)
      .accessibilityHidden(true)
  }

  private func identity(
    _ session: WorkspaceTitleBarContent.Session, showEffort: Bool
  ) -> some View {
    HStack(spacing: 6) {
      if session.agent != "shell" {
        Image(systemName: AgentAppearance.symbol(session.agent))
          .fixedSize()
      }
      Text(session.model ?? AgentAppearance.name(session.agent))
        .truncationMode(.middle)
      if showEffort, let effort = session.effort {
        Text(effort.uppercased())
          .font(.system(size: 9, weight: .bold, design: .monospaced))
          .padding(.horizontal, 5)
          .padding(.vertical, 2)
          .background(modelColor.opacity(0.11), in: RoundedRectangle(cornerRadius: 4))
      }
    }
    .font(.system(size: 12, weight: .semibold))
    .foregroundStyle(modelColor)
    .accessibilityElement(children: .ignore)
    .accessibilityLabel(
      [
        AgentAppearance.name(session.agent),
        session.model.map { "模型 \($0)" },
        (showEffort ? session.effort : nil).map { "档位 \($0)" },
      ].compactMap { $0 }.joined(separator: "，"))
  }

  @ViewBuilder
  private func metric(_ segment: WorkspaceTitleBarContent.Segment, showCountdown: Bool) -> some View
  {
    switch segment {
    case .quota(let quota):
      quotaMeter(quota, showCountdown: showCountdown)
    case .tokens(let tokens):
      Text(WorkspaceTitleBarContent.tokenCount(tokens.total))
        .foregroundStyle(tokenColor)
        .help(tokens.help)
        .accessibilityLabel("本会话 token \(tokens.spoken)")
    case .cost(let dollars):
      let amount = WorkspaceTitleBarContent.cost(dollars)
      Text(amount)
        .foregroundStyle(branchColor)
        .accessibilityLabel("费用 \(String(amount.dropFirst())) 美元")
    case .speed(let speed):
      let value = WorkspaceTitleBarContent.speed(speed)
      Text("\(value) t/s")
        .foregroundStyle(speedColor)
        .accessibilityLabel("输出速度每秒 \(value) token")
    }
  }

  private func quotaMeter(_ quota: Quota, showCountdown: Bool) -> some View {
    let color: Color =
      switch quota.severity {
      case .normal: usedColor
      case .amber: .orange
      case .red: Color(red: 1, green: 0.42, blue: 0.44)
      }
    return HStack(spacing: 5) {
      if let percent = quota.percent {
        ZStack {
          Circle().strokeBorder(.white.opacity(0.16), lineWidth: 1.5)
          Circle()
            .trim(from: 0, to: min(1, max(0, percent / 100)))
            .stroke(color, style: StrokeStyle(lineWidth: 1.5, lineCap: .round))
            .rotationEffect(.degrees(-90))
        }
        .frame(width: 12, height: 12)
      }
      Text(quota.window.rawValue).foregroundStyle(.primary)
      Text(quota.percentText).foregroundStyle(quota.percent == nil ? Color.secondary : color)
      if showCountdown, let countdown = quota.countdown {
        Text(countdown).foregroundStyle(.secondary)
      }
    }
    .accessibilityElement(children: .ignore)
    .accessibilityLabel(quota.accessibilityLabel(showCountdown: showCountdown))
  }

  private func system(showHistory: Bool) -> some View {
    HStack(spacing: 8) {
      if let cpu = content.system.cpuPercent {
        let percent = String(format: "%.0f%%", cpu)
        HStack(spacing: 5) {
          Text("CPU").foregroundStyle(.secondary)
          Text(percent).foregroundStyle(modelColor)
          if showHistory, content.system.cpuHistory.count >= 2 {
            sparkline(content.system.cpuHistory)
          }
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("系统 CPU \(percent)")
      }
      if content.system.memUsedBytes > 0 {
        if content.system.cpuPercent != nil { rule }
        let used = WorkspaceTitleBarContent.gibibytes(content.system.memUsedBytes, places: 1)
        let total = WorkspaceTitleBarContent.gibibytes(content.system.memTotalBytes, places: 0)
        let knownTotal = content.system.memTotalBytes > 0
        HStack(spacing: 5) {
          Text("MEM").foregroundStyle(.secondary)
          Text("\(used)G").foregroundStyle(memoryColor)
        }
        .help(knownTotal ? "已用 \(used) GB / 共 \(total) GB" : "已用 \(used) GB")
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(
          knownTotal ? "内存已用 \(used) GB，共 \(total) GB" : "内存已用 \(used) GB")
      }
    }
    .font(.system(size: 10, weight: .medium, design: .monospaced))
    .fixedSize(horizontal: true, vertical: false)
  }

  private func sparkline(_ samples: [Float]) -> some View {
    Path { path in
      let step = 31.0 / 29
      let offset = Double(30 - samples.count) * step
      for (index, percent) in samples.enumerated() {
        let point = CGPoint(x: offset + Double(index) * step, y: 11 * (1 - Double(percent) / 100))
        if index == 0 { path.move(to: point) } else { path.addLine(to: point) }
      }
    }
    .stroke(modelColor, style: StrokeStyle(lineWidth: 1, lineCap: .round, lineJoin: .round))
    .frame(width: 32, height: 12)
    .accessibilityHidden(true)
  }
}

enum AgentAppearance {
  static let kinds = ["claude", "codex", "agy", "pi", "shell"]

  static func symbol(_ kind: String) -> String {
    switch kind {
    case "claude": "asterisk"
    case "codex": "chevron.left.forwardslash.chevron.right"
    case "agy": "triangle"
    case "pi": "circle.hexagongrid"
    default: "terminal"
    }
  }

  static func name(_ kind: String) -> String { kind == "shell" ? "终端" : kind }
}
