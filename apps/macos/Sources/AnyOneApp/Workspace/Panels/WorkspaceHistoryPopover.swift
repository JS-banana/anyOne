import AppKit
import Observation
import SwiftUI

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
  @ObservationIgnored weak var owner: WorkspaceWindow?
  @ObservationIgnored private var selectFirstResult = true
  @ObservationIgnored var onQuery: (String, @escaping WorkspaceRuntime.Completion) -> Void = {
    _, _ in
  }
  @ObservationIgnored var onOpen: (UUID) -> Void = { _ in }
  @ObservationIgnored var onClose: () -> Void = {}
  var opening = false
  @ObservationIgnored var composing: () -> Bool = { false }
  private var closed = false
  @ObservationIgnored private var queryRevision: UInt64 = 0
  // A background refresh of the same filter does not replace a user action.
  @ObservationIgnored private(set) var filterRevision: UInt64 = 0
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
    guard !closed else { return }
    searchTask?.cancel()
    if self.filter != filter {
      filterRevision &+= 1
      rows = []
      reopenError = nil
      selected = nil
      selectFirstResult = true
    }
    self.filter = filter
    loading = true
    loadError = nil
    queryRevision &+= 1
    let revision = queryRevision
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
    if selectFirstResult {
      selected = rows.first?.id
      selectFirstResult = rows.isEmpty
    } else if !rows.contains(where: { $0.id == selected }) {
      // Refreshing the same search must not redirect a pending Return.
      selected = nil
    }
  }

  func setReopenError(_ error: WorkspaceError?) {
    reopenError = error?.message
  }

  var choice: WorkspaceHistoryRow? { rows.first { $0.id == selected } }

  var canConfirm: Bool {
    guard !closed, !loading, !opening, let choice else { return false }
    return choice.recovery != .checking
  }

  func select(_ id: UUID) {
    guard !closed, !loading, id != selected, rows.contains(where: { $0.id == id }) else { return }
    selected = id
    filterRevision &+= 1
    reopenError = nil
  }

  func dismiss() {
    closed = true
    queryRevision &+= 1
    searchTask?.cancel()
    searchTask = nil
    owner = nil
  }

  func open(_ id: UUID) {
    guard !closed, !loading, !opening, !composing(),
      rows.contains(where: { $0.id == id && $0.recovery != .checking })
    else { return }
    onOpen(id)
  }

  func handle(_ event: NSEvent) -> Bool {
    guard event.type == .keyDown,
      event.modifierFlags.intersection([.command, .control, .option, .shift]).isEmpty
    else { return false }
    switch event.keyCode {
    case 125, 126:
      let step = event.keyCode == 125 ? 1 : -1
      owner?.holdPopoverKey(event.keyCode) { [weak self] in self?.move(step) }
      move(step)
    case 36, 76:
      owner?.holdPopoverKey(event.keyCode)
      if !event.isARepeat, let selected { open(selected) }
    case 53:
      owner?.holdPopoverKey(event.keyCode)
      onClose()
    default: return false
    }
    return true
  }

  private func move(_ step: Int) {
    guard !rows.isEmpty else { return }
    let index = rows.firstIndex(where: { $0.id == selected }) ?? (step > 0 ? -1 : rows.count)
    select(rows[min(max(index + step, 0), rows.count - 1)].id)
  }
}

private struct WorkspaceHistoryView: View {
  let state: WorkspaceHistoryState

  var body: some View {
    VStack(alignment: .leading, spacing: 0) {
      if let error = state.reopenError {
        Label(error, systemImage: "exclamationmark.triangle")
          .font(.system(size: 12))
          .foregroundStyle(DesignTokens.Semantic.waiting.color)
          .lineLimit(2).padding(.horizontal, 12).frame(minHeight: 36)
          .accessibilityLabel("无法重新打开会话，\(error)")
      }
      if state.rows.isEmpty {
        Text(state.emptyMessage)
          .font(.system(size: 13))
          .foregroundStyle(DesignTokens.Text.secondary.color)
          .frame(maxWidth: .infinity, maxHeight: .infinity)
      } else {
        ScrollViewReader { scroll in
          ScrollView {
            LazyVStack(alignment: .leading, spacing: 0) {
              ForEach(state.groups) { group in
                Text(group.name)
                  .font(.system(size: 11.5, weight: .semibold))
                  .foregroundStyle(DesignTokens.Text.tertiary.color)
                  .lineLimit(1).truncationMode(.middle)
                  .padding(.horizontal, 11).frame(height: 29)
                  .accessibilityAddTraits(.isHeader)
                ForEach(group.rows) { item in row(item).id(item.id) }
              }
            }
          }
          .disabled(state.loading)
          .onChange(of: state.selected) { _, selected in
            if let selected { scroll.scrollTo(selected) }
          }
        }
      }
    }
    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
  }

