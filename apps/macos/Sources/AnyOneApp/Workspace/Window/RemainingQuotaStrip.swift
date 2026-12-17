import SwiftUI

struct RemainingQuotaStrip: View {
  typealias Content = WorkspaceTitleBarContent
  let content: Content
  let open: () -> Void

  var body: some View {
    let dense =
      content.pools.count > 2
      || (content.outputSpeed != nil && content.pools.first?.limits.count == 2)
    let summary = content.pools.map(\.spoken).joined(separator: "\n")
    let help = [
      content.model, summary, content.metricsHelp,
      content.outputSpeed == nil ? nil : content.speedHelp, "点按查看全部额度与重置时间",
    ]
    .compactMap { $0 }.joined(separator: "\n")
    Button(action: open) {
      HStack(spacing: dense ? 5 : 12) {
        ForEach(content.pools) { pool in
          if pool.id != content.pools.first?.id { rule }
          AgentIcon(agent: pool.agent, size: dense ? 15 : 18)
          ForEach(pool.limits, id: \.window) { limit in
            if limit.window != pool.limits.first?.window { rule }
            QuotaReading(limit: limit, style: content.display.style, dense: dense)
          }
        }
        if let speed = content.outputSpeed {
          rule
          Text(speed).foregroundStyle(Theme.highlight.color).minimumScaleFactor(0.85)
        }
      }
      .font(.system(size: dense ? 11 : 12, weight: .medium).monospacedDigit())
      .lineLimit(1)
      .frame(width: WorkspaceToolbarLayout.quotaWidth, height: 28)
      .background(Color.primary.opacity(0.055), in: Capsule())
      .overlay(Capsule().strokeBorder(.primary.opacity(0.10)))
      .contentShape(Capsule())
    }
    .buttonStyle(.plain)
    .accessibilityLabel("订阅" + content.display.value.rawValue + "额度，" + summary)
    .accessibilityValue(
      [content.model, content.metricsValue].compactMap { $0 }.joined(separator: "，")
    )
    .help(help)
  }

  private var rule: some View {
    Rectangle().fill(.primary.opacity(0.20)).frame(width: 1, height: 13)
  }

}

// The settings sample is drawn by the same meter as the title bar.
struct QuotaReading: View {
  let limit: WorkspaceTitleBarContent.Quota
  let style: QuotaPreferences.Style
  var dense = false
  var showWindow = true

  var body: some View {
    let color: Color =
      switch limit.severity {
      case .normal:
        limit.window == .fiveHours ? SidebarAppearance.highlight : Theme.success.color
      case .amber: SidebarAppearance.amber
      case .red: Theme.error.color
      }
    let fraction = CGFloat(limit.displayPercent ?? 0) / 100
    HStack(spacing: dense ? 4 : 7) {
      if showWindow { Text(limit.window.rawValue).foregroundStyle(.secondary) }
      switch style {
      case .ring:
        ZStack {
          Circle().stroke(.primary.opacity(0.13), lineWidth: 2.5)
          Circle().trim(from: 0, to: fraction)
            .stroke(color, style: StrokeStyle(lineWidth: 2.5, lineCap: .round))
            .rotationEffect(.degrees(-90))
        }
        .frame(width: dense ? 12 : 16, height: dense ? 12 : 16)
      case .bar:
        Capsule().fill(.primary.opacity(0.14))
          .overlay(alignment: .leading) {
            GeometryReader { geometry in
              Capsule().fill(color).frame(width: geometry.size.width * fraction)
            }
          }
          .frame(width: dense ? 17 : (showWindow ? 32 : 66), height: showWindow ? 4 : 6)
      case .text: EmptyView()
      }
      if showWindow || style != .bar {
        Text(limit.displayText)
          .foregroundStyle(limit.severity == .normal ? Color.primary : color)
      }
    }
    .fixedSize()
    .accessibilityElement(children: .ignore)
    .accessibilityLabel(limit.accessibilityLabel)
  }
}
