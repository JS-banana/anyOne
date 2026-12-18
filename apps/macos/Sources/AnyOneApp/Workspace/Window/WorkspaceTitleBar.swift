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
    case .compact: return tools + metricsGap + WorkspaceSystemMetricsView.compactWidth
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

/// What the title bar shows. The window updates individual fields; SwiftUI
/// redraws the bar only when a field its body read has changed.
@MainActor @Observable
final class WorkspaceTitleBarState {
  var instance: WorkspaceInstance = .standard
  var content = WorkspaceTitleBarContent()
  var showSystemMetrics = false
  var notice: CompanionNotice?
  var activity: WorkspaceSidebarContent.Activity.Badge?
  var backTitle: String?
  var searching = false
  var hasTerminal = false
  var companionX: CGFloat = 150
  @ObservationIgnored var openActivity: () -> Void = {}
  @ObservationIgnored var goBack: () -> Void = {}
  @ObservationIgnored var openFind: () -> Void = {}
  @ObservationIgnored var registerActivity: (NSView) -> Void = { _ in }
  @ObservationIgnored var openNotice: () -> Void = {}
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
      let notice = state.notice
      let activity = state.activity
      let backTitle = state.backTitle
      let searching = state.searching
      let slots = Layout(
        width: geometry.size.width, marked: instance.marker != nil,
        quotas: searching || !content.pools.isEmpty,
        metrics: state.showSystemMetrics && !searching,
        activity: activity != nil)
      let standaloneSpeed =
        !searching && content.pools.isEmpty && slots.pathWidth > 380 && notice == nil
        ? content.outputSpeed : nil
      let pathWidth = slots.pathWidth - (standaloneSpeed == nil ? 0 : 100)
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
        if let notice {
          CompanionBubble(
            notice: notice, tip: min(slots.pathWidth - 20, state.companionX - slots.leading),
            open: state.openNotice
          )
          .frame(maxWidth: slots.pathWidth, alignment: .leading)
          .padding(.leading, slots.leading)
        } else if let name = content.project {
          HStack(spacing: 6) {
            if let backTitle {
              let expanded = pathWidth >= 260
              Button(action: state.goBack) {
                HStack(spacing: 5) {
                  Image(systemName: "arrow.uturn.backward")
                  if expanded {
                    Text(verbatim: backTitle).lineLimit(1).truncationMode(.middle)
                  }
                }
                .font(.system(size: 12, weight: .medium))
                .foregroundStyle(Theme.link.color)
                .padding(.horizontal, 6)
                .frame(maxWidth: expanded ? 126 : 28, minHeight: 25)
                .background(Theme.link.color.opacity(0.09), in: SidebarAppearance.row)
              }
              .buttonStyle(SidebarRowStyle(radius: 8))
              .accessibilityLabel("返回 \(backTitle)")
              .help("返回 \(backTitle)（⌘[）")
            }
            path(name)
            if state.hasTerminal && !searching && pathWidth >= 160 {
              Button(action: state.openFind) {
                Image(systemName: "magnifyingglass")
                  .font(.system(size: 13, weight: .medium))
                  .foregroundStyle(.secondary)
                  .frame(width: 26, height: 26)
                  .contentShape(Rectangle())
              }
              .buttonStyle(SidebarRowStyle(radius: 6))
              .accessibilityLabel("查找当前终端")
              .help("查找当前终端（⌘F）")
            }
          }
          .frame(width: pathWidth, alignment: .leading)
          .padding(.leading, slots.leading)
        }
        if !searching && !content.pools.isEmpty {
          RemainingQuotaStrip(content: content, open: state.openQuotas)
            .background(
              WorkspaceControlAnchor(register: state.registerQuotas).allowsHitTesting(false)
            )
            .position(x: slots.quotaX, y: geometry.size.height / 2)
        } else if let speed = standaloneSpeed {
          Text(speed)
            .font(.system(size: 12, weight: .medium).monospacedDigit())
            .foregroundStyle(Theme.highlight.color)
            .help(content.speedHelp)
            .lineLimit(1)
            .frame(maxWidth: 92, alignment: .trailing)
            .padding(.trailing, 8)
            .frame(width: slots.pathWidth, alignment: .trailing)
            .padding(.leading, slots.leading)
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

  private func path(_ name: String) -> some View {
    let content = state.content
    let location = content.directory?.description
    let help = [content.path, location, content.pools.isEmpty ? content.metricsHelp : nil]
      .compactMap { $0 }.joined(separator: "\n")
    return Button(action: state.openPath) {
      ViewThatFits(in: .horizontal) {
        if content.title != nil {
          components(name, branch: content.branch, title: content.title)
            .fixedSize(horizontal: true, vertical: false)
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
      } else if let branch {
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
