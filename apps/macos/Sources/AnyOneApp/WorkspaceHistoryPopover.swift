import AppKit
import CAnyoneCore
import Observation
import SwiftUI

struct WorkspaceHistoryRow: Equatable, Sendable, Identifiable {
  let id: UUID
  let projectID: Int64
  let projectName: String
  let agent: String
  let title: String?
  let model: String?
  let effort: String?
  let createdAt: Date
  let archivedAt: Date
  let startsNewConversation: Bool

  var displayTitle: String {
    WorkspacePresentation.title(title, agent: agent, createdAt: createdAt)
  }

  var reopenHint: String? {
    if agent == "shell" { return "将在原目录启动新终端" }
    return startsNewConversation ? "没有可接续的记录，将新开对话" : nil
  }

  var modelAndEffort: String {
    [model, effort].compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: " · ")
  }
}

extension WorkspaceHistoryRow {
  // Copy each value while its bytes are still borrowed from the callback.
  init(_ row: AnyoneArchivedSession) {
    self.init(
      id: UUID(uuid: row.uuid.bytes), projectID: row.project_id,
      projectName: copy(row.project_name) ?? "", agent: copy(row.agent_kind) ?? "",
      title: copy(row.title), model: copy(row.model), effort: copy(row.effort),
      createdAt: Date(timeIntervalSince1970: Double(row.created_at) / 1000),
      archivedAt: Date(timeIntervalSince1970: Double(row.archived_at) / 1000),
      startsNewConversation: row.starts_new_conversation)
  }
}

@MainActor
@Observable
final class WorkspaceHistoryState {
  struct Group: Identifiable {
    let id: Int64
    let name: String
    var rows: [WorkspaceHistoryRow]
  }

  let now: Date
  private(set) var rows: [WorkspaceHistoryRow] = []
  private(set) var selected: UUID?
  private(set) var filter = ""
  private(set) var loading = true
  private(set) var loadError: String?
  private(set) var reopenError: String?
  @ObservationIgnored var onQuery: (String, @escaping WorkspaceRuntime.Completion) -> Void = {
    _, _ in
  }
  @ObservationIgnored var onOpen: (UUID) -> Void = { _ in }
  @ObservationIgnored var onClose: () -> Void = {}
  @ObservationIgnored var onResize: () -> Void = {}
  @ObservationIgnored private var queryRevision: UInt64 = 0
  @ObservationIgnored private(set) var searchTask: Task<Void, Never>?

  init(now: Date = Date()) { self.now = now }

  var groups: [Group] {
    var groups: [Group] = []
    for row in rows {
      if let index = groups.indices.last, groups[index].id == row.projectID {
        groups[index].rows.append(row)
      } else {
        groups.append(Group(id: row.projectID, name: row.projectName, rows: [row]))
      }
    }
    return groups
  }

  var emptyMessage: String {
    if let loadError { return loadError }
    if loading { return "正在读取历史会话…" }
    return filter.isEmpty ? "还没有关闭过的会话" : "没有匹配的会话"
  }

  func search(_ filter: String, debounce: Bool = false) {
    searchTask?.cancel()
    if self.filter != filter { rows = [] }
    self.filter = filter
    loading = true
    loadError = nil
    queryRevision &+= 1
    let revision = queryRevision
    onResize()
    if debounce {
      searchTask = Task { [weak self] in
        try? await Task.sleep(for: .milliseconds(150))
        guard !Task.isCancelled else { return }
        self?.submitQuery(filter, revision: revision)
      }
    } else {
      submitQuery(filter, revision: revision)
    }
  }

  private func submitQuery(_ filter: String, revision: UInt64) {
    onQuery(filter) { [weak self] result in
      guard let self, revision == self.queryRevision else { return }
      switch result {
      case .success(.history(let rows)): self.receive(rows)
      case .failure(let error):
        self.loadError = error.message
        self.receive([])
      default: break
      }
    }
  }

  func receive(_ rows: [WorkspaceHistoryRow]) {
    self.rows = rows
    loading = false
    if !rows.contains(where: { $0.id == selected }) { selected = rows.first?.id }
    onResize()
  }

  func setReopenError(_ error: WorkspaceError?) {
    reopenError = error?.message
    onResize()
  }

  func select(_ id: UUID) { selected = id }

  func open(_ id: UUID) {
    if rows.contains(where: { $0.id == id }) { onOpen(id) }
  }

