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
        Text("此刻").font(.system(size: 16, weight: .semibold)).accessibilityAddTraits(.isHeader)
        Spacer()
        if content.activity.selected != nil {
          Button {
            open(.locate)
          } label: {
            Label("定位当前会话", systemImage: "scope")
              .font(.system(size: 12))
              .foregroundStyle(Theme.link.color)
              .padding(.horizontal, 5).frame(height: 24)
          }
          .buttonStyle(SidebarRowStyle(radius: 6))
          .help("指向光标行或当前会话")
        }
      }
      HStack(spacing: 8) {
        count("待处理", content.activity.waiting.count, Theme.amber.color, .waiting)
        count("运行中", content.activity.working.count, Theme.highlight.color, .running)
        count("今日完成", Int(content.today), Theme.success.color, nil)
      }
      if let yesterday = content.yesterday {
        Text("昨日完成 \(yesterday) 轮")
          .font(.system(size: 12)).foregroundStyle(.secondary)
      }
      Divider()
      Button {
        open(.quotas)
      } label: {
        VStack(alignment: .leading, spacing: 9) {
          HStack {
            Text("订阅额度").fontWeight(.semibold)
            Spacer()
            if let limit = content.pools.first?.limits.first {
              Text(limit.display.value.rawValue).foregroundStyle(.secondary)
            }
            Image(systemName: "chevron.right").font(.system(size: 11)).foregroundStyle(.secondary)
          }
          if content.pools.isEmpty {
            Text("暂无额度数据").foregroundStyle(.secondary)
          }
          ForEach(content.pools) { pool in
            if let limit = pool.limits.first {
              HStack(spacing: 8) {
                AgentIcon(agent: pool.agent, size: 15).accessibilityHidden(true)
                Text(AgentAppearance.name(pool.agent))
                if pool.partner { Text("第三方").foregroundStyle(.secondary) }
                Spacer()
                QuotaReading(limit: limit, style: limit.display.style)
              }
              .accessibilityElement(children: .ignore)
              .accessibilityLabel(pool.spoken)
            }
          }
        }
        .padding(6)
        .contentShape(Rectangle())
      }
      .buttonStyle(SidebarRowStyle(radius: 8))
      .help("查看全部额度与重置时间")
    }
    .font(.system(size: 12).monospacedDigit())
    .padding(16)
    .frame(width: 306)
    .background(Theme.surface.color)
  }

  @ViewBuilder private func count(_ title: String, _ number: Int, _ tint: Color, _ action: Action?)
    -> some View
  {
    let value = VStack(alignment: .leading, spacing: 5) {
      HStack(spacing: 4) {
        Text(title)
        if action != nil && number > 0 {
          Image(systemName: "chevron.right").font(.system(size: 11))
        }
      }.foregroundStyle(.secondary)
      Text(String(number))
        .font(.system(size: 22, weight: .semibold).monospacedDigit())
        .foregroundStyle(number == 0 ? Theme.muted.color : tint)
        .lineLimit(1).minimumScaleFactor(0.6)
    }
    .frame(maxWidth: .infinity, alignment: .leading)
    .padding(.vertical, 10).padding(.horizontal, 9)
    .background(tint.opacity(0.085), in: RoundedRectangle(cornerRadius: 9))
    .contentShape(Rectangle())
    .accessibilityElement(children: .ignore)
    .accessibilityLabel("\(title) \(number)" + (action == nil ? " 轮" : " 个会话"))
    if let action, number > 0 {
      Button {
        open(action)
      } label: {
        value
      }
      .buttonStyle(SidebarRowStyle(radius: 9))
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
  func popoverDidClose(_ notification: Notification) { onDismiss() }
}
