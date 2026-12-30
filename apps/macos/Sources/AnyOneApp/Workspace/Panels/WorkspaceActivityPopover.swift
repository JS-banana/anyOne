import AppKit
import SwiftUI

struct WorkspaceActivityItem: Equatable, Identifiable {
  let target: WorkspaceSidebarContent.Activity.Target
  var id: UUID { target.run.id }
  let title: String
  let project: String
  let agent: String
  let kind: WorkspaceSidebarContent.Activity.Kind
  let detail: String
  let error: Bool
  var available = true
  var label: String { available ? detail : "已失效" }
}

extension WorkspaceSidebarContent {
  // Build this list only while the popover is open, including folded projects.
  func activityItems(in filter: Activity.Kind? = nil) -> [WorkspaceActivityItem] {
    let order = filter.map { activity[$0] } ?? activity.ordered
    var items: [UUID: WorkspaceActivityItem] = [:]
    // The working counter also includes parents with an active child and a
    // higher-priority request or unread result in the combined list.
    let members = Set(order)
    for group in groups {
      for (index, row) in group.sessions.enumerated() {
        guard members.contains(row.id), let kind = filter ?? row.activity else {
          continue
        }
        let directory = row.directoryLabel
        let redundant = row.directory?.isRoot == true && directory == group.name
        let context = [group.name, redundant ? nil : directory, "第 \(index + 1) 项"].compactMap {
          $0
        }.joined(
          separator: " · ")
        items[row.id] = WorkspaceActivityItem(
          target: row.activityTarget(in: filter), title: row.title, project: context,
          agent: row.agent, kind: kind, detail: row.activityDetail(kind),
          error: kind == .waiting && row.status.failed)
      }
    }
    return order.compactMap { items[$0] }
  }
}

struct WorkspaceActivityView: View {
  typealias Kind = WorkspaceSidebarContent.Activity.Kind
  static let filters: [Kind?] = [nil, .waiting, .working, .completed]
  static let size = CGSize(width: 398, height: 396)
  let filter: Kind?
  var changeFilter: (Kind?) -> Void = { _ in }
  private(set) var items: [WorkspaceActivityItem]
  private(set) var cursor: UUID?
  private(set) var current: UUID?
  var visit: (Kind?, WorkspaceActivityItem) -> Void = { _, _ in }
  var close: () -> Void = {}

  init(_ content: WorkspaceSidebarContent, filter: WorkspaceSidebarContent.Activity.Kind? = nil) {
    self.filter = filter
    items = content.activityItems(in: filter)
    cursor = items.first?.id
    current = content.selected
  }

  mutating func receive(_ updated: [WorkspaceActivityItem], selected: UUID?) {
    current = selected
    let latest = Dictionary(uniqueKeysWithValues: updated.map { ($0.id, $0) })
    // Membership, positions and input destinations are pinned until dismissal.
    // Leaving this list even briefly invalidates a row for this presentation.
    for index in items.indices where items[index].available {
      let prior = items[index]
      if let item = latest[prior.id], item.target == prior.target {
        items[index] = item
      } else {
        items[index].available = false
        if cursor == prior.id { cursor = nil }
      }
    }
  }

  mutating func move(by step: Int) {
    let choices = items.filter(\.available)
    guard !choices.isEmpty else { return }
    let index = choices.firstIndex { $0.id == cursor } ?? (step > 0 ? -1 : choices.count)
    cursor = choices[min(max(index + step, 0), choices.count - 1)].id
  }

