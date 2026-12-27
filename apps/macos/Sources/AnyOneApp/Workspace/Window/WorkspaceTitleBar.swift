import SwiftUI

// Sampling CPU and memory updates only the AppKit sibling. Its reserved
// width must match the views that can receive pointer events.
@MainActor struct WorkspaceToolbarLayout {
  typealias Detail = WorkspaceTitleBarContent.Detail
  static let inset: CGFloat = 10
  static let metricsGap: CGFloat = 12
  static let controls: CGFloat = 116
  static let markerWidth: CGFloat = 108
  static let findWidth: CGFloat = 308
  let activityWidth: CGFloat
  let leading: CGFloat
  let pathWidth: CGFloat
  let findX: CGFloat?
  let quotaX: CGFloat
  let quotaWidth: CGFloat
  let detail: Detail
  let dense: Bool
  let showsUsage: Bool
  let showsSpeed: Bool
  let pools: [WorkspaceTitleBarContent.Pool]

  static func trailing(_ detail: Detail) -> CGFloat {
    let tools = inset + WorkspaceHistoryPopover.buttonWidth + 12
    switch detail {
    case .full: return tools + metricsGap + WorkspaceSystemMetricsView.width
    case .compact: return tools + metricsGap + WorkspaceSystemMetricsView.compactWidth
    case .minimal: return tools
    }
  }

