import SwiftUI

/// The unselected workspace uses remaining percentages exclusively.
/// Keep the same window and pool labels in the accessible description.
struct RemainingQuotaStrip: View {
  typealias Content = WorkspaceTitleBarContent
  let pools: [Content.RemainingPool]
  let detail: Content.Detail
  let open: () -> Void

  private var capacity: Int {
    switch detail {
    case .full: pools.count
    case .compact: min(pools.count, 4)
    case .minimal:
      pools.count == 4 && pools.allSatisfy({ $0.number == nil }) ? 4 : min(pools.count, 3)
    }
  }

  var body: some View {
    let compact = detail == .minimal
    let summary = pools.map(\.spoken).joined(separator: "\n")
    return Button(action: open) {
      HStack(spacing: compact ? 6 : 9) {
        Text(compact ? "最低余量" : "剩余")
          .font(.system(size: compact ? 10 : 11, weight: .medium))
          .foregroundStyle(.secondary)
        ForEach(pools.prefix(capacity)) { pool in
          if !compact { Rectangle().fill(.white.opacity(0.16)).frame(width: 1, height: 14) }
          HStack(spacing: compact ? 3 : 5) {
            AgentIcon(agent: pool.agent, size: compact ? 14 : 16)
            if let number = pool.number {
              Text("#\(number)").font(.system(size: 9)).foregroundStyle(.secondary)
            }
            if pool.partner {
              Text("3P").font(.system(size: 9, weight: .semibold))
                .foregroundStyle(.secondary)
            }
            switch detail {
            case .full:
              ForEach(pool.limits, id: \.window) { value($0) }
            case .compact:
              VStack(alignment: .leading, spacing: 0) {
                ForEach(pool.limits, id: \.window) { value($0) }
              }
            case .minimal:
              if let limit = Content.Quota.tightest(in: pool.limits) {
                value(limit)
              }
            }
          }
        }
        if pools.count > capacity {
          Text("+\(pools.count - capacity)").foregroundStyle(.secondary)
        }
      }
      .font(.system(size: detail == .full ? 11 : 10, weight: .medium, design: .monospaced))
      .lineLimit(1)
      .fixedSize(horizontal: true, vertical: true)
      .padding(.horizontal, compact ? 7 : 10)
      .frame(height: detail == .compact ? 32 : 27)
      .background(Color.white.opacity(0.045), in: Capsule())
      .overlay(Capsule().strokeBorder(.white.opacity(0.13)))
      .contentShape(Rectangle())
    }
    .buttonStyle(.plain)
    .help((compact ? "显示各额度池中最低的剩余比例\n" : "") + summary + "\n点按查看全部额度与重置时间")
    .accessibilityElement(children: .ignore)
    .accessibilityLabel("订阅剩余额度，" + summary)
    .accessibilityHint("打开全部额度与重置时间")
  }

  private func value(_ limit: Content.Quota) -> some View {
    let color: Color =
      switch limit.severity {
      case .normal: Color(red: 0.64, green: 0.88, blue: 0.78)
      case .amber: Color(red: 1, green: 0.76, blue: 0.42)
      case .red: Color(red: 1, green: 0.52, blue: 0.55)
      }
    return HStack(spacing: 3) {
      if detail != .minimal { Text(limit.window.rawValue).foregroundStyle(.secondary) }
      Text(limit.remainingText).foregroundStyle(color)
    }
  }
}