  func handle(_ event: NSEvent) -> Bool {
    guard event.type == .keyDown,
      event.modifierFlags.intersection([.command, .control, .option, .shift]).isEmpty
    else { return false }
    switch event.keyCode {
    case 125: move(1)
    case 126: move(-1)
    case 36, 76: if let selected { open(selected) }
    case 53: onClose()
    default: return false
    }
    return true
  }

  private func move(_ step: Int) {
    guard let index = rows.firstIndex(where: { $0.id == selected }) else { return }
    selected = rows[min(max(index + step, 0), rows.count - 1)].id
  }
}

private struct WorkspaceHistoryView: View {
  let state: WorkspaceHistoryState
  private static let columnSpacing: CGFloat = 8
  private static let headerHeight: CGFloat = 24

  static func height(for state: WorkspaceHistoryState) -> CGFloat {
    let rows = state.rows.reduce(CGFloat.zero) { $0 + rowHeight($1) }
    let list = state.rows.isEmpty ? 32 : min(316, rows + CGFloat(state.groups.count) * headerHeight)
    return list + (state.reopenError == nil ? 0 : 36)
  }

  private static func rowHeight(_ item: WorkspaceHistoryRow) -> CGFloat {
    item.reopenHint == nil ? 45 : 61
  }

  var body: some View {
    VStack(alignment: .leading, spacing: 0) {
      if let error = state.reopenError {
        Text(error)
          .font(.system(size: 11))
          .foregroundStyle(.orange)
          .lineLimit(2)
          .frame(height: 36)
          .padding(.horizontal, 7)
          .accessibilityLabel("无法重新打开会话，\(error)")
      }
      if state.rows.isEmpty {
        Text(state.emptyMessage)
          .font(.system(size: 12))
          .foregroundStyle(.secondary)
          .padding(.horizontal, 7)
          .frame(height: 32)
      } else {
        ScrollViewReader { scroll in
          ScrollView {
            LazyVStack(alignment: .leading, spacing: 0) {
              ForEach(state.groups) { group in
                Text(group.name)
                  .font(.system(size: 11, weight: .semibold))
                  .foregroundStyle(.secondary)
                  .lineLimit(1)
                  .padding(.horizontal, 7)
                  .frame(height: Self.headerHeight)
                  .accessibilityAddTraits(.isHeader)
                ForEach(group.rows) { item in row(item).id(item.id) }
              }
            }
          }
          .onChange(of: state.selected) { _, selected in
            if let selected { scroll.scrollTo(selected) }
          }
        }
      }
    }
    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
  }

  private func row(_ item: WorkspaceHistoryRow) -> some View {
    let selected = item.id == state.selected
    return Button {
      state.select(item.id)
    } label: {
      HStack(spacing: Self.columnSpacing) {
        AgentIcon(agent: item.agent, size: 18)
          .frame(width: 25, height: 25)
          .background(.white.opacity(0.05), in: RoundedRectangle(cornerRadius: 6))
          .accessibilityLabel(AgentAppearance.name(item.agent))
        VStack(alignment: .leading, spacing: 3) {
          HStack(spacing: Self.columnSpacing) {
            Text(item.displayTitle)
              .font(.system(size: 12, weight: selected ? .semibold : .regular))
              .lineLimit(1)
              .frame(maxWidth: .infinity, alignment: .leading)
            Text(WorkspacePresentation.relativeTime(since: item.archivedAt, now: state.now))
              .font(.system(size: 10))
              .foregroundStyle(.secondary)
              .fixedSize()
          }
          if !item.modelAndEffort.isEmpty {
            Text(item.modelAndEffort)
              .font(.system(size: 10, design: .monospaced))
              .foregroundStyle(.secondary)
              .lineLimit(1)
          }
          if let hint = item.reopenHint {
            Text(hint)
              .font(.system(size: 11))
              .foregroundStyle(.secondary)
          }
        }
      }
      .padding(.horizontal, 7)
      .frame(height: Self.rowHeight(item))
      .background(selected ? Color.accentColor.opacity(0.22) : .clear, in: .rect(cornerRadius: 6))
      .contentShape(Rectangle())
    }
    .buttonStyle(SidebarRowStyle(radius: 6))
    .help(
      "\(item.displayTitle)\n关闭于 \(item.archivedAt.formatted(date: .abbreviated, time: .standard))"
    )
    .simultaneousGesture(TapGesture(count: 2).onEnded { state.open(item.id) })
    .accessibilityAddTraits(selected ? .isSelected : [])
    .accessibilityAction(named: "重新打开") { state.open(item.id) }
  }
}