  var body: some View {
    let rowShape = RoundedRectangle(cornerRadius: DesignTokens.Radius.row, style: .continuous)
    let active = items.first { $0.id == cursor && $0.available }
    return VStack(alignment: .leading, spacing: 0) {
      HStack {
        Text("活动会话")
          .font(.system(size: 15, weight: .semibold))
          .foregroundStyle(DesignTokens.Text.primary.color)
          .accessibilityAddTraits(.isHeader)
        Spacer()
        Button(action: close) {
          Image(systemName: "xmark").frame(width: 26, height: 26).contentShape(Rectangle())
        }
        .buttonStyle(SidebarRowStyle(radius: 6))
        .help("关闭活动会话（Esc）").accessibilityLabel("关闭活动会话")
      }
      .padding(.horizontal, 18).frame(height: 48)

      HStack(spacing: 2) {
        ForEach(Self.filters, id: \.self) { kind in
          Button {
            changeFilter(kind)
          } label: {
            Text(kind?.rawValue ?? "全部")
              .font(.system(size: 12, weight: filter == kind ? .semibold : .regular))
              .foregroundStyle(
                filter == kind
                  ? DesignTokens.Text.selected.color : DesignTokens.Text.secondary.color
              )
              .frame(maxWidth: .infinity, minHeight: 26)
              .background(
                filter == kind ? DesignTokens.Fill.currentSession.color : .clear,
                in: RoundedRectangle(cornerRadius: 6)
              )
              .contentShape(Rectangle())
          }
          .buttonStyle(SidebarRowStyle(radius: 6))
          .accessibilityAddTraits(filter == kind ? .isSelected : [])
        }
      }
      .padding(2).background(
        DesignTokens.Fill.rowHover.color, in: RoundedRectangle(cornerRadius: 8)
      )
      .padding(.horizontal, 15).padding(.bottom, 9)
      if items.isEmpty {
        Text(filter.map { "暂无\($0.rawValue)的会话" } ?? "暂无活动")
          .font(.system(size: 13))
          .foregroundStyle(DesignTokens.Text.secondary.color)
          .frame(maxWidth: .infinity, maxHeight: .infinity)
      } else {
        ScrollViewReader { scroll in
          ScrollView {
            LazyVStack(spacing: 0) {
              ForEach(items) { item in
                Button {
                  visit(filter, item)
                } label: {
                  HStack(spacing: 9) {
                    SidebarAgentMark(agent: item.agent)
                    VStack(alignment: .leading, spacing: 3.5) {
                      Text(item.title)
                        .font(.system(size: 13, weight: .medium))
                        .foregroundStyle(
                          cursor == item.id
                            ? DesignTokens.Text.selected.color : DesignTokens.Text.primary.color)
                      HStack(spacing: 6) {
                        Text(item.project)
                          .foregroundStyle(
                            cursor == item.id
                              ? DesignTokens.Text.selectedDetail.color
                              : DesignTokens.Text.secondary.color
                          )
                          .truncationMode(.middle)
                        Text(item.label)
                          .foregroundStyle(
                            item.available
                              ? cursor == item.id
                                ? DesignTokens.Text.selected.color
                                : (item.error
                                  ? DesignTokens.Semantic.error : item.kind.tint).color
                              : DesignTokens.Text.tertiary.color
                          )
                          .layoutPriority(1)
                      }
                      .font(.system(size: 11))
                    }
                    .lineLimit(1)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    if item.available && current == item.id {
                      Image(systemName: "checkmark")
                        .font(.system(size: 10.5, weight: .semibold))
                        .foregroundStyle(DesignTokens.Text.accent.color)
                    }
                  }
                  .padding(.leading, 10)
                  .padding(.trailing, 8)
                  .frame(height: 52)
                  .contentShape(Rectangle())
                  .background {
                    if cursor == item.id {
                      rowShape
                        .fill(DesignTokens.Fill.currentSession.color)
                        .overlay(
                          rowShape.strokeBorder(
                            DesignTokens.Stroke.selectedRim.color, lineWidth: 0.5)
                        )
                        .overlay(alignment: .leading) {
                          Capsule()
                            .fill(DesignTokens.Semantic.accent.color)
                            .frame(width: 2.5, height: 22)
                            .padding(.leading, 1.5)
                        }
                    }
                  }
                }
                .buttonStyle(SidebarRowStyle(radius: DesignTokens.Radius.row))
                .disabled(!item.available)
                .accessibilityLabel(item.title)
                .accessibilityValue(
                  [
                    item.project, AgentAppearance.name(item.agent), item.label,
                    item.available && current == item.id ? "当前会话" : nil,
                  ].compactMap { $0 }.joined(separator: "，")
                )
                .accessibilityAddTraits(cursor == item.id ? .isSelected : [])
                .help(
                  item.title + "\n" + item.project + "\n"
                    + (item.available ? item.detail : "活动或进程已变化，请重新打开列表"))
              }
            }
          }
          .onChange(of: cursor, initial: true) { if let cursor { scroll.scrollTo(cursor) } }
        }
        .padding(.horizontal, 9)
      }
      HStack {
        Text(items.contains(where: { !$0.available }) ? "活动已变化，重新打开可刷新" : "← → 筛选　↑ ↓ 选择")
          .font(.system(size: 11.5)).foregroundStyle(DesignTokens.Text.secondary.color)
        Spacer()
        Button {
          if let active { visit(filter, active) }
        } label: {
          Label("定位会话", systemImage: "return")
            .font(.system(size: 12, weight: .semibold)).padding(.horizontal, 11)
            .frame(height: 29).contentShape(Rectangle())
        }
        .buttonStyle(ProminentActionStyle()).disabled(active == nil)
      }
      .padding(.horizontal, 16)
      .frame(height: 49)
      .background(DesignTokens.Fill.rowHover.color)
    }
    .foregroundStyle(DesignTokens.Text.primary.color)
    .frame(width: Self.size.width, height: Self.size.height)
    .background(DesignTokens.Surface.elevated.color)
  }
}

