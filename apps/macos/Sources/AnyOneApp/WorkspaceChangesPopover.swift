import AppKit
import Observation
import SwiftUI

struct WorkspaceControlAnchor: NSViewRepresentable {
  let register: (NSView) -> Void

  func makeNSView(context: Context) -> NSView {
    let view = NSView()
    // Without clipping, AppKit can report the entire hosting view as visibleRect.
    view.clipsToBounds = true
    return view
  }

  func updateNSView(_ view: NSView, context: Context) {
    register(view)
  }
}

struct GitLineCounts: View {
  static let addedColor = Color(red: 0.61, green: 0.81, blue: 0.54)
  static let removedColor = Color(red: 0.97, green: 0.56, blue: 0.66)
  let added: UInt64
  let removed: UInt64

  var body: some View {
    HStack(spacing: 5) {
      Text(verbatim: "+\(added)").foregroundStyle(Self.addedColor)
      Text(verbatim: "−\(removed)").foregroundStyle(Self.removedColor)
    }
    .font(.system(size: 10, weight: .medium, design: .monospaced))
    .fixedSize()
  }
}

struct WorkspaceGitSummaryRow: View {
  static let height: CGFloat = 28
  let summary: WorkspaceGitSummary
  let showsShortcut: Bool
  let open: () -> Void

  var body: some View {
    Button(action: open) {
      HStack(spacing: 6) {
        Text("Files & Diff")
          .lineLimit(1)
        Spacer(minLength: 3)
        if summary.changedFiles == 0 {
          Text("没有改动")
        } else {
          GitLineCounts(added: summary.added, removed: summary.removed)
          Text(summary.changedFiles, format: .number.grouping(.never))
            .font(.system(size: 10, weight: .semibold, design: .monospaced))
            .foregroundStyle(Color(red: 0.97, green: 0.86, blue: 0.66))
            .padding(.horizontal, 4)
            .padding(.vertical, 2)
            .background(.white.opacity(0.07), in: RoundedRectangle(cornerRadius: 4))
            .overlay(RoundedRectangle(cornerRadius: 4).strokeBorder(.white.opacity(0.24)))
        }
        if showsShortcut {
          Text("⌘O")
            .font(.system(size: 10, design: .monospaced))
            .fixedSize()
            .padding(.horizontal, 4)
            .padding(.vertical, 2)
            .overlay(RoundedRectangle(cornerRadius: 4).strokeBorder(.white.opacity(0.13)))
            .accessibilityHidden(true)
        }
      }
      .font(.system(size: 11))
      .foregroundStyle(.secondary)
      .padding(.horizontal, 10)
      .frame(height: Self.height)
      .contentShape(Rectangle())
      .background(.white.opacity(summary.changedFiles == 0 ? 0.02 : 0.045))
    }
    .buttonStyle(.plain)
    .accessibilityLabel("Files & Diff")
    .accessibilityValue(summary.accessibilityValue)
  }
}

@MainActor
@Observable
final class WorkspaceChangesState {
  let project: Int64
  let name: String
  private(set) var list: WorkspaceGitChanges?
  private(set) var selected: WorkspaceGitChanges.File.ID?
  private(set) var loading = true
  @ObservationIgnored var onOpen: (WorkspaceGitChanges.File) -> Void = { _ in }
  @ObservationIgnored var onClose: () -> Void = {}

  init(project: Int64, name: String) {
    self.project = project
    self.name = name
  }

  func receive(_ list: WorkspaceGitChanges?, finished: Bool) {
    if list != nil || finished { self.list = list }
    if finished { loading = false }
    if self.list?.files.contains(where: { $0.id == selected && $0.available }) != true {
      selected = self.list?.files.first(where: \.available)?.id
    }
  }

  func handle(_ event: NSEvent) -> Bool {
    guard event.type == .keyDown,
      event.modifierFlags.intersection([.command, .control, .option, .shift]).isEmpty
    else { return false }
    switch event.keyCode {
    case 125: move(1)
    case 126: move(-1)
    case 36, 76:
      if let file = list?.files.first(where: { $0.id == selected }) { open(file) }
    case 53: onClose()
    default: return false
    }
    return true
  }

  func open(_ file: WorkspaceGitChanges.File) {
    if file.available { onOpen(file) }
  }

  private func move(_ step: Int) {
    let selectable = list?.files.filter(\.available) ?? []
    guard let index = selectable.firstIndex(where: { $0.id == selected }) else { return }
    selected = selectable[min(max(index + step, 0), selectable.count - 1)].id
  }
}