  init(
    width: CGFloat, marked: Bool, content: WorkspaceTitleBarContent, metrics: Bool,
    activity: Bool = false, returning: Bool = false, hasTerminal: Bool = false,
    searching: Bool = false
  ) {
    let base = Self.controls + (marked ? Self.markerWidth + 8 : 0)
    let find: CGFloat = hasTerminal && !searching ? 34 : 0
    let free = width - base - Self.trailing(.minimal) - find - 12
    activityWidth = activity ? (free >= Self.findWidth + 76 + 92 ? 92 : 36) : 0
    leading = base + activityWidth

    // Reserve stable columns for values up to 100% and readable model + effort tags.
    // Hide system samples before sacrificing the current tool's readings.
    let count = CGFloat(content.pools.reduce(0) { $0 + $1.limits.count })
    let overview = content.agent == nil
    let hasTool = !overview || count > 0
    let hasUsage = content.compactUsageSummary != nil
    let speed = content.outputSpeed != nil
    let preferredPath: CGFloat = returning ? 286 : 248
    let budget = width - leading - find - preferredPath - 12
    let modelExtra: CGFloat =
      if let display = content.modelDisplay {
        min(136, CGFloat(display.name.count) * 7.2 + 24)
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
        max(198, modelExtra + 78) + count * 102
      }
    let speedWidth: CGFloat = 78
    let usageWidth: CGFloat = 96
    let withSpeed = regular + (speed ? speedWidth : 0)
    let withUsageAndSpeed = withSpeed + (hasUsage ? usageWidth : 0)

    if metrics && !searching && budget >= withSpeed + Self.trailing(.full) {
      detail = .full
    } else if metrics && !searching && budget >= withSpeed + Self.trailing(.compact) {
      detail = .compact
    } else {
      detail = .minimal
    }

    let space = budget - Self.trailing(detail)
    let compact: CGFloat =
      if overview { 132 + count * 104 } else if count == 0 { 92 } else { 142 + count * 88 }
    let compactSpeed = speed && count == 0 && space < withSpeed && space >= compact + speedWidth
    dense = !searching && hasTool && (space < regular || compactSpeed)
    showsSpeed = !searching && speed && (space >= withSpeed || compactSpeed)
    showsUsage = !searching && !dense && hasUsage && space >= withUsageAndSpeed
    if searching || !hasTool {
      quotaWidth = 0
      pools = []
    } else if !dense {
      quotaWidth = regular + (showsUsage ? usageWidth : 0) + (showsSpeed ? speedWidth : 0)
      pools = content.pools
    } else if space >= compact || count <= 1 {
      quotaWidth = compact + (compactSpeed ? speedWidth : 0)
      pools = content.pools
    } else {
      quotaWidth = overview ? 240 : 228
      pools = content.tightestPool.map { [$0] } ?? []
    }
    let right = width - Self.trailing(detail)
    findX = find > 0 ? right - 13 : nil
    let rightAnchoredX = right - find - quotaWidth / 2
    // Float centered over the workspace when wide; hug trailing edge smoothly as space narrows.
    let centeredX = width * 0.56
    let minCenterX = leading + preferredPath + 12 + quotaWidth / 2
    if quotaWidth > 0 && rightAnchoredX >= minCenterX {
      quotaX = min(rightAnchoredX, max(minCenterX, centeredX))
    } else {
      quotaX = rightAnchoredX
    }
    let occupied = searching ? Self.findWidth : quotaWidth
    let rightBound = searching ? right - find - occupied - 12 : quotaX - quotaWidth / 2 - 12
    pathWidth = max(0, (occupied > 0 ? rightBound : right - find) - leading)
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
  var hasTerminal = false
  @ObservationIgnored var openActivity: () -> Void = {}
  @ObservationIgnored var goBack: () -> Void = {}
  @ObservationIgnored var openFind: () -> Void = {}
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
        hasTerminal: state.hasTerminal, searching: searching)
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
          .buttonStyle(SidebarRowStyle(radius: DesignTokens.Radius.control, pressScale: 0.985))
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
              .buttonStyle(SidebarRowStyle(radius: DesignTokens.Radius.control, pressScale: 0.985))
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
        if let x = slots.findX {
          Button(action: state.openFind) {
            Image(systemName: "magnifyingglass")
              .font(.system(size: 13, weight: .medium))
              .foregroundStyle(DesignTokens.Text.secondary.color)
              .frame(width: 26, height: 26)
              .contentShape(Rectangle())
          }
          .buttonStyle(SidebarRowStyle(radius: DesignTokens.Radius.compact, pressScale: 0.98))
          .accessibilityLabel("查找当前终端")
          .help("查找当前终端（⌘F）")
          .position(x: x, y: geometry.size.height / 2)
          .transition(.opacity)
        }
      }
      .animation(
        MotionTokens.animation(.selection, reduceMotion: reduceMotion), value: searching
      )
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
        ViewThatFits(in: .horizontal) {
          if let title = content.title {
            components(name, branch: content.branch, title: title)
              .fixedSize(horizontal: true, vertical: false)
            // Keep the distinguishing ends of a long session name while there
            // is still room for the project and its working directory.
            if available >= 208 {
              components(name, branch: content.branch, title: title)
                .frame(maxWidth: max(0, available - 26), alignment: .leading)
            } else if content.positionLabel != nil, available >= 64 {
              // A repeated name and its position identify the session even
              // when the project breadcrumb no longer fits.
              sessionTitle(title)
                .frame(maxWidth: available - 26, alignment: .leading)
            }
          }
          if content.branch != nil || content.folder != nil {
            components(name, branch: content.branch, title: nil)
              .fixedSize(horizontal: true, vertical: false)
          }
          Text(name).font(.system(size: 12.5, weight: .semibold))
            .foregroundStyle(DesignTokens.Text.primary.color)
            .lineLimit(1).truncationMode(.middle)
        }
        if content.directory != nil {
          Image(systemName: "chevron.up.chevron.down")
            .font(.system(size: 8.5, weight: .semibold))
            .foregroundStyle(DesignTokens.Text.secondary.color)
            .opacity(hoveringPath ? 0.78 : 0.28)
            .frame(width: 10)
            .animation(
              MotionTokens.animation(.hover, reduceMotion: reduceMotion), value: hoveringPath
            )
            .accessibilityHidden(true)
        }
      }
      .padding(.horizontal, 6)
      .frame(height: 26)
      .contentShape(Rectangle())
    }
    .buttonStyle(SidebarRowStyle(radius: DesignTokens.Radius.compact, pressScale: 0.992))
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
        .font(.system(size: 12, weight: .medium))
        .foregroundStyle(DesignTokens.Text.secondary.color)
        .lineLimit(1).truncationMode(.middle)
      if let label = state.content.positionLabel { SessionPositionLabel(label: label) }
    }
    .frame(maxWidth: 200, alignment: .leading)
  }

  private func components(_ name: String, branch: String?, title: String?) -> some View {
    let folder = state.content.folder
    return HStack(spacing: 7) {
      Text(name)
        .font(.system(size: 12.5, weight: .semibold))
        .foregroundStyle(DesignTokens.Text.primary.color)
        .frame(maxWidth: 144, alignment: .leading)
      if let folder {
        HStack(spacing: 4) {
          Image(systemName: "folder").font(.system(size: 11))
          Text(verbatim: folder)
        }
        .foregroundStyle(DesignTokens.Text.secondary.color)
        .frame(maxWidth: 148, alignment: .leading)
      }
      if let branch {
        HStack(spacing: 4) {
          GitBranchIcon(size: 10.5)
            .foregroundStyle(DesignTokens.Semantic.gitBranch.color)
          Text(branch)
            .font(.system(size: 11.5, weight: .medium, design: .monospaced))
        }
        .foregroundStyle(DesignTokens.Text.secondary.color)
        .frame(maxWidth: 120, alignment: .leading)
      }
      if let title {
        Image(systemName: "chevron.right")
          .font(.system(size: 9.5, weight: .semibold))
          .foregroundStyle(DesignTokens.Text.tertiary.color)
        sessionTitle(title)
      }
    }
    .font(.system(size: 12, weight: .medium))
    .lineLimit(1)
    .truncationMode(.middle)
  }
}