@MainActor
final class WorkspaceActivityPopover: NSObject, NSPopoverDelegate, WorkspacePanel {
  private let popover = NSPopover()
  private let hosting: ActivityHostingView
  private var lists: [WorkspaceActivityView.Kind?: WorkspaceActivityView] = [:]
  var filter: WorkspaceSidebarContent.Activity.Kind? { hosting.rootView.filter }
  var onDismiss: () -> Void = {}
  var onVisit: (UUID) -> Void = { _ in }

  init(
    content: WorkspaceSidebarContent, owner: WorkspaceWindow,
    filter: WorkspaceSidebarContent.Activity.Kind? = nil
  ) {
    hosting = ActivityHostingView(rootView: WorkspaceActivityView(content, filter: filter))
    super.init()
    hosting.owner = owner
    for kind in WorkspaceActivityView.filters {
      lists[kind] = WorkspaceActivityView(content, filter: kind)
    }
    hosting.rootView.changeFilter = { [weak self] kind in self?.filterBy(kind) }
    hosting.rootView.visit = { [weak self] kind, displayed in
      guard let self, kind == self.filter, item(displayed.id)?.target == displayed.target else {
        return
      }
      onVisit(displayed.id)
    }
    hosting.rootView.close = { [weak self] in self?.close() }
    let controller = NSViewController()
    controller.view = hosting
    popover.contentViewController = controller
    popover.behavior = .transient
    popover.animates = false
    popover.delegate = self
  }

  func item(_ id: UUID) -> WorkspaceActivityItem? {
    hosting.rootView.items.first { $0.id == id && $0.available }
  }

  func filterBy(_ kind: WorkspaceActivityView.Kind?) {
    guard kind != filter, var next = lists[kind] else { return }
    let previous = hosting.rootView
    lists[previous.filter] = previous
    next.visit = previous.visit
    next.close = previous.close
    next.changeFilter = previous.changeFilter
    hosting.rootView = next
  }

  func receive(_ content: WorkspaceSidebarContent) {
    // Pin membership separately for every tab. A disappearing target cannot
    // be resurrected by leaving its tab and returning after another dispatch.
    lists[filter] = hosting.rootView
    for kind in WorkspaceActivityView.filters {
      lists[kind]?.receive(content.activityItems(in: kind), selected: content.selected)
    }
    guard let next = lists[filter],
      next.items != hosting.rootView.items || next.current != hosting.rootView.current
    else { return }
    hosting.rootView = next
  }

  func show(in host: NSView, from anchor: NSView) {
    // Keep the list open even if its last item disappears, so a pending
    // Return cannot land in the terminal.
    popover.contentSize = hosting.fittingSize
    popover.show(
      relativeTo: anchor.convert(anchor.bounds, to: host), of: host,
      preferredEdge: host.bounds.height > 100 ? .maxY : .minY)
  }

  func handle(_ event: NSEvent) -> Bool { hosting.handle(event) }
  func close() { popover.close() }
  func popoverDidShow(_ notification: Notification) {
    hosting.window?.makeFirstResponder(hosting)
    MotionTokens.animatePopoverEntry(hosting, edge: .minY)
  }
  func popoverDidClose(_ notification: Notification) { onDismiss() }
}

private final class ActivityHostingView: NSHostingView<WorkspaceActivityView> {
  weak var owner: WorkspaceWindow?
  override var acceptsFirstResponder: Bool { true }

  override func keyDown(with event: NSEvent) {
    if !handle(event) { super.keyDown(with: event) }
  }

  func handle(_ event: NSEvent) -> Bool {
    guard event.type == .keyDown,
      event.modifierFlags.intersection([.command, .control, .option, .shift]).isEmpty
    else { return false }
    switch event.keyCode {
    case 123, 124:
      owner?.holdPopoverKey(event.keyCode)
      let order = WorkspaceActivityView.filters
      if !event.isARepeat, let index = order.firstIndex(of: rootView.filter) {
        let next = (index + (event.keyCode == 123 ? -1 : 1) + order.count) % order.count
        rootView.changeFilter(order[next])
      }
    case 125, 126:
      let filter = rootView.filter
      let step = event.keyCode == 125 ? 1 : -1
      owner?.holdPopoverKey(event.keyCode) { [weak self] in
        guard let self, rootView.filter == filter, window?.isVisible == true else { return }
        rootView.move(by: step)
      }
      rootView.move(by: step)
    case 36, 76:
      owner?.holdPopoverKey(event.keyCode)
      if !event.isARepeat, let active = rootView.items.first(where: { $0.id == rootView.cursor }) {
        rootView.visit(rootView.filter, active)
      }
    case 53:
      owner?.holdPopoverKey(event.keyCode)
      rootView.close()
    default: return false
    }
    return true
  }
}
