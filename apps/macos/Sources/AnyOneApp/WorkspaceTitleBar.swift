import SwiftUI

// AppKit places the tools using these same widths. Sampling CPU and memory
// changes only the metrics layers and never recomputes the title layout.
@MainActor enum WorkspaceToolbarLayout {
  static let inset: CGFloat = 10
  static let gap: CGFloat = 3
  static let metricsGap: CGFloat = 12
  static let icon: CGFloat = 28

  static func quotaWidth(_ detail: WorkspaceTitleBarContent.Detail) -> CGFloat {
    detail == .full ? WorkspaceQuotaPopover.buttonWidth : icon
  }

  static func trailing(_ detail: WorkspaceTitleBarContent.Detail) -> CGFloat {
    let controls = inset + WorkspaceHistoryPopover.buttonWidth + icon + 2 * gap + quotaWidth(detail)
    switch detail {
    case .full: return controls + metricsGap + WorkspaceSystemMetricsView.width + 12
    case .compact:
      return controls + metricsGap + WorkspaceSystemMetricsView.width
        - WorkspaceSystemMetricsView.graphSpace + 12
    case .minimal: return controls + 12
    }
  }
}

struct WorkspaceTitleBar: View {
  typealias Detail = WorkspaceTitleBarContent.Detail
  typealias Quota = WorkspaceTitleBarContent.Quota
  var instance: WorkspaceInstance = .standard
  var content = WorkspaceTitleBarContent()
  var openQuotas: () -> Void = {}
  var onDetailChange: (Detail) -> Void = { _ in }

  private let projectColor = Color(red: 0.70, green: 0.86, blue: 0.72)
  private let branchColor = Color(red: 0.90, green: 0.65, blue: 0.75)
  private let modelColor = Color(red: 0.67, green: 0.81, blue: 1)
  private let usedColor = Color(red: 0.73, green: 0.87, blue: 0.68)
  private let tokenColor = Color(red: 0.98, green: 0.77, blue: 0.60)
  private let speedColor = Color(red: 0.52, green: 0.86, blue: 0.88)

  private let controlsWidth: CGFloat = 116
  private let markerWidth: CGFloat = 108
  private var projectLeading: CGFloat {
    controlsWidth + (instance.marker == nil ? 0 : markerWidth + 8)
  }

  var body: some View {
    GeometryReader { geometry in
      let tools = WorkspaceToolbarLayout.trailing(.full)
      ViewThatFits(in: .horizontal) {
        if !content.overview.isEmpty {
          row(.full, sideReserve: tools + overviewWidth)
            .overlay(alignment: .trailing) {
              HStack(spacing: 0) {
                ForEach(content.overview) { overviewItem($0) }
              }
              .padding(.trailing, tools)
            }
        }
        row(.full, sideReserve: tools)
        row(.compact, sideReserve: WorkspaceToolbarLayout.trailing(.compact))
        row(.minimal, sideReserve: WorkspaceToolbarLayout.trailing(.minimal))
      }
      .frame(width: geometry.size.width, height: geometry.size.height)
    }
    .background(WorkspaceBackdrop(area: .toolbar))
    .overlay(alignment: .leading) {
      if let marker = instance.marker {
        Text(marker)
          .font(.system(size: 11, weight: .bold).monospacedDigit())
          .foregroundStyle(Color(red: 1, green: 0.79, blue: 0.41))
          .lineLimit(1)
          .frame(width: markerWidth, height: 23)
          .background(.orange.opacity(0.14), in: RoundedRectangle(cornerRadius: 6))
          .padding(.leading, controlsWidth)
      }
    }
    .overlay(alignment: .bottom) {
      LinearGradient(
        colors: [
          .white.opacity(0.075), SidebarAppearance.highlight.opacity(0.32),
          .white.opacity(0.075), modelColor.opacity(0.23), .white.opacity(0.08),
        ],
        startPoint: .leading, endPoint: .trailing
      )
      .frame(height: 1)
      .accessibilityHidden(true)
    }
  }

  private var overviewWidth: CGFloat {
    content.overview.reduce(0) { $0 + overviewWidth(for: $1) }
  }

  private func overviewWidth(for item: WorkspaceTitleBarContent.Overview) -> CGFloat {
    item.partner ? 106 : 82
  }

  private func overviewItem(_ item: WorkspaceTitleBarContent.Overview) -> some View {
    let limit = item.limit
    let pool = item.agent == "agy" ? (item.partner ? "第三方模型" : "Gemini") : "默认池"
    let label =
      "\(AgentAppearance.name(item.agent)) \(pool) · \(limit.window.spoken)已用 \(limit.percentText)"
    return Button(action: openQuotas) {
      HStack(spacing: 5) {
        AgentIcon(agent: item.agent, size: 15)
        Text((item.partner ? "3P " : "") + limit.window.rawValue)
          .foregroundStyle(.secondary)
        Text(limit.percentText).foregroundStyle(usageColor(limit))
      }
      .font(.system(size: 11, weight: .medium, design: .monospaced))
      .lineLimit(1)
      .frame(width: overviewWidth(for: item), height: 26)
      .contentShape(Rectangle())
    }
    .buttonStyle(.plain)
    .help(label + "，点按查看订阅额度")
    .accessibilityLabel(label)
  }

  private func row(_ detail: Detail, sideReserve: CGFloat) -> some View {
    TitleRowLayout(
      sideReserve: sideReserve, projectLeading: projectLeading, minimal: detail == .minimal
    ) {
      projectName
      projectBranch
        .frame(minWidth: 0, maxWidth: .infinity, alignment: .leading)
        .clipped()
      if let session = content.session {
        capsule(session, detail: detail)
      } else if !content.remaining.isEmpty {
        RemainingQuotaStrip(pools: content.remaining, detail: detail, open: openQuotas)
      } else {
        Color.clear.frame(width: 0, height: 0)
      }
    }
    .onAppear { onDetailChange(detail) }
  }

