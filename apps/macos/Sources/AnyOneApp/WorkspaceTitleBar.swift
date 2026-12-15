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

  init(width: CGFloat, marked: Bool, quotas: Bool, metrics: Bool) {
    leading = Self.controls + (marked ? Self.markerWidth + 8 : 0)
    let capsule = quotas ? Self.quotaWidth : 0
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
        quotas: !content.pools.isEmpty, metrics: showSystemMetrics)
      ZStack(alignment: .leading) {
        if let marker = instance.marker {
          Text(marker)
            .font(.system(size: 11, weight: .bold).monospacedDigit())
            .foregroundStyle(Theme.testMarker.color)
            .lineLimit(1)
            .frame(width: Layout.markerWidth, height: 23)
            .background(.orange.opacity(0.14), in: RoundedRectangle(cornerRadius: 6))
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
    let help = [content.path, content.directory, content.pools.isEmpty ? content.metricsHelp : nil]
      .compactMap { $0 }.joined(separator: "\n")
    return Button(action: openPath) {
      ViewThatFits(in: .horizontal) {
        if content.title != nil {
          components(name, branch: content.branch, title: content.title)
            .fixedSize(horizontal: true, vertical: false)
        }
        if content.branch != nil {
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
    .accessibilityValue(content.pools.isEmpty ? content.metricsValue ?? "" : "")
    .accessibilityHint("打开路径菜单，在访达中显示工作目录")
    .help(help)
    .background(WorkspaceControlAnchor(register: registerPath).allowsHitTesting(false))
    .frame(maxWidth: width, alignment: .leading)
  }

  private func components(_ name: String, branch: String?, title: String?) -> some View {
    HStack(spacing: 8) {
      Text(name).fontWeight(.semibold).frame(maxWidth: 144, alignment: .leading)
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
