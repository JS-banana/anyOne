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
    let find: CGFloat = hasTerminal && !searching ? 36 : 0
    let free = width - base - Self.trailing(.minimal) - find - 12
    activityWidth = activity ? (free >= Self.findWidth + 76 + 92 ? 92 : 36) : 0
    leading = base + activityWidth

    // Reserve stable columns for values up to 100% and a short model label.
    // Hide system samples before sacrificing the current tool's readings.
    let count = CGFloat(content.pools.reduce(0) { $0 + $1.limits.count })
    let overview = content.agent == nil
    let hasTool = !overview || count > 0
    let speed = content.outputSpeed != nil
    let preferredPath: CGFloat = returning ? 286 : 248
    let budget = width - leading - find - preferredPath - 12
    let regular: CGFloat =
      if !hasTool { 0 } else if overview { 124 + count * 139 } else if count == 0 { 168 } else {
        210 + count * 110
      }
    let expanded = regular + (speed ? 140 : 0)
    if metrics && !searching && budget >= expanded + Self.trailing(.full) {
      detail = .full
    } else if metrics && !searching && budget >= expanded + Self.trailing(.compact) {
      detail = .compact
    } else {
      detail = .minimal
    }

    let space = budget - Self.trailing(detail)
    let compact: CGFloat =
      if overview { 108 + count * 108 } else if count == 0 { 92 } else { 146 + count * 90 }
    let compactSpeed = speed && count == 0 && space < expanded && space >= compact + 140
    dense = !searching && hasTool && (space < regular || compactSpeed)
    showsSpeed = !searching && speed && (space >= expanded || compactSpeed)
    if searching || !hasTool {
      quotaWidth = 0
      pools = []
    } else if !dense {
      quotaWidth = showsSpeed ? expanded : regular
      pools = content.pools
    } else if space >= compact || count <= 1 {
      quotaWidth = compact + (compactSpeed ? 140 : 0)
      pools = content.pools
    } else {
      quotaWidth = overview ? 216 : 236
      pools = content.tightestPool.map { [$0] } ?? []
    }
    let right = width - Self.trailing(detail)
    findX = find > 0 ? right - 13 : nil
    quotaX = right - find - quotaWidth / 2
    let occupied = searching ? Self.findWidth : quotaWidth
    pathWidth = max(0, right - leading - find - occupied - (occupied > 0 ? 12 : 0))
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
            .foregroundStyle(Theme.testMarker.color)
            .lineLimit(1)
            .frame(width: Layout.markerWidth, height: 23)
            .background(.orange.opacity(0.14), in: RoundedRectangle(cornerRadius: 6))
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
                Image(systemName: "list.bullet.circle").font(.system(size: 15))
              }
            }
            .foregroundStyle(color)
            .frame(width: slots.activityWidth - 8, height: 24)
            .background(color.opacity(0.105), in: RoundedRectangle(cornerRadius: 7))
            .contentShape(Rectangle())
          }
          .buttonStyle(SidebarRowStyle(radius: 7))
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
          let pathWidth = slots.pathWidth - (returning ? (expanded ? 132 : 34) : 0)
          HStack(spacing: 6) {
            if returning {
              let label = backTitle ?? "无法返回"
              let hint = backIssue ?? "返回 \(label)"
              let tint = backIssue == nil ? Theme.link.color : Theme.amber.color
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
                .frame(maxWidth: expanded ? 126 : 28, minHeight: 25)
                .background(tint.opacity(0.09), in: SidebarAppearance.row)
              }
              .buttonStyle(SidebarRowStyle(radius: 8))
              .accessibilityLabel(hint)
              .help("\(hint)（⌘[）")
            }
            path(name, available: pathWidth)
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
        }
        if let x = slots.findX {
          Button(action: state.openFind) {
            Image(systemName: "magnifyingglass")
              .font(.system(size: 13, weight: .medium))
              .foregroundStyle(Theme.neutral.color)
              .frame(width: 26, height: 26)
              .contentShape(Rectangle())
          }
          .buttonStyle(SidebarRowStyle(radius: 6))
          .accessibilityLabel("查找当前终端")
          .help("查找当前终端（⌘F）")
          .position(x: x, y: geometry.size.height / 2)
        }
      }
      .frame(width: geometry.size.width, height: geometry.size.height, alignment: .leading)
      .onChange(of: slots.detail, initial: true) { _, detail in state.onDetailChange(detail) }
    }
    .background(WorkspaceBackdrop(area: .toolbar))
    .overlay(alignment: .bottom) {
      Divider().accessibilityHidden(true)
    }
  }

  private func path(_ name: String, available: CGFloat) -> some View {
    let content = state.content
    let location = content.directory?.description
    let help = [content.path, location, content.pools.isEmpty ? content.metricsHelp : nil]
      .compactMap { $0 }.joined(separator: "\n")
    return Button(action: state.openPath) {
      ViewThatFits(in: .horizontal) {
        if content.title != nil {
          components(name, branch: content.branch, title: content.title)
            .fixedSize(horizontal: true, vertical: false)
          // Keep the distinguishing ends of a long session name while there
          // is still room for the project and its working directory.
          if available >= 208 {
            components(name, branch: content.branch, title: content.title)
              .frame(width: available, alignment: .leading)
          }
        }
        if content.branch != nil || content.folder != nil {
          components(name, branch: content.branch, title: nil)
            .fixedSize(horizontal: true, vertical: false)
        }
        Text(name).font(.system(size: 12, weight: .semibold))
          .lineLimit(1).truncationMode(.middle)
      }
      .frame(height: 28)
      .contentShape(Rectangle())
    }
    .buttonStyle(.plain)
    .disabled(content.directory == nil)
    .accessibilityLabel(content.path)
    .accessibilityValue(
      [location, content.pools.isEmpty ? content.metricsValue : nil].compactMap { $0 }
        .joined(separator: "，")
    )
    .accessibilityHint("打开目录菜单，可在访达中显示、拷贝路径或在此新建会话")
    .help(help)
    .background(WorkspaceControlAnchor(register: state.registerPath).allowsHitTesting(false))
    .frame(maxWidth: .infinity, alignment: .leading)
  }

  private func components(_ name: String, branch: String?, title: String?) -> some View {
    let folder = state.content.folder
    return HStack(spacing: 8) {
      Text(name).fontWeight(.semibold).frame(maxWidth: 144, alignment: .leading)
      if let folder {
        HStack(spacing: 4) {
          Image(systemName: "folder")
          Text(verbatim: folder)
        }
        .foregroundStyle(.secondary)
        .frame(maxWidth: 155, alignment: .leading)
      }
      if let branch {
        HStack(spacing: 4) {
          Image(systemName: "arrow.triangle.branch")
          Text(branch)
        }
        .foregroundStyle(.secondary)
        .frame(maxWidth: 126, alignment: .leading)
      }
      if let title {
        Image(systemName: "chevron.right")
          .font(.system(size: 10, weight: .semibold)).foregroundStyle(.secondary)
        Text(title).frame(maxWidth: 210, alignment: .leading)
      }
    }
    .font(.system(size: 12, weight: .medium))
    .lineLimit(1)
    .truncationMode(.middle)
  }
}