struct WorkspaceChangesView: View {
  static let width: CGFloat = 420
  let state: WorkspaceChangesState

  static func height(for list: WorkspaceGitChanges?) -> CGFloat {
    guard let list, !list.files.isEmpty else { return 74 }
    return 48 + min(CGFloat(list.files.count) * 26, 312) + (list.omitted > 0 ? 22 : 0)
  }

  var body: some View {
    VStack(alignment: .leading, spacing: 8) {
      HStack {
        Text("Files & Diff").font(.system(size: 13, weight: .semibold))
        Text(state.name)
          .font(.system(size: 11))
          .foregroundStyle(.secondary)
          .lineLimit(1)
          .truncationMode(.middle)
        Spacer(minLength: 0)
      }
      .accessibilityAddTraits(.isHeader)
      if let list = state.list, !list.files.isEmpty {
        ScrollViewReader { scroll in
          ScrollView {
            LazyVStack(spacing: 2) {
              ForEach(list.files) { file in row(file) }
            }
          }
          .frame(height: min(CGFloat(list.files.count) * 26, 312))
          .onChange(of: state.selected, initial: true) { _, selected in
            if let selected { scroll.scrollTo(selected) }
          }
        }
        if list.omitted > 0 {
          Text("另有 \(list.omitted) 个文件未列出")
            .font(.system(size: 11))
            .foregroundStyle(.secondary)
        }
      } else {
        Text(state.list != nil ? "没有改动" : state.loading ? "正在读取改动…" : "暂时无法读取改动")
          .font(.system(size: 12))
          .foregroundStyle(.secondary)
          .padding(.vertical, 6)
      }
    }
    .padding(12)
    .frame(width: Self.width, alignment: .leading)
  }

  private func row(_ file: WorkspaceGitChanges.File) -> some View {
    let selected = file.id == state.selected
    return Button {
      state.open(file)
    } label: {
      HStack(spacing: 8) {
        Text(file.status.letter)
          .foregroundStyle(.secondary)
          .frame(width: 13)
        Text(file.displayPath)
          .lineLimit(1)
          .truncationMode(.middle)
          .frame(maxWidth: .infinity, alignment: .leading)
        if let placeholder = file.lineCountPlaceholder {
          Text(placeholder).foregroundStyle(.secondary)
        } else {
          GitLineCounts(added: file.added, removed: file.removed)
        }
      }
      .font(.system(size: 11, design: .monospaced))
      .padding(.horizontal, 6)
      .frame(height: 24)
      .contentShape(Rectangle())
      .background(selected ? Color.accentColor.opacity(0.22) : .clear, in: .rect(cornerRadius: 4))
    }
    .buttonStyle(.plain)
    .disabled(!file.available)
    .help(file.displayPath)
    .accessibilityLabel("\(file.displayPath)，\(file.status.accessibility)")
    .accessibilityValue(file.accessibilityLineCounts)
    .accessibilityAddTraits(selected ? .isSelected : [])
  }
}

@MainActor
final class WorkspaceChangesHostingView: NSHostingView<WorkspaceChangesView> {
  override var acceptsFirstResponder: Bool { true }

  override func keyDown(with event: NSEvent) {
    if !rootView.state.handle(event) { super.keyDown(with: event) }
  }
}

@MainActor
final class WorkspaceChangesPopover: NSObject, NSPopoverDelegate {
  let state: WorkspaceChangesState
  private let popover = NSPopover()
  private let hosting: WorkspaceChangesHostingView
  var onDismiss: () -> Void = {}

  init(project: Int64, name: String) {
    state = WorkspaceChangesState(project: project, name: name)
    hosting = WorkspaceChangesHostingView(rootView: WorkspaceChangesView(state: state))
    super.init()
    let controller = NSViewController()
    controller.view = hosting
    popover.contentViewController = controller
    popover.behavior = .transient
    popover.animates = false
    popover.delegate = self
    state.onClose = { [weak self] in self?.close() }
    resize()
  }

  func show(relativeTo rect: NSRect, of anchor: NSView) {
    popover.show(relativeTo: rect, of: anchor, preferredEdge: .maxX)
  }

  func receive(_ list: WorkspaceGitChanges?, finished: Bool) {
    state.receive(list, finished: finished)
    resize()
  }

  func close() { popover.close() }

  func popoverDidShow(_ notification: Notification) {
    hosting.window?.makeFirstResponder(hosting)
  }

  func popoverDidClose(_ notification: Notification) { onDismiss() }

  private func resize() {
    popover.contentSize = NSSize(
      width: WorkspaceChangesView.width, height: WorkspaceChangesView.height(for: state.list))
  }
}
