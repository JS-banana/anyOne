import SwiftUI

struct RemainingQuotaStrip: View {
  let content: WorkspaceTitleBarContent
  let layout: WorkspaceToolbarLayout
  let open: () -> Void
  @State private var hovering = false
  @Environment(\.colorSchemeContrast) private var systemContrast
  @Environment(\.accessibilityReduceMotion) private var reduceMotion

  var body: some View {
    let dense = layout.dense
    let increased = Theme.contrast(systemContrast) == .increased
    let summary = content.pools.map(\.spoken).joined(separator: "\n")
    let tool = content.agent.map(AgentAppearance.name) ?? "全部额度"
    let help = [
      [tool, content.configuration, content.model].compactMap { $0 }.joined(separator: " · "),
      summary.isEmpty ? nil : summary, content.metricsHelp,
      content.outputSpeed == nil ? nil : content.speedHelp, "点按查看全部额度与重置时间",
    ].compactMap { $0 }.joined(separator: "\n")
    Button(action: open) {
      HStack(spacing: dense ? 7 : 9) {
        HStack(spacing: 5) {
          if let agent = content.agent {
            AgentIcon(agent: agent, size: dense ? 14 : 15)
          }
          if let modelDisplay = content.modelDisplay, !dense {
            Text(verbatim: modelDisplay.name)
              .fontWeight(.semibold)
              .foregroundStyle(DesignTokens.Text.primary.color)
              .truncationMode(.middle)
            if let badge = modelDisplay.effortBadge {
              effortTag(badge)
            }
          } else {
            Text(tool)
              .fontWeight(.semibold)
              .foregroundStyle(DesignTokens.Text.primary.color)
              .fixedSize()
          }
        }
        if !layout.pools.isEmpty {
          rule
          if content.agent != nil {
            Text(content.display.value.rawValue)
              .font(.system(size: 10.5, weight: .medium))
              .foregroundStyle(DesignTokens.Text.tertiary.color)
              .fixedSize()
          }
          ForEach(layout.pools) { pool in
            if content.agent == nil {
              AgentIcon(agent: pool.agent, size: dense ? 14 : 15)
            }
            ForEach(pool.limits, id: \.window) { limit in
              QuotaReading(limit: limit, style: content.display.style, dense: dense)
            }
          }
        }
        if layout.showsUsage, let usageSummary = content.compactUsageSummary {
          rule
          Text(verbatim: usageSummary)
            .font(.system(size: 11, weight: .medium).monospacedDigit())
            .foregroundStyle(DesignTokens.Text.secondary.color)
            .fixedSize()
        }
        if layout.showsSpeed, let speed = content.outputSpeed {
          rule
          Text(verbatim: speed)
            .font(.system(size: 11.5, weight: .semibold).monospacedDigit())
            .foregroundStyle(DesignTokens.Semantic.running.color)
            .minimumScaleFactor(0.85)
            .frame(minWidth: 46, alignment: .trailing)
            .fixedSize()
        }
      }
      .font(.system(size: dense ? 11 : 12, weight: .medium).monospacedDigit())
      .lineLimit(1)
      .padding(.horizontal, dense ? 9 : 11)
      .frame(height: 26)
      .background {
        Capsule()
          .fill(
            hovering
              ? DesignTokens.Surface.field.color : DesignTokens.Surface.field.color.opacity(0.68)
          )
      }
      .overlay {
        Capsule()
          .strokeBorder(
            hovering
              ? DesignTokens.Stroke.control.color : DesignTokens.Stroke.hairline.color,
            lineWidth: increased ? 1 : 0.5)
      }
      .frame(maxWidth: layout.quotaWidth)
      .animation(MotionTokens.animation(.hover, reduceMotion: reduceMotion), value: hovering)
      .contentShape(Capsule())
    }
    .buttonStyle(CapsulePressStyle())
    .onHover { hovering = $0 }
    .accessibilityLabel(content.agent == nil ? tool : tool + "，订阅额度")
    .accessibilityValue(
      [content.configuration, content.model, summary, content.metricsValue]
        .compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: "，")
    )
    .accessibilityHint("查看全部额度与重置时间")
    .help(help)
  }

  private func effortTag(_ text: String) -> some View {
    let shape = RoundedRectangle(cornerRadius: DesignTokens.Radius.micro, style: .continuous)
    return Text(verbatim: text)
      .font(.system(size: 9.5, weight: .semibold))
      .tracking(0.4)
      .foregroundStyle(DesignTokens.Text.secondary.color)
      .padding(.horizontal, 4.5)
      .padding(.vertical, 1.5)
      .background(DesignTokens.Fill.chip.color, in: shape)
      .overlay(shape.strokeBorder(DesignTokens.Stroke.hairline.color, lineWidth: 0.5))
      .fixedSize()
  }

  private var rule: some View {
    Rectangle()
      .fill(DesignTokens.Stroke.subtle.color)
      .frame(width: 0.5, height: 12)
      .accessibilityHidden(true)
  }
}

