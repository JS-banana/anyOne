import SwiftUI

// Sampling CPU and memory updates only the AppKit sibling. Its reserved
// width must match the views that can receive pointer events.
@MainActor struct WorkspaceToolbarLayout {
  typealias Detail = WorkspaceTitleBarContent.Detail
  static let height: CGFloat = 44
  static let inset: CGFloat = 10
  static let metricsGap: CGFloat = 16
  static let controls: CGFloat = 116
  static let markerWidth: CGFloat = 108
  static let findWidth: CGFloat = 387
  let activityWidth: CGFloat
  let leading: CGFloat
  let pathWidth: CGFloat
  let findX: CGFloat?
  let excerptX: CGFloat?
  let speedX: CGFloat?
  let historyX: CGFloat?
  let settingsX: CGFloat?
  let quotaX: CGFloat
  let quotaWidth: CGFloat
  let detail: Detail
  let dense: Bool
  let showsUsage: Bool
  let showsSpeed: Bool
  let pools: [WorkspaceTitleBarContent.Pool]

  static func trailing(_ detail: Detail) -> CGFloat {
    let tools = inset + 4
    switch detail {
    case .full: return tools + metricsGap + WorkspaceSystemMetricsView.width
    case .compact: return tools + metricsGap + WorkspaceSystemMetricsView.compactWidth
    case .minimal: return tools
    }
  }

  init(
    width: CGFloat, marked: Bool, content: WorkspaceTitleBarContent, metrics: Bool,
    activity: Bool = false, returning: Bool = false, hasTerminal: Bool = false,
    sidebarHidden: Bool = false, hasExcerpt: Bool = false
  ) {
    let base = Self.controls + (marked ? Self.markerWidth + 8 : 0)
    let excerpt: CGFloat = hasTerminal && hasExcerpt ? 34 : 0
    let find: CGFloat = hasTerminal ? 34 + excerpt : 0
    let extra: CGFloat = sidebarHidden ? 68 : 0
    let free = width - base - Self.trailing(.minimal) - find - 12
    activityWidth = activity ? (free - extra >= 530 ? 92 : 36) : 0
    leading = base + activityWidth

    // Reserve stable columns for values up to 100% and readable model + effort tags.
    // Hide system samples before sacrificing the current tool's readings.
    let count = CGFloat(content.pools.reduce(0) { $0 + $1.limits.count })
    let overview = content.agent == nil
    let hasTool = !overview || count > 0 || content.isShell
    let hasUsage = content.compactUsageSummary != nil
    let speed = content.outputSpeed != nil
    let preferredPath: CGFloat = returning ? 300 : 248
    let budget = width - leading - find - preferredPath - extra - 12
    let modelExtra: CGFloat =
      if let display = content.modelDisplay {
        min(156, CGFloat(display.name.count) * 7.2 + 24)
          + (display.effortBadge != nil ? 48 : 0)
      } else {
        76
      }
    let regular: CGFloat =
      if !hasTool {
        0
      } else if overview {
        146 + count * 134
      } else if count == 0 {
        max(168, modelExtra + 38)
      } else {
        max(214, modelExtra + 78) + count * 102
      }
    let speedWidth: CGFloat = 78
    let usageWidth: CGFloat = 96
    let withSpeed = regular + (speed ? speedWidth : 0)
    let withUsageAndSpeed = withSpeed + (hasUsage ? usageWidth : 0)

    if metrics && budget >= withSpeed + Self.trailing(.full) {
      detail = .full
    } else if metrics && budget >= withSpeed + Self.trailing(.compact) {
      detail = .compact
    } else {
      detail = .minimal
    }

    let space = budget - Self.trailing(detail)
    let compact: CGFloat =
      if overview { 132 + count * 104 } else if count == 0 { 92 } else { 142 + count * 88 }
    let compactSpeed = speed && count == 0 && space < withSpeed && space >= compact + speedWidth
    dense = hasTool && (space < regular || compactSpeed)
    showsSpeed = speed && (space >= withSpeed || compactSpeed)
    showsUsage = !dense && hasUsage && space >= withUsageAndSpeed
    if !hasTool {
      quotaWidth = 0
      pools = []
    } else if !dense {
      quotaWidth = regular + (showsUsage ? usageWidth : 0)
      pools = content.pools
    } else if space >= compact || count == 0 {
      quotaWidth = compact
      pools = content.pools
    } else {
      let available = width - leading - Self.trailing(detail) - find - extra - 122
      quotaWidth = min(overview ? 240 : 228, max(128, available))
      pools = content.tightestPool.map { [$0] } ?? []
    }
    let right = width - Self.trailing(detail)
    settingsX = sidebarHidden ? right - 13 : nil
    historyX = sidebarHidden ? right - 47 : nil
    excerptX = excerpt > 0 ? right - extra - 13 : nil
    findX = hasTerminal ? right - extra - excerpt - 13 : nil
    speedX = showsSpeed ? right - extra - find - speedWidth / 2 : nil
    let bound = right - extra - find - (showsSpeed ? speedWidth : 0)
    let leftmost = leading + preferredPath + 12 + quotaWidth / 2
    quotaX = min(bound - quotaWidth / 2, max(leftmost, width / 2))
    pathWidth = max(0, (quotaWidth > 0 ? quotaX - quotaWidth / 2 - 12 : bound) - leading)
  }
}