@MainActor
private final class WorkspaceHistoryHostingView: NSHostingView<WorkspaceHistoryView> {
  override func keyDown(with event: NSEvent) {
    if !rootView.state.handle(event) { super.keyDown(with: event) }
  }
}

@MainActor
final class WorkspaceHistoryContent: NSView, NSSearchFieldDelegate {
  static let width: CGFloat = 400
  private static let inset: CGFloat = 12
  private static let searchHeight: CGFloat = 24
  private static let spacing: CGFloat = 6
  let searchField = NSSearchField()
  let state: WorkspaceHistoryState

  init(state: WorkspaceHistoryState) {
    self.state = state
    super.init(frame: NSRect(origin: .zero, size: Self.contentSize(for: state)))
    SidebarAppearance.setListBackground(self)
    let placeholder = "搜索项目、标题、Agent 或模型"
    searchField.placeholderString = placeholder
    searchField.setAccessibilityLabel(placeholder)
    searchField.delegate = self
    let list = WorkspaceHistoryHostingView(rootView: WorkspaceHistoryView(state: state))
    list.sizingOptions = []
    list.safeAreaRegions = []
    searchField.translatesAutoresizingMaskIntoConstraints = false
    list.translatesAutoresizingMaskIntoConstraints = false
    addSubview(searchField)
    addSubview(list)
    let inset = Self.inset
    NSLayoutConstraint.activate([
      searchField.topAnchor.constraint(equalTo: topAnchor, constant: inset),
      searchField.leadingAnchor.constraint(equalTo: leadingAnchor, constant: inset),
      searchField.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -inset),
      searchField.heightAnchor.constraint(equalToConstant: Self.searchHeight),
      list.topAnchor.constraint(equalTo: searchField.bottomAnchor, constant: Self.spacing),
      list.leadingAnchor.constraint(equalTo: searchField.leadingAnchor),
      list.trailingAnchor.constraint(equalTo: searchField.trailingAnchor),
      list.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -inset),
    ])
  }

  required init?(coder: NSCoder) { nil }

  var contentSize: NSSize { Self.contentSize(for: state) }

  private static func contentSize(for state: WorkspaceHistoryState) -> NSSize {
    NSSize(
      width: Self.width,
      height: 2 * Self.inset + Self.searchHeight + Self.spacing
        + WorkspaceHistoryView.height(for: state))
  }

  func controlTextDidChange(_ notification: Notification) {
    guard (searchField.currentEditor() as? NSTextView)?.hasMarkedText() != true else {
      return
    }
    state.search(searchField.stringValue, debounce: true)
  }

  func control(_ control: NSControl, textView: NSTextView, doCommandBy selector: Selector) -> Bool {
    guard let event = NSApp.currentEvent else { return false }
    return handle(event)
  }

  func handle(_ event: NSEvent) -> Bool {
    guard (searchField.currentEditor() as? NSTextView)?.hasMarkedText() != true else {
      return false
    }
    return state.handle(event)
  }
}

@MainActor
final class WorkspaceHistoryPopover: NSObject, NSPopoverDelegate {
  static let buttonWidth: CGFloat = 28
  let state = WorkspaceHistoryState()
  private let popover = NSPopover()
  private let content: WorkspaceHistoryContent
  var onDismiss: () -> Void = {}

  override init() {
    content = WorkspaceHistoryContent(state: state)
    super.init()
    let controller = NSViewController()
    controller.view = content
    popover.contentViewController = controller
    popover.behavior = .transient
    popover.animates = false
    popover.delegate = self
    popover.contentSize = content.contentSize
    state.onResize = { [weak self] in
      if let self { self.popover.contentSize = self.content.contentSize }
    }
    state.onClose = { [weak self] in self?.close() }
  }

  var isKeyWindow: Bool { content.window?.isKeyWindow == true }

  func show(from anchor: NSView) {
    popover.show(relativeTo: anchor.bounds, of: anchor, preferredEdge: .minY)
  }

  func focusSearch() { content.window?.makeFirstResponder(content.searchField) }
  func handle(_ event: NSEvent) -> Bool { content.handle(event) }
  func close() { popover.close() }

  func popoverDidShow(_ notification: Notification) { focusSearch() }
  func popoverDidClose(_ notification: Notification) { onDismiss() }
}