private struct CapsulePressStyle: ButtonStyle {
  @Environment(\.accessibilityReduceMotion) private var reduceMotion

  func makeBody(configuration: Configuration) -> some View {
    configuration.label
      .scaleEffect(configuration.isPressed && !reduceMotion ? 0.99 : 1)
      .animation(
        MotionTokens.animation(.press, reduceMotion: reduceMotion), value: configuration.isPressed)
  }
}

// The settings sample is drawn by the same meter as the title bar.
struct QuotaReading: View {
  let limit: WorkspaceTitleBarContent.Quota
  let style: QuotaPreferences.Style
  var dense = false
  var showWindow = true
  @Environment(\.accessibilityReduceMotion) private var reduceMotion

  var body: some View {
    let color: Color =
      switch limit.severity {
      case .normal:
        limit.window == .fiveHours
          ? DesignTokens.Semantic.running.color : DesignTokens.Semantic.success.color
      case .amber: DesignTokens.Semantic.waiting.color
      case .red: DesignTokens.Semantic.error.color
      }
    let fraction = CGFloat(limit.displayPercent ?? 0) / 100
    HStack(spacing: dense ? 4 : 6) {
      if showWindow {
        Text(limit.window.rawValue)
          .foregroundStyle(DesignTokens.Text.secondary.color)
      }
      switch style {
      case .ring:
        ZStack {
          Circle().stroke(DesignTokens.Fill.chip.color, lineWidth: 2.2)
          Circle().trim(from: 0, to: fraction)
            .stroke(color, style: StrokeStyle(lineWidth: 2.2, lineCap: .round))
            .rotationEffect(.degrees(-90))
            .animation(
              MotionTokens.animation(.selection, reduceMotion: reduceMotion), value: fraction)
        }
        .frame(width: dense ? 12 : 15, height: dense ? 12 : 15)
      case .bar:
        Capsule().fill(DesignTokens.Fill.chip.color)
          .overlay(alignment: .leading) {
            GeometryReader { geometry in
              Capsule().fill(color)
                .frame(width: geometry.size.width * fraction)
                .animation(
                  MotionTokens.animation(.selection, reduceMotion: reduceMotion), value: fraction)
            }
          }
          .frame(width: dense ? 22 : (showWindow ? 34 : 66), height: showWindow ? 4 : 6)
      case .text: EmptyView()
      }
      if showWindow || style != .bar {
        Text(limit.displayText)
          .fontWeight(.semibold)
          .frame(width: showWindow ? (dense ? 32 : 36) : nil, alignment: .trailing)
          .foregroundStyle(limit.severity == .normal ? DesignTokens.Text.primary.color : color)
      }
    }
    .fixedSize()
    .accessibilityElement(children: .ignore)
    .accessibilityLabel(limit.accessibilityLabel)
  }
}