/// What the title bar shows. The window updates individual fields; SwiftUI
/// redraws the bar only when a field its body read has changed.
@MainActor @Observable
final class WorkspaceTitleBarState {
  var instance: WorkspaceInstance = .standard
  var content = WorkspaceTitleBarContent()
  var showSystemMetrics = false
  var activity: WorkspaceSidebarContent.Activity.Badge?
  var backTitle: String?
  var backIssue: String?
  static let copyLabel = "已拷贝路径"
  var copiedDirectory: WorkspaceDirectory?
  var copyNotice: String? {
    guard let copiedDirectory, content.directory?.hasSameDestination(as: copiedDirectory) == true
    else { return nil }
    return Self.copyLabel
  }
  var searching = false
  var hasExcerpt = false
  var excerptOpen = false
  var sidebarHidden = false
  var hasTerminal = false
  @ObservationIgnored var openActivity: () -> Void = {}
  @ObservationIgnored var goBack: () -> Void = {}
  @ObservationIgnored var openHistory: () -> Void = {}
  @ObservationIgnored var openSettings: () -> Void = {}
  @ObservationIgnored var openFind: () -> Void = {}
  @ObservationIgnored var openExcerpt: () -> Void = {}
  @ObservationIgnored weak var excerptButton: NSView?
  @ObservationIgnored var registerActivity: (NSView) -> Void = { _ in }
  @ObservationIgnored var openPath: () -> Void = {}
  @ObservationIgnored var registerPath: (NSView) -> Void = { _ in }
  @ObservationIgnored var openQuotas: () -> Void = {}
  @ObservationIgnored var registerQuotas: (NSView) -> Void = { _ in }
  @ObservationIgnored var onDetailChange: (WorkspaceTitleBarContent.Detail) -> Void = { _ in }
}

struct WorkspaceTitleBar: View {
  typealias Layout = WorkspaceToolbarLayout
  let state: WorkspaceTitleBarState
  @State private var hoveringPath = false
  @Environment(\.accessibilityReduceMotion) private var reduceMotion