  private func row(_ item: WorkspaceHistoryRow) -> some View {
    let selected = state.selected == item.id
    let shape = RoundedRectangle(cornerRadius: 9, style: .continuous)
    let path = WorkspaceDirectory.display(item.cwd)
    let folder = (path as NSString).lastPathComponent
    let detail = [
      folder == item.projectName ? nil : folder,
      item.modelAndEffort.isEmpty
        ? (item.agent == "shell" ? "Shell" : AgentAppearance.name(item.agent))
        : item.modelAndEffort,
    ]
    .compactMap { $0 }.joined(separator: " · ")
    let clock = WorkspacePresentation.relativeTime(since: item.archivedAt, now: state.now)
    return Button {
      state.select(item.id)
    } label: {
      HStack(spacing: 11) {
        AgentIcon(agent: item.agent, size: 19).accessibilityHidden(true)
        VStack(alignment: .leading, spacing: 4) {
          Text(item.displayTitle)
            .font(.system(size: 13.5, weight: selected ? .semibold : .medium))
            .foregroundStyle(
              selected ? DesignTokens.Text.selected.color : DesignTokens.Text.primary.color
            )
            .lineLimit(1)
          Text(verbatim: detail).lineLimit(1).truncationMode(.middle)
            .font(.system(size: 11.5))
            .foregroundStyle(
              selected ? DesignTokens.Text.selectedDetail.color : DesignTokens.Text.secondary.color)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        if item.recovery.needsReview {
          Image(systemName: "exclamationmark.circle")
            .foregroundStyle(DesignTokens.Semantic.waiting.color)
            .help(item.recovery.detail)
        }
        Text(clock == "刚刚" ? clock : clock + "前")
          .font(.system(size: 11.5).monospacedDigit())
          .foregroundStyle(
            selected ? DesignTokens.Text.selectedDetail.color : DesignTokens.Text.tertiary.color
          )
          .fixedSize()
      }
      .padding(.horizontal, 14)
      .frame(height: 58)
      .background {
        if selected {
          shape.fill(DesignTokens.Fill.currentSession.color)
            .strokeBorder(DesignTokens.Stroke.selectedRim.color, lineWidth: 0.75)
        }
      }
      .contentShape(Rectangle())
    }
    .buttonStyle(SidebarRowStyle(radius: 9))
    .help(
      "\(item.displayTitle)\n\(path)\n\(item.recovery.detail)\n关闭于 \(item.archivedAt.formatted(date:.abbreviated,time:.standard))"
    )
    .simultaneousGesture(TapGesture(count: 2).onEnded { state.open(item.id) })
    .accessibilityLabel(item.displayTitle)
    .accessibilityValue(
      [
        item.projectName, path, AgentAppearance.name(item.agent), item.modelAndEffort,
        item.recovery.detail,
      ].filter { !$0.isEmpty }.joined(separator: "，")
    )
    .accessibilityAddTraits(selected ? .isSelected : [])
    .accessibilityAction(named: Text(item.recovery.action)) { state.open(item.id) }
  }
}

private struct HistoryActions: View {
  let state: WorkspaceHistoryState
  var body: some View {
    let item = state.choice
    let path = item.map { WorkspaceDirectory.display($0.cwd) }
    return HStack(spacing: 12) {
      Text(verbatim: state.loading ? "正在核对…" : path ?? "选择要打开的会话")
        .font(.system(size: 12))
        .lineLimit(1).truncationMode(.middle)
        .foregroundStyle(DesignTokens.Text.secondary.color)
        .help(path ?? "")
        .frame(maxWidth: .infinity, alignment: .leading)
      Button {
        if let item { state.open(item.id) }
      } label: {
        HStack(spacing: 9) {
          Text(state.opening ? "正在核对…" : item?.recovery.action ?? "打开")
          Image(systemName: "return").font(.system(size: 11, weight: .medium))
        }
        .font(.system(size: 12, weight: .semibold))
        .padding(.horizontal, 14).frame(height: 30)
        .contentShape(Rectangle())
      }
      .buttonStyle(ProminentActionStyle(radius: 8))
      .disabled(!state.canConfirm)
      .help(item?.recovery.detail ?? "")
      .accessibilityHint(item?.recovery.detail ?? "")
    }
    .padding(.horizontal, 20)
    .frame(height: 56)
    .background(DesignTokens.Fill.rowHover.color)
    .overlay(alignment: .top) {
      Rectangle().fill(DesignTokens.Stroke.hairline.color).frame(height: 1)
    }
  }
}

@MainActor
final class WorkspaceHistoryContent: ThemePane, NSSearchFieldDelegate {
  static let preferred = NSSize(width: 540, height: 508)
  let searchField = WorkspaceSearchField()
  let state: WorkspaceHistoryState
  private let footer: NSView

  static func frame(in bounds: CGRect) -> CGRect {
    let width = min(preferred.width, max(1, bounds.width - 24))
    let height = min(preferred.height, max(1, bounds.height - 64))
    return CGRect(
      x: (bounds.width - width) / 2, y: max(52, ((bounds.height - height) / 3).rounded()),
      width: width, height: height)
  }

