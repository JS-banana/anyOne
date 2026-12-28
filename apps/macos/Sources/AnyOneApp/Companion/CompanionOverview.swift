import AppKit
import SwiftUI

struct CompanionOverview: Equatable {
  let activity: WorkspaceSidebarContent.Activity
  let today: UInt32
  let yesterday: UInt32?
  let pools: [WorkspaceTitleBarContent.Pool]
  var nextExpiration: Date? { pools.flatMap(\.limits).compactMap(\.expiresAt).min() }

  init(
    activity: WorkspaceSidebarContent.Activity, snapshot: WorkspaceSnapshot,
    display: QuotaPreferences, recap: Bool, now: Date
  ) {
    self.activity = activity
    today = snapshot.completedToday
    yesterday = recap && snapshot.completedYesterday > 0 ? snapshot.completedYesterday : nil
    pools = WorkspaceTitleBarContent(quotas: snapshot.quotas, now: now, display: display).pools
  }
}

struct CompanionOverviewView: View {
  enum Action { case waiting, running, locate, quotas }
  let content: CompanionOverview
  var open: (Action) -> Void = { _ in }

  var body: some View {
    VStack(alignment: .leading, spacing: 13) {
      HStack {
        Text("此刻")
          .font(.system(size: 15.5, weight: .semibold))
          .foregroundStyle(DesignTokens.Text.primary.color)
          .accessibilityAddTraits(.isHeader)
        Spacer()
        if content.activity.selected != nil {
          Button {
            open(.locate)
          } label: {
            Label("定位当前会话", systemImage: "scope")
              .font(.system(size: 12, weight: .medium))
              .foregroundStyle(DesignTokens.Text.accent.color)
              .padding(.horizontal, 6).frame(height: 24)
              .contentShape(Rectangle())
          }
          .buttonStyle(SidebarRowStyle(radius: DesignTokens.Radius.compact, pressScale: 0.99))
          .help("指向光标行或当前会话")
        }
      }
      HStack(spacing: 8) {
        count("待处理", content.activity.waiting.count, DesignTokens.Semantic.waiting.color, .waiting)
        count("运行中", content.activity.working.count, DesignTokens.Semantic.running.color, .running)
        count("今日完成", Int(content.today), DesignTokens.Semantic.success.color, nil)
      }
      if let yesterday = content.yesterday {
        Text("昨日完成 \(yesterday) 轮")
          .font(.system(size: 11.5))
          .foregroundStyle(DesignTokens.Text.secondary.color)
      }
      Rectangle()
        .fill(DesignTokens.Stroke.subtle.color)
        .frame(height: 0.5)
        .accessibilityHidden(true)
      Button {
        open(.quotas)
      } label: {
        VStack(alignment: .leading, spacing: 9) {
          HStack {
            Text("订阅额度")
              .fontWeight(.semibold)
              .foregroundStyle(DesignTokens.Text.primary.color)
            Spacer()
            if let limit = content.pools.first?.limits.first {
              Text(limit.display.value.rawValue)
                .foregroundStyle(DesignTokens.Text.tertiary.color)
            }
            Image(systemName: "chevron.right")
              .font(.system(size: 10.5, weight: .semibold))
              .foregroundStyle(DesignTokens.Text.tertiary.color)
          }
          if content.pools.isEmpty {
            Text("暂无额度数据").foregroundStyle(DesignTokens.Text.secondary.color)
          }
          ForEach(content.pools) { pool in
            if let limit = pool.limits.first {
              HStack(spacing: 8) {
                AgentIcon(agent: pool.agent, size: 15).accessibilityHidden(true)
                Text(AgentAppearance.name(pool.agent))
                  .foregroundStyle(DesignTokens.Text.primary.color)
                if pool.partner {
                  Text("第三方").foregroundStyle(DesignTokens.Text.secondary.color)
                }
                Spacer()
                QuotaReading(limit: limit, style: limit.display.style)
              }
              .accessibilityElement(children: .ignore)
              .accessibilityLabel(pool.spoken)
            }
          }
        }
        .padding(7)
        .contentShape(Rectangle())
      }
      .buttonStyle(SidebarRowStyle(radius: DesignTokens.Radius.row, pressScale: 0.992))
      .help("查看全部额度与重置时间")
    }
    .font(.system(size: 12).monospacedDigit())
    .padding(16)
    .frame(width: 306)
    .background(DesignTokens.Surface.elevated.color)
  }

  @ViewBuilder private func count(_ title: String, _ number: Int, _ tint: Color, _ action: Action?)
    -> some View
  {
    let shape = RoundedRectangle(cornerRadius: DesignTokens.Radius.strip, style: .continuous)
    let value = VStack(alignment: .leading, spacing: 5) {
      HStack(spacing: 4) {
        Text(title)
          .font(.system(size: 11.5, weight: .medium))
        if action != nil && number > 0 {
          Image(systemName: "chevron.right").font(.system(size: 10, weight: .semibold))
        }
      }
      .foregroundStyle(DesignTokens.Text.secondary.color)
      Text(String(number))
        .font(.system(size: 20, weight: .semibold).monospacedDigit())
        .foregroundStyle(number == 0 ? DesignTokens.Text.tertiary.color : tint)
        .lineLimit(1).minimumScaleFactor(0.6)
    }
    .frame(maxWidth: .infinity, alignment: .leading)
    .padding(.vertical, 10).padding(.horizontal, 9)
    .background(
      number == 0 ? DesignTokens.Fill.chip.color : tint.opacity(0.09),
      in: shape
    )
    .overlay(
      shape.strokeBorder(
        number == 0 ? DesignTokens.Stroke.hairline.color : tint.opacity(0.22), lineWidth: 0.5)
    )
    .contentShape(Rectangle())
    .accessibilityElement(children: .ignore)
    .accessibilityLabel("\(title) \(number)" + (action == nil ? " 轮" : " 个会话"))
    if let action, number > 0 {
      Button {
        open(action)
      } label: {
        value
      }
      .buttonStyle(SidebarRowStyle(radius: DesignTokens.Radius.strip, pressScale: 0.985))
      .help("前往下一个\(title)的会话")
    } else {
      value.accessibilityAddTraits(.isStaticText)
    }
  }
}

@MainActor
final class CompanionPopover: NSObject, NSPopoverDelegate, WorkspacePanel {
  private let popover = NSPopover()
  private let hosting: NSHostingView<CompanionOverviewView>
  var onDismiss: () -> Void = {}
  var nextExpiration: Date? { hosting.rootView.content.nextExpiration }

  init(_ view: CompanionOverviewView) {
    hosting = NSHostingView(rootView: view)
    super.init()
    let controller = NSViewController()
    controller.view = hosting
    popover.contentViewController = controller
    popover.behavior = .transient
    popover.animates = false
    popover.delegate = self
  }

  func show(from anchor: NSView) {
    popover.contentSize = hosting.fittingSize
    popover.show(relativeTo: anchor.bounds, of: anchor, preferredEdge: .maxX)
  }

  func receive(_ content: CompanionOverview) {
    guard hosting.rootView.content != content else { return }
    hosting.rootView = CompanionOverviewView(content: content, open: hosting.rootView.open)
    popover.contentSize = hosting.fittingSize
  }

  func close() { popover.close() }
  func popoverDidShow(_ notification: Notification) {
    MotionTokens.animatePopoverEntry(hosting, edge: .maxX)
  }
  func popoverDidClose(_ notification: Notification) { onDismiss() }
}