  var body: some View {
    GeometryReader { geometry in
      let instance = state.instance
      let content = state.content
      let activity = state.activity
      let backTitle = state.backTitle
      let backIssue = state.backIssue
      let searching = state.searching
      let slots = Layout(
        width: geometry.size.width, marked: instance.marker != nil,
        content: content, metrics: state.showSystemMetrics,
        activity: activity != nil, returning: backTitle != nil || backIssue != nil,
        hasTerminal: state.hasTerminal, sidebarHidden: state.sidebarHidden,
        hasExcerpt: state.hasExcerpt)
      ZStack(alignment: .leading) {
        if let marker = instance.marker {
          Text(marker)
            .font(.system(size: 11, weight: .bold).monospacedDigit())
            .foregroundStyle(DesignTokens.Semantic.testMarker.color)
            .lineLimit(1)
            .frame(width: Layout.markerWidth, height: 22)
            .background(
              DesignTokens.Semantic.testMarker.color.opacity(0.14),
              in: RoundedRectangle(cornerRadius: DesignTokens.Radius.compact, style: .continuous)
            )
            .padding(.leading, Layout.controls + slots.activityWidth)
        }
        if let activity {
          let color = activity.kind.tint.color
          Button(action: state.openActivity) {
            HStack(spacing: 4) {
              if slots.activityWidth > 36 {
                Text(verbatim: activity.text)
                  .font(.system(size: 11, weight: .semibold).monospacedDigit())
                  .lineLimit(1)
                Image(systemName: "chevron.down").font(.system(size: 9, weight: .semibold))
              } else {
                Image(systemName: "list.bullet.circle").font(.system(size: 14))
              }
            }
            .foregroundStyle(color)
            .frame(width: slots.activityWidth - 8, height: 24)
            .background(
              color.opacity(0.11),
              in: RoundedRectangle(cornerRadius: DesignTokens.Radius.control, style: .continuous)
            )
            .contentShape(Rectangle())
          }
          .buttonStyle(SidebarRowStyle(radius: DesignTokens.Radius.control))
          .accessibilityLabel("活动会话")
          .accessibilityValue(activity.label)
          .help("查看活动会话（⇧⌘J 直接定位）")
          .background(
            WorkspaceControlAnchor(register: state.registerActivity).allowsHitTesting(false)
          )
          .padding(.leading, Layout.controls)
        }
        if let name = content.project {
          let returning = backTitle != nil || backIssue != nil
          let expanded = slots.pathWidth >= 396
          let notice = state.copyNotice
          let noticeRoom: CGFloat = notice == nil ? 0 : 96
          let pathWidth = max(
            0, slots.pathWidth - (returning ? (expanded ? 132 : 34) : 0) - noticeRoom)
          HStack(spacing: 6) {
            if returning {
              let label = backTitle ?? "无法返回"
              let hint = backIssue ?? "返回 \(label)"
              let tint =
                backIssue == nil
                ? DesignTokens.Text.accent.color : DesignTokens.Semantic.waiting.color
              Button(action: state.goBack) {
                HStack(spacing: 5) {
                  Image(
                    systemName: backIssue == nil ? "arrow.uturn.backward" : "exclamationmark.circle"
                  )
                  if expanded {
                    Text(verbatim: label).lineLimit(1).truncationMode(.middle)
                  }
                }
                .font(.system(size: 12, weight: .medium))
                .foregroundStyle(tint)
                .padding(.horizontal, 6)
                .frame(maxWidth: expanded ? 126 : 28, minHeight: 24)
                .background(
                  tint.opacity(0.10),
                  in: RoundedRectangle(
                    cornerRadius: DesignTokens.Radius.control, style: .continuous))
              }
              .buttonStyle(SidebarRowStyle(radius: DesignTokens.Radius.control))
              .accessibilityLabel(hint)
              .help("\(hint)（⌘[）")
            }
            path(name, available: pathWidth)
            if let notice {
              copyConfirmationPill(notice)
                .transition(
                  reduceMotion
                    ? .opacity
                    : .opacity.combined(with: .scale(scale: 0.95)))
            }
          }
          .frame(width: slots.pathWidth, alignment: .leading)
          .padding(.leading, slots.leading)
        }
        if slots.quotaWidth > 0 {
          RemainingQuotaStrip(content: content, layout: slots, open: state.openQuotas)
            .background(
              WorkspaceControlAnchor(register: state.registerQuotas).allowsHitTesting(false)
            )
            .position(x: slots.quotaX, y: geometry.size.height / 2)
            .transition(.opacity)
        }
        if let x = slots.speedX, let speed = content.outputSpeed {
          Text(verbatim: speed)
            .font(.system(size: 11.5, weight: .medium, design: .monospaced))
            .foregroundStyle(DesignTokens.Semantic.running.color)
            .lineLimit(1)
            .frame(width: 76, alignment: .trailing)
            .help(content.speedHelp)
            .position(x: x - 10, y: geometry.size.height / 2)
        }
        if let x = slots.findX {
          tool(
            "magnifyingglass", label: "查找当前终端", shortcut: "⌘F", selected: searching,
            open: state.openFind
          )
          .position(x: x, y: geometry.size.height / 2)
        }
        if let x = slots.excerptX {
          tool(
            "text.bubble", label: "当前会话的最近消息与提示词", selected: state.excerptOpen,
            open: state.openExcerpt
          )
          .background(
            WorkspaceControlAnchor { state.excerptButton = $0 }
              .allowsHitTesting(false)
          )
          .position(x: x, y: geometry.size.height / 2)
        }
        if let x = slots.historyX {
          tool("clock.arrow.circlepath", label: "历史会话", shortcut: "⌘Y", open: state.openHistory)
            .position(x: x, y: geometry.size.height / 2)
        }
        if let x = slots.settingsX {
          tool("gearshape", label: "设置", shortcut: "⌘,", open: state.openSettings)
            .position(x: x, y: geometry.size.height / 2)
        }
      }
      .frame(width: geometry.size.width, height: geometry.size.height, alignment: .leading)
      .onChange(of: slots.detail, initial: true) { _, detail in state.onDetailChange(detail) }
    }
    .background(WorkspaceBackdrop(area: .toolbar))
    .overlay(alignment: .bottom) {
      Rectangle()
        .fill(DesignTokens.Stroke.hairline.color)
        .frame(height: 0.5)
        .accessibilityHidden(true)
    }
  }

