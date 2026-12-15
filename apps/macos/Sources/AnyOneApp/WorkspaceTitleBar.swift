import SwiftUI

// Sampling CPU and memory updates only the AppKit sibling. Its reserved
// width must match the views that can receive pointer events.
@MainActor struct WorkspaceToolbarLayout {
  typealias Detail = WorkspaceTitleBarContent.Detail
  static let inset: CGFloat = 10
  static let metricsGap: CGFloat = 12
  static let controls: CGFloat = 116
  static let markerWidth: CGFloat = 108
  static let quotaWidth: CGFloat = 308
  let activityWidth: CGFloat
  let leading: CGFloat
  let pathWidth: CGFloat
  let quotaX: CGFloat
  let detail: Detail

  static func trailing(_ detail: Detail) -> CGFloat {
    let tools = inset + WorkspaceHistoryPopover.buttonWidth + 12
    switch detail {
    case .full: return tools + metricsGap + WorkspaceSystemMetricsView.width
    case .compact:
      return tools + metricsGap + WorkspaceSystemMetricsView.width
        - WorkspaceSystemMetricsView.graphSpace
    case .minimal: return tools
    }
  }

  init(width: CGFloat, marked: Bool, quotas: Bool, metrics: Bool, activity: Bool = false) {
    let capsule = quotas ? Self.quotaWidth : 0
    let base = Self.controls + (marked ? Self.markerWidth + 8 : 0)
    let available = width - base - 76 - 12 - capsule - Self.trailing(.minimal)
    activityWidth = activity ? (available >= 92 ? 92 : 36) : 0
    leading = base + activityWidth
    let minimum = leading + 76 + 12 + capsule
    if metrics && width >= minimum + Self.trailing(.full) + 68 {
      detail = .full
    } else if metrics && width >= minimum + Self.trailing(.compact) {
      detail = .compact
    } else {
      detail = .minimal
    }
    let end = width - Self.trailing(detail)
    // The capsule stays centered over the content area as sessions change.
    let left = min(end - capsule, max(leading + 88, width * 0.60 - capsule / 2))
    quotaX = left + capsule / 2
    pathWidth = max(0, (quotas ? left - 12 : end) - leading)
  }
}

struct WorkspaceTitleBar: View {
  typealias Layout = WorkspaceToolbarLayout
  var instance: WorkspaceInstance = .standard
  var content = WorkspaceTitleBarContent()
  var showSystemMetrics = false
  var notice: CompanionNotice?
  var activity: WorkspaceSidebarContent.Activity.Badge?
  var openActivity: () -> Void = {}
  var registerActivity: (NSView) -> Void = { _ in }
  var companionX: CGFloat = 150
  var openNotice: () -> Void = {}
  var openPath: () -> Void = {}
  var registerPath: (NSView) -> Void = { _ in }
  var openQuotas: () -> Void = {}
  var registerQuotas: (NSView) -> Void = { _ in }
  var onDetailChange: (WorkspaceTitleBarContent.Detail) -> Void = { _ in }

  var body: some View {
    GeometryReader { geometry in
      let slots = Layout(
        width: geometry.size.width, marked: instance.marker != nil,
        quotas: !content.pools.isEmpty, metrics: showSystemMetrics, activity: activity != nil)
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
          Button(action: openActivity) {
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
          .background(WorkspaceControlAnchor(register: registerActivity).allowsHitTesting(false))
          .padding(.leading, Layout.controls)
        }
        if let notice {
          CompanionBubble(
            notice: notice, tip: min(slots.pathWidth - 20, companionX - slots.leading),
            open: openNotice
          )
          .frame(maxWidth: slots.pathWidth, alignment: .leading)
          .padding(.leading, slots.leading)
        } else if let name = content.project {
          path(name, width: slots.pathWidth)
            .padding(.leading, slots.leading)
        }
        if !content.pools.isEmpty {
          RemainingQuotaStrip(content: content, open: openQuotas)
            .background(WorkspaceControlAnchor(register: registerQuotas).allowsHitTesting(false))
            .position(x: slots.quotaX, y: geometry.size.height / 2)
        }
      }
      .frame(width: geometry.size.width, height: geometry.size.height, alignment: .leading)
      .onChange(of: slots.detail, initial: true) { _, detail in onDetailChange(detail) }
    }
    .background(WorkspaceBackdrop(area: .toolbar))
    .overlay(alignment: .bottom) {
      Divider().accessibilityHidden(true)
    }
  }

  private func path(_ name: String, width: CGFloat) -> some View {
    let location = content.directory?.description
    let help = [content.path, location, content.pools.isEmpty ? content.metricsHelp : nil]
      .compactMap { $0 }.joined(separator: "\n")
    return Button(action: openPath) {
      HStack(spacing: 5) {
        ViewThatFits(in: .horizontal) {
          if content.title != nil {
            components(name, title: content.title)
              .fixedSize(horizontal: true, vertical: false)
          }
          if content.branch != nil || content.directory?.label != nil {
            components(name, title: nil)
              .fixedSize(horizontal: true, vertical: false)
          }
          Text(name).font(.system(size: 12, weight: .semibold))
            .lineLimit(1).truncationMode(.middle)
        }
        Image(systemName: "chevron.down")
          .font(.system(size: 9, weight: .semibold)).foregroundStyle(.secondary)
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
    .accessibilityHint("打开目录菜单，可在访达中显示或在此新建会话")
    .help(help)
    .background(WorkspaceControlAnchor(register: registerPath).allowsHitTesting(false))
    .frame(maxWidth: width, alignment: .leading)
  }

  private func components(_ name: String, title: String?) -> some View {
    HStack(spacing: 8) {
      Text(name).fontWeight(.semibold).frame(maxWidth: 144, alignment: .leading)
      if let detail = content.branch ?? content.directory?.label {
        HStack(spacing: 4) {
          Image(systemName: content.branch == nil ? "folder" : "arrow.triangle.branch")
          Text(verbatim: detail).truncationMode(content.branch == nil ? .head : .middle)
        }
        .foregroundStyle(.secondary)
        .frame(maxWidth: content.branch == nil ? 170 : 126, alignment: .leading)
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