  init(state: WorkspaceHistoryState) {
    self.state = state
    let actions = NSHostingView(rootView: HistoryActions(state: state))
    actions.sizingOptions = []
    actions.safeAreaRegions = []
    footer = actions
    super.init(
      DesignTokens.Surface.elevated, border: DesignTokens.Stroke.hairline, borderWidth: 1,
      frame: .init(origin: .zero, size: Self.preferred))
    layer?.cornerRadius = 16
    layer?.masksToBounds = true
    let title = NSTextField(labelWithString: "历史会话")
    title.font = .systemFont(ofSize: 16, weight: .semibold)
    title.textColor = DesignTokens.Text.primary.native
    let close = HoverIconButton(
      symbol: "xmark", accessibilityDescription: "关闭历史会话", pointSize: 13, target: self,
      action: #selector(closePanel))
    close.toolTip = "关闭历史会话（Esc）"
    close.setAccessibilityLabel("关闭历史会话")
    let placeholder = "搜索项目、会话、Agent 或模型"
    searchField.placeholderString = placeholder
    searchField.setAccessibilityLabel(placeholder)
    searchField.delegate = self
    let list = NSHostingView(rootView: WorkspaceHistoryView(state: state))
    list.sizingOptions = []
    list.safeAreaRegions = []
    for view in [title, close, searchField, list, footer] {
      view.translatesAutoresizingMaskIntoConstraints = false
      addSubview(view)
    }
    NSLayoutConstraint.activate([
      title.topAnchor.constraint(equalTo: topAnchor, constant: 19),
      title.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 21),
      close.widthAnchor.constraint(equalToConstant: 27),
      close.heightAnchor.constraint(equalToConstant: 27),
      close.centerYAnchor.constraint(equalTo: title.centerYAnchor),
      close.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -18),
      searchField.topAnchor.constraint(equalTo: topAnchor, constant: 58),
      searchField.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 20),
      searchField.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -20),
      searchField.heightAnchor.constraint(equalToConstant: 32),
      list.topAnchor.constraint(equalTo: searchField.bottomAnchor, constant: 12),
      list.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 10),
      list.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -10),
      list.bottomAnchor.constraint(equalTo: footer.topAnchor),
      footer.leadingAnchor.constraint(equalTo: leadingAnchor),
      footer.trailingAnchor.constraint(equalTo: trailingAnchor),
      footer.heightAnchor.constraint(equalToConstant: 56),
      footer.bottomAnchor.constraint(equalTo: bottomAnchor),
    ])
    state.composing = { [weak self] in self?.composing == true }
  }

  required init?(coder: NSCoder) { nil }
  var contentSize: NSSize { bounds.size }
  var composing: Bool { (searchField.currentEditor() as? NSTextView)?.hasMarkedText() == true }
  @objc private func closePanel() { state.onClose() }

  func controlTextDidChange(_ notification: Notification) {
    guard !composing else { return }
    state.search(searchField.stringValue, debounce: true)
  }
  func control(_ control: NSControl, textView: NSTextView, doCommandBy selector: Selector) -> Bool {
    guard let event = NSApp.currentEvent else { return false }
    return handle(event)
  }
  func handle(_ event: NSEvent) -> Bool {
    guard !composing else { return false }
    return state.handle(event)
  }
}

@MainActor
final class WorkspaceHistoryPopover: WorkspacePanel {
  let state: WorkspaceHistoryState
  private let content: WorkspaceHistoryContent
  private let host = WorkspaceOverlay()
  var onDismiss: () -> Void = {}
  init(now: Date = Date()) {
    state = WorkspaceHistoryState(now: now)
    content = WorkspaceHistoryContent(state: state)
    state.onClose = { [weak self] in self?.close() }
    host.onClose = state.onClose
    host.onReposition = { [weak self] in self?.position() }
    host.onKey = { [weak self] event in self?.handle(event) == true }
  }

  var isKeyWindow: Bool { content.window?.isKeyWindow == true }
  var composing: Bool { content.composing }
  func show(from anchor: NSView) {
    guard let owner = anchor.window as? WorkspaceWindow else {
      onDismiss()
      return
    }
    state.owner = owner
    position()
    host.show(in: owner, content: content)
    host.layoutSubtreeIfNeeded()
    focusSearch()
  }

  private func position() {
    guard let root = state.owner?.contentView else { return }
    host.place(WorkspaceHistoryContent.frame(in: root.bounds), in: root)
  }
  func focusSearch() { content.window?.makeFirstResponder(content.searchField) }
  func setFilter(_ value: String) {
    content.searchField.stringValue = value
    state.search(value)
  }
  func handle(_ event: NSEvent) -> Bool { content.handle(event) }
  func close() {
    state.dismiss()
    host.dismiss()
    onDismiss()
  }
}