  private func tool(
    _ symbol: String, label: String, shortcut: String? = nil, selected: Bool = false,
    open: @escaping () -> Void
  ) -> some View {
    Button(action: open) {
      Image(systemName: symbol)
        .font(.system(size: 14, weight: .regular))
        .foregroundStyle(
          selected ? DesignTokens.Semantic.action.color : DesignTokens.Text.secondary.color
        )
        .frame(width: 28, height: 28)
        .background(
          selected ? DesignTokens.Fill.chip.color : .clear, in: RoundedRectangle(cornerRadius: 7)
        )
        .contentShape(Rectangle())
    }
    .buttonStyle(SidebarRowStyle(radius: DesignTokens.Radius.control))
    .accessibilityLabel(label)
    .accessibilityAddTraits(selected ? .isSelected : [])
    .help(shortcut.map { "\(label)（\($0)）" } ?? label)
  }

  private func copyConfirmationPill(_ text: String) -> some View {
    HStack(spacing: 4) {
      Image(systemName: "checkmark.circle.fill")
        .font(.system(size: 10.5, weight: .semibold))
        .foregroundStyle(DesignTokens.Semantic.success.color)
      Text(verbatim: text)
        .font(.system(size: 11, weight: .medium))
        .foregroundStyle(DesignTokens.Text.primary.color)
    }
    .padding(.horizontal, 7)
    .frame(height: 22)
    .background(DesignTokens.Semantic.success.color.opacity(0.12), in: Capsule())
    .overlay(
      Capsule().strokeBorder(DesignTokens.Semantic.success.color.opacity(0.28), lineWidth: 0.5)
    )
    .fixedSize()
  }

  private func path(_ name: String, available: CGFloat) -> some View {
    let content = state.content
    let location = content.directory?.description
    let help = [
      content.path, content.positionHelp, location,
      content.pools.isEmpty ? content.metricsHelp : nil,
    ]
    .compactMap { $0 }.joined(separator: "\n")
    return Button(action: state.openPath) {
      HStack(spacing: 4) {
        if let title = content.title, available < 108 {
          sessionTitle(title)
        } else {
          Text(name)
            .font(.system(size: 13, weight: .semibold))
            .foregroundStyle(SidebarAppearance.folderColor(content.directory?.projectID ?? 0))
            .lineLimit(1).truncationMode(.middle)
            .frame(maxWidth: min(150, max(44, available * 0.38)), alignment: .leading)
            .fixedSize(horizontal: true, vertical: true)
          if let title = content.title {
            Image(systemName: "chevron.right")
              .font(.system(size: 9, weight: .medium))
              .foregroundStyle(DesignTokens.Text.tertiary.color)
              .padding(.horizontal, 4)
            sessionTitle(title)
          }
        }
        if content.directory != nil, available >= 108 {
          Image(systemName: "chevron.up.chevron.down")
            .font(.system(size: 8.5, weight: .semibold))
            .foregroundStyle(DesignTokens.Text.secondary.color)
            .opacity(hoveringPath ? 0.82 : 0)
            .frame(width: 10)
            .animation(
              MotionTokens.animation(.hover, reduceMotion: reduceMotion), value: hoveringPath
            )
            .accessibilityHidden(true)
        }
      }
      .padding(.leading, 12).padding(.trailing, 6)
      .frame(height: 28)
      .contentShape(Rectangle())
    }
    .buttonStyle(SidebarRowStyle(radius: DesignTokens.Radius.compact))
    .onHover { hoveringPath = $0 }
    .disabled(content.directory == nil)
    .accessibilityLabel(content.path)
    .accessibilityValue(
      [content.positionHelp, location, content.pools.isEmpty ? content.metricsValue : nil]
        .compactMap { $0 }
        .joined(separator: "，")
    )
    .accessibilityHint("打开目录菜单，可在访达中显示、拷贝路径或在此新建会话")
    .help(help)
    .background(WorkspaceControlAnchor(register: state.registerPath).allowsHitTesting(false))
    .frame(maxWidth: .infinity, alignment: .leading)
  }

  private func sessionTitle(_ title: String) -> some View {
    HStack(spacing: 4) {
      Text(title)
        .font(.system(size: 12.5, weight: .medium))
        .foregroundStyle(DesignTokens.Text.secondary.color)
        .lineLimit(1).truncationMode(.middle)
      if let label = state.content.positionLabel { SessionPositionLabel(label: label) }
    }
  }
}
