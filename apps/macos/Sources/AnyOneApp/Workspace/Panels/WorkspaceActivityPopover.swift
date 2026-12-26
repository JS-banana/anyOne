import AppKit
import SwiftUI

struct WorkspaceActivityItem: Equatable, Identifiable {
  let id: UUID
  let title: String
  let project: String
  let agent: String
  let kind: WorkspaceSidebarContent.Activity.Kind
  let detail: String
}

extension WorkspaceSidebarContent {
  // Build this list only while the popover is open, including folded projects.
  func activityItems(in filter: Activity.Kind? = nil) -> [WorkspaceActivityItem] {
    var items: [Activity.Kind: [WorkspaceActivityItem]] = [:]
    // The working counter also includes parents with an active child and a
    // higher-priority request or unread result in the combined list.
    let members = filter.map { Set(activity[$0]) }
    for group in groups {
      for (index, row) in group.sessions.enumerated() {
        guard members?.contains(row.id) != false, let kind = filter ?? row.activity else {
          continue
        }
        let detail = kind == .working && !row.status.running ? "子调用运行中" : row.status.text
        let context = [row.directoryLabel, "第 \(index + 1) 项"].compactMap { $0 }.joined(
          separator: " · ")
        items[kind, default: []].append(
          WorkspaceActivityItem(
            id: row.id, title: row.title, project: "\(group.name) · \(context)",
            agent: row.agent, kind: kind, detail: detail))
      }
    }
    return Activity.Kind.allCases.flatMap { items[$0] ?? [] }
  }
}

struct WorkspaceActivityView: View {
  let filter: WorkspaceSidebarContent.Activity.Kind?
  private(set) var items: [WorkspaceActivityItem]
  private(set) var cursor: UUID?
  private(set) var current: UUID?
  var visit: (UUID) -> Void = { _ in }
  var close: () -> Void = {}

  init(_ content: WorkspaceSidebarContent, filter: WorkspaceSidebarContent.Activity.Kind? = nil) {
    self.filter = filter
    items = content.activityItems(in: filter)
    cursor = items.first?.id
    current = content.selected
  }

  mutating func receive(_ updated: [WorkspaceActivityItem], selected: UUID?) {
    items = updated
    current = selected
    // A disappearing row must not redirect Return to a different session.
    if !items.contains(where: { $0.id == cursor }) { cursor = nil }
  }

  mutating func move(by step: Int) {
    guard !items.isEmpty else { return }
    let index = items.firstIndex { $0.id == cursor } ?? (step > 0 ? -1 : items.count)
    cursor = items[min(max(index + step, 0), items.count - 1)].id
  }

  var body: some View {
    VStack(alignment: .leading, spacing: 8) {
      HStack {
        Text(filter?.rawValue ?? "活动会话").font(.system(size: 13, weight: .semibold))
          .accessibilityAddTraits(.isHeader)
        Spacer()
      }
      .padding(.horizontal, 6)
      if items.isEmpty {
        Text("暂无活动").font(.system(size: 12)).foregroundStyle(.secondary)
          .padding(.horizontal, 6).frame(height: 48)
      } else {
        ScrollViewReader { scroll in
          ScrollView {
            LazyVStack(spacing: 0) {
              ForEach(items) { item in
                Button {
                  visit(item.id)
                } label: {
                  HStack(spacing: 9) {
                    SidebarAgentMark(agent: item.agent)
                    VStack(alignment: .leading, spacing: 4) {
                      Text(item.title).font(.system(size: 13, weight: .medium))
                      HStack(spacing: 6) {
                        Text(item.project).foregroundStyle(.secondary).truncationMode(.middle)
                        Text(item.detail).foregroundStyle(item.kind.tint.color).fixedSize()
                      }
                      .font(.system(size: 11))
                    }
                    .lineLimit(1)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    if current == item.id {
                      Image(systemName: "checkmark").foregroundStyle(.secondary)
                    }
                  }
                  .padding(.horizontal, 8)
                  .frame(height: 48)
                  .contentShape(Rectangle())
                  .background(
                    cursor == item.id ? Theme.rowSelection.color : .clear, in: SidebarAppearance.row
                  )
                }
                .buttonStyle(SidebarRowStyle(radius: 8))
                .accessibilityLabel(item.title)
                .accessibilityValue(
                  [
                    item.project, AgentAppearance.name(item.agent), item.detail,
                    current == item.id ? "当前会话" : nil,
                  ].compactMap { $0 }.joined(separator: "，")
                )
                .accessibilityAddTraits(cursor == item.id ? .isSelected : [])
                .help(item.title + "\n" + item.project)
              }
            }
          }
          .frame(height: CGFloat(min(items.count, 6)) * 48)
          .onChange(of: items.map(\.id), initial: true) {
            if let cursor { scroll.scrollTo(cursor) }
          }
          .onChange(of: cursor) { if let cursor { scroll.scrollTo(cursor) } }
        }
      }
    }
    .padding(10)
    .frame(width: 336)
    .background(Theme.popover.color)
  }
}

@MainActor
final class WorkspaceActivityPopover: NSObject, NSPopoverDelegate, WorkspacePanel {
  private let popover = NSPopover()
  private let hosting: ActivityHostingView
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
    hosting.rootView.visit = { [weak self] in self?.onVisit($0) }
    hosting.rootView.close = { [weak self] in self?.close() }
    let controller = NSViewController()
    controller.view = hosting
    popover.contentViewController = controller
    popover.behavior = .transient
    popover.animates = false
    popover.delegate = self
  }

  func receive(_ content: WorkspaceSidebarContent) {
    let previous = hosting.rootView
    let items = content.activityItems(in: previous.filter)
    guard previous.items != items || previous.current != content.selected else { return }
    hosting.rootView.receive(items, selected: content.selected)
    if previous.items.count != items.count { popover.contentSize = hosting.fittingSize }
  }

  func show(in host: NSView, from anchor: NSView) {
    // Keep the list open even if its last item disappears, so a pending
    // Return cannot land in the terminal.
    popover.contentSize = hosting.fittingSize
    popover.show(
      relativeTo: anchor.convert(anchor.bounds, to: host), of: host, preferredEdge: .minY)
  }

  func handle(_ event: NSEvent) -> Bool { hosting.handle(event) }
  func close() { popover.close() }
  func popoverDidShow(_ notification: Notification) { hosting.window?.makeFirstResponder(hosting) }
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
    case 125: rootView.move(by: 1)
    case 126: rootView.move(by: -1)
    case 36, 76:
      owner?.holdPopoverKey(event.keyCode)
      if !event.isARepeat, let id = rootView.cursor { rootView.visit(id) }
    case 53:
      owner?.holdPopoverKey(event.keyCode)
      rootView.close()
    default: return false
    }
    return true
  }
}
