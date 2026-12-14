import SwiftUI

struct RemainingQuotaStrip: View {
  typealias Content = WorkspaceTitleBarContent
  let content: Content
  let open: () -> Void

  var body: some View {
    let dense = content.pools.count > 2
    let summary = content.pools.map(\.spoken).joined(separator: "\n")
    let help = [content.model, summary, content.metricsHelp, "点按查看全部额度与重置时间"]
      .compactMap { $0 }.joined(separator: "\n")
    Button(action: open) {
      HStack(spacing: dense ? 5 : 12) {
        ForEach(content.pools) { pool in
          if pool.id != content.pools.first?.id { rule }
          AgentIcon(agent: pool.agent, size: dense ? 15 : 18)
          ForEach(pool.limits, id: \.window) { limit in
            if limit.window != pool.limits.first?.window { rule }
            meter(limit, dense: dense)
          }
        }
      }
      .font(.system(size: dense ? 11 : 12, weight: .medium).monospacedDigit())
      .lineLimit(1)
      .frame(width: WorkspaceToolbarLayout.quotaWidth, height: 28)
      .background(Color.white.opacity(0.055), in: Capsule())
      .overlay(Capsule().strokeBorder(.white.opacity(0.10)))
      .contentShape(Capsule())
    }
    .buttonStyle(.plain)
    .help(help)
    .accessibilityLabel("订阅剩余额度，" + summary)
    .accessibilityValue(
      [
        content.model,
        content.usage.flatMap { $0.tokens.hasValues ? "本会话 \($0.tokens.spoken) token" : nil },
      ].compactMap { $0 }.joined(separator: "，")
    )
    .accessibilityHint("打开全部额度与重置时间")
  }

  private var rule: some View {
    Rectangle().fill(.white.opacity(0.20)).frame(width: 1, height: 13)
  }

  private func meter(_ limit: Content.Quota, dense: Bool) -> some View {
    let color: Color =
      switch limit.severity {
      case .normal:
        limit.window == .fiveHours ? SidebarAppearance.highlight : SidebarAppearance.color(0x78dbaf)
      case .amber: SidebarAppearance.amber
      case .red: SidebarAppearance.color(0xff858c)
      }
    return HStack(spacing: dense ? 4 : 8) {
      Text(limit.window.rawValue).foregroundStyle(.secondary)
      ZStack {
        Circle().stroke(.white.opacity(0.15), lineWidth: 2.5)
        Circle().trim(from: 0, to: (limit.remaining ?? 0) / 100)
          .stroke(color, style: StrokeStyle(lineWidth: 2.5, lineCap: .round))
          .rotationEffect(.degrees(-90))
      }
      .frame(width: dense ? 12 : 15, height: dense ? 12 : 15)
      Text(limit.remainingText).foregroundStyle(limit.severity == .normal ? Color.primary : color)
    }
  }
}