  @ViewBuilder
  private var projectName: some View {
    if let name = content.project {
      Text(name)
        .font(.system(size: 12, weight: .semibold))
        .foregroundStyle(projectColor)
        .lineLimit(1)
        .truncationMode(.middle)
        .help([name, content.branch].compactMap { $0 }.joined(separator: " · "))
        .accessibilityLabel("项目 \(name)")
    } else {
      Color.clear.frame(width: 0, height: 0)
    }
  }

  @ViewBuilder
  private var projectBranch: some View {
    if let branch = content.branch {
      HStack(spacing: 3) {
        Image(systemName: "arrow.triangle.branch")
          .accessibilityHidden(true)
        Text(branch).lineLimit(1).truncationMode(.middle)
      }
      .font(.system(size: 10, weight: .medium, design: .monospaced))
      .foregroundStyle(branchColor)
      .help(branch)
      .accessibilityElement(children: .ignore)
      .accessibilityLabel("分支 \(branch)")
    } else {
      Color.clear.frame(width: 0, height: 0)
    }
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
    .background {
      let outline = RoundedRectangle(cornerRadius: 13.5, style: .circular)
      outline.fill(modelColor.opacity(0.065))
        .overlay(outline.strokeBorder(speedColor.opacity(0.25)))
    }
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
    let model = session.displayedModel(showEffort: showEffort)
    return HStack(spacing: 6) {
      AgentIcon(agent: session.agent, size: 16)
      Text(model ?? AgentAppearance.name(session.agent))
        .truncationMode(.middle)
      if showEffort, let effort = session.effortBadge {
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
        model.map { "模型 \($0)" },
        (showEffort ? session.effortBadge : nil).map { "档位 \($0)" },
      ].compactMap { $0 }.joined(separator: "，"))
  }

  @ViewBuilder
  private func metric(_ segment: WorkspaceTitleBarContent.Segment, showCountdown: Bool) -> some View
  {
    switch segment {
    case .quota(let quota):
      let label = content.session?.agent == "codex" ? "Codex 默认池" : "订阅额度"
      Button(action: openQuotas) {
        quotaMeter(quota, showCountdown: showCountdown)
      }
      .buttonStyle(.plain)
      .help(
        quota.percent == nil ? "\(label) · 等待更新" : "\(label) · 已用 \(quota.percentText)，点按查看所有账号")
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

  private func usageColor(_ quota: Quota) -> Color {
    switch quota.severity {
    case .normal: usedColor
    case .amber: .orange
    case .red: Color(red: 1, green: 0.42, blue: 0.44)
    }
  }

  private func quotaMeter(_ quota: Quota, showCountdown: Bool) -> some View {
    let color = usageColor(quota)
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

}

// Prefer the project name to a fragment of a branch. Shift the capsule
// only if centering it would crowd the test marker or the trailing buttons.
struct WorkspaceTitleSlots {
  static let gap: CGFloat = 6
  let nameWidth: CGFloat
  let branchWidth: CGFloat
  let center: CGRect

  init(
    width: CGFloat, leading: CGFloat, trailing: CGFloat, name: CGFloat, branch: CGFloat,
    capsule: CGFloat, minimal: Bool
  ) {
    let end = max(0, width - trailing)
    let start = min(end, leading + min(72, name) + 10)
    let maxCapsule = minimal ? max(240, width / 3) : width
    let w = max(0, min(capsule, end - start, maxCapsule))
    let x = min(end - w, max(start, (width - w) / 2))
    center = CGRect(x: x, y: 0, width: w, height: 40)
    let available = max(0, x - leading - 10)
    let branchFits = available >= min(80, name) + Self.gap + min(60, branch)
    branchWidth = branchFits ? min(branch, 120, max(0, available - min(80, name) - Self.gap)) : 0
    nameWidth = min(name, max(0, available - branchWidth - (branchWidth > 0 ? Self.gap : 0)))
  }
}

private struct TitleRowLayout: Layout {
  let sideReserve: CGFloat
  let projectLeading: CGFloat
  let minimal: Bool

  func sizeThatFits(
    proposal: ProposedViewSize, subviews: Subviews, cache: inout ()
  ) -> CGSize {
    let left = projectLeading + min(72, idealWidth(subviews[0])) + 10
    let balanced = max(left + sideReserve, 2 * max(left, sideReserve) - 72)
    return CGSize(width: proposal.width ?? balanced + idealWidth(subviews[2]), height: 40)
  }

  func placeSubviews(
    in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()
  ) {
    let slots = WorkspaceTitleSlots(
      width: bounds.width, leading: projectLeading, trailing: sideReserve,
      name: idealWidth(subviews[0]), branch: idealWidth(subviews[1]),
      capsule: idealWidth(subviews[2]), minimal: minimal)
    subviews[2].place(
      at: CGPoint(x: bounds.minX + slots.center.midX, y: bounds.midY), anchor: .center,
      proposal: ProposedViewSize(width: slots.center.width, height: bounds.height))
    let left = bounds.minX + projectLeading
    subviews[0].place(
      at: CGPoint(x: left, y: bounds.midY), anchor: .leading,
      proposal: ProposedViewSize(width: slots.nameWidth, height: bounds.height))
    subviews[1].place(
      at: CGPoint(x: left + slots.nameWidth + WorkspaceTitleSlots.gap, y: bounds.midY),
      anchor: .leading,
      proposal: ProposedViewSize(width: slots.branchWidth, height: bounds.height))
  }

  private func idealWidth(_ view: LayoutSubview) -> CGFloat {
    view.sizeThatFits(.unspecified).width
  }
}
