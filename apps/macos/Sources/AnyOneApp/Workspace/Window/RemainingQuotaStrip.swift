import SwiftUI

struct RemainingQuotaStrip: View {
  let content: WorkspaceTitleBarContent
  let layout: WorkspaceToolbarLayout
  let open: () -> Void

  var body: some View {
    let dense = layout.dense
    let summary = content.pools.map(\.spoken).joined(separator: "\n")
    let tool = content.agent.map(AgentAppearance.name) ?? "全部额度"
    let help = [
      [tool, content.configuration, content.model].compactMap { $0 }.joined(separator: " · "),
      summary.isEmpty ? nil : summary, content.metricsHelp,
      content.outputSpeed == nil ? nil : content.speedHelp, "点按查看全部额度与重置时间",
    ].compactMap { $0 }.joined(separator: "\n")
    Button(action: open) {
      HStack(spacing: dense ? 7 : 10) {
        HStack(spacing: 6) {
          if let agent = content.agent {
            AgentIcon(agent: agent, size: dense ? 15 : 17)
          }
          Text(tool).fontWeight(.semibold).fixedSize()
          if !dense, let label = content.toolDetail {
            Text(verbatim: label)
              .foregroundStyle(Theme.neutral.color)
              .truncationMode(.middle)
              .frame(maxWidth: 78, alignment: .leading)
          }
        }
        if !layout.pools.isEmpty {
          rule
          Text(content.display.value.rawValue)
            .font(.system(size: 11, weight: .medium))
            .foregroundStyle(Theme.neutral.color).fixedSize()
          ForEach(layout.pools) { pool in
            if content.agent == nil {
              AgentIcon(agent: pool.agent, size: dense ? 15 : 17)
            }
            ForEach(pool.limits, id: \.window) { limit in
              QuotaReading(limit: limit, style: content.display.style, dense: dense)
            }
          }
        }
        if layout.showsSpeed, let speed = content.outputSpeed {
          rule
          HStack(spacing: 8) {
            Text("近期均速").font(.system(size: 11)).foregroundStyle(Theme.neutral.color)
              .fixedSize()
            Text(speed).foregroundStyle(Theme.highlight.color).fontWeight(.semibold)
              .minimumScaleFactor(0.85)
              .frame(width: 62, alignment: .trailing)
          }
        }
      }
      .font(.system(size: dense ? 11 : 12, weight: .medium).monospacedDigit())
      .lineLimit(1)
      .padding(.horizontal, dense ? 7 : 11)
      .frame(width: layout.quotaWidth, height: 30)
      .background(.primary.opacity(0.04), in: SidebarAppearance.row)
      .overlay(SidebarAppearance.row.strokeBorder(.primary.opacity(0.11)))
      .contentShape(Rectangle())
    }
    .buttonStyle(.plain)
    .accessibilityLabel(content.agent == nil ? tool : tool + "，订阅额度")
    .accessibilityValue(
      [content.configuration, content.model, summary, content.metricsValue]
        .compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: "，")
    )
    .accessibilityHint("查看全部额度与重置时间")
    .help(help)
  }

  private var rule: some View {
    Rectangle().fill(.primary.opacity(0.15)).frame(width: 1, height: 15)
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
      if showWindow { Text(limit.window.rawValue).foregroundStyle(Theme.neutral.color) }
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
          .frame(width: dense ? 22 : (showWindow ? 36 : 66), height: showWindow ? 4 : 6)
      case .text: EmptyView()
      }
      if showWindow || style != .bar {
        Text(limit.displayText)
          .fontWeight(.semibold)
          .frame(width: showWindow ? (dense ? 33 : 38) : nil, alignment: .trailing)
          .foregroundStyle(limit.severity == .normal ? Color.primary : color)
      }
    }
    .fixedSize()
    .accessibilityElement(children: .ignore)
    .accessibilityLabel(limit.accessibilityLabel)
  }
}
