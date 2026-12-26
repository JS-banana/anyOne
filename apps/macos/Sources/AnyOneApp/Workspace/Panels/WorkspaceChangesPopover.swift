import AppKit
import Observation
import SwiftUI

@MainActor
func copyWorkspacePath(_ path: String, to board: NSPasteboard = .general) {
  board.clearContents()
  if !board.setString(path, forType: .string) { NSSound.beep() }
}

struct GitLineCounts: View {
  static let addedColor = Theme.ready.color
  static let removedColor = Theme.removal.color
  let added: UInt64
  let removed: UInt64

  var body: some View {
    HStack(spacing: 5) {
      if added > 0 { Text(verbatim: "+\(added)").foregroundStyle(Self.addedColor) }
      if removed > 0 { Text(verbatim: "−\(removed)").foregroundStyle(Self.removedColor) }
    }
    .font(.system(size: 10, weight: .medium, design: .monospaced))
    .fixedSize()
  }
}

struct WorkspaceGitSummaryRow: View {
  static let height: CGFloat = 28
  let summary: WorkspaceGitSummary
  let branch: String?
  let showsShortcut: Bool
  let open: () -> Void

  var body: some View {
    Button(action: open) {
      HStack(spacing: 7) {
        Image(systemName: branch == nil ? "square.stack.3d.up" : "arrow.triangle.branch")
          .font(.system(size: 11, weight: .medium))
        if summary.cwd == nil {
          Text("项目根").fixedSize()
        } else if branch == nil {
          Text(summary.scope)
            .lineLimit(1).truncationMode(.middle).frame(maxWidth: 82, alignment: .leading)
        }
        if let branch {
          Text(branch)
            .fontDesign(.monospaced)
            .lineLimit(1)
            .truncationMode(.middle)
            .frame(minWidth: 38, alignment: .leading)
            .layoutPriority(1)
        }
        if !summary.isReady {
          Text(summary.failed ? "读取失败，点按重试" : "正在核对工作树…")
          Spacer(minLength: 0)
        } else if summary.added > 0 || summary.removed > 0 {
          ViewThatFits(in: .horizontal) {
            Text("\(summary.changedFiles) 个文件").fixedSize()
            Color.clear.frame(width: 0, height: 0)
          }
          Spacer(minLength: 0)
          ViewThatFits(in: .horizontal) {
            GitLineCounts(added: summary.added, removed: summary.removed)
            Image(systemName: "ellipsis")
          }
          .layoutPriority(2)
        } else {
          Text(summary.showsChanges ? "\(summary.changedFiles) 文件" : "无改动").fixedSize()
          Spacer(minLength: 0)
        }
        if summary.refreshing && summary.isReady {
          Text("刷新中").fixedSize()
        } else if showsShortcut && branch == nil {
          Text("⌘O").fixedSize().padding(.horizontal, 5).padding(.vertical, 1)
            .background(.primary.opacity(0.055), in: RoundedRectangle(cornerRadius: 4))
        }
      }
      .font(.system(size: 11, weight: .medium).monospacedDigit())
      .foregroundStyle(Theme.neutral.color)
      .lineLimit(1)
      .padding(.leading, branch == nil ? 26 : 12)
      .padding(.trailing, 12)
      .frame(height: Self.height)
      .overlay(alignment: .bottom) { Divider() }
      .contentShape(Rectangle())
    }
    .buttonStyle(SidebarRowStyle(radius: 5))
    .accessibilityLabel("查看工作树改动")
    .accessibilityValue(summary.detail)
    .help(
      ([summary.worktree.map(WorkspaceDirectory.display), summary.branch, summary.detail].compactMap
      { $0 }.joined(
        separator: " · "))
        + (showsShortcut ? "（⌘O）" : ""))
  }
}

@MainActor
@Observable
final class WorkspaceChangesState {
  let project: WorkspaceSnapshot.Project
  let cwd: String
  let origin: WorkspaceSidebarContent.Run?
  private(set) var list: WorkspaceGitChanges?
  private(set) var selected: WorkspaceGitChanges.File.ID?
  private(set) var loading = true
  var opening = false
  private(set) var openError: String?
  @ObservationIgnored weak var owner: WorkspaceWindow?
  @ObservationIgnored var onOpen: (WorkspaceGitChanges.File) -> Void = { _ in }
  @ObservationIgnored var onClose: () -> Void = {}

  init(project: WorkspaceSnapshot.Project, session: WorkspaceSnapshot.Session? = nil) {
    self.project = project
    origin = session.map(WorkspaceSidebarContent.Run.init)
    cwd = session?.cwd ?? project.git.cwd ?? project.root
  }

  var root: String {
    if let worktree = list?.worktree { return worktree }
    if cwd.utf8.elementsEqual((project.git.cwd ?? project.root).utf8),
      let worktree = project.git.worktree
    {
      return worktree
    }
    return cwd
  }

  func matchesProject(in snapshot: WorkspaceSnapshot) -> Bool {
    if let origin,
      !snapshot.sessions.contains(where: {
        WorkspaceSidebarContent.Run($0) == origin && $0.cwd.utf8.elementsEqual(cwd.utf8)
      })
    {
      return false
    }
    return snapshot.projects.contains {
      $0.id == project.id && $0.root.utf8.elementsEqual(project.root.utf8)
    }
  }

  func receive(_ list: WorkspaceGitChanges?, finished: Bool) {
    guard loading, list != nil || finished else { return }
    if let source = list?.cwd, !source.utf8.elementsEqual(cwd.utf8) {
      if finished {
        self.list = nil
        selected = nil
        loading = false
      }
      return
    }
    let firstResult = self.list?.files.contains(where: \.available) != true
    let changedScope =
      self.list.map { old in
        old.revision != list?.revision
          || old.worktree?.utf8.elementsEqual((list?.worktree ?? "").utf8) == false
          || old.branch != list?.branch
      } ?? false
    self.list = list
    if finished { loading = false }
    if changedScope {
      selected = nil
    } else if firstResult {
      selected = list?.files.first(where: \.available)?.id
    } else if list?.files.contains(where: { $0.id == selected && $0.available }) != true {
      // The refresh must not retarget an imminent Return to another file.
      selected = nil
    }
  }

  func invalidate(_ message: String) {
    loading = false
    list = nil
    selected = nil
    openError = message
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
      if !event.isARepeat, let file = list?.files.first(where: { $0.id == selected }) { open(file) }
    case 53:
      owner?.holdPopoverKey(event.keyCode)
      onClose()
    default: return false
    }
    return true
  }

  func open(_ file: WorkspaceGitChanges.File) {
    if !opening, let current = list?.files.first(where: { $0 == file && $0.available }) {
      onOpen(current)
    }
  }

  func copyPath(
    of file: WorkspaceGitChanges.File, relative: Bool, to board: NSPasteboard = .general
  ) {
    // Use the clicked row's original bytes. Display text can contain escapes
    // or replacement characters and is never a filesystem path.
    guard list?.files.contains(where: { $0.id == file.id && $0.available }) == true,
      let path = String(bytes: file.path, encoding: .utf8)
    else { return }
    let prefix = root.hasSuffix("/") ? root : root + "/"
    copyWorkspacePath(relative ? path : prefix + path, to: board)
  }

  private func move(_ step: Int) {
    let selectable = list?.files.filter(\.available) ?? []
    guard !selectable.isEmpty else { return }
    let index =
      selectable.firstIndex(where: { $0.id == selected }) ?? (step > 0 ? -1 : selectable.count)
    selected = selectable[min(max(index + step, 0), selectable.count - 1)].id
  }
}

struct WorkspaceChangesView: View {
  static let width: CGFloat = 420
  let state: WorkspaceChangesState

  static func height(for list: WorkspaceGitChanges?) -> CGFloat {
    guard let list, !list.files.isEmpty else { return 94 }
    return 68 + min(CGFloat(list.files.count) * 26, 312) + (list.omitted > 0 ? 22 : 0)
  }

  var body: some View {
    VStack(alignment: .leading, spacing: 8) {
      VStack(alignment: .leading, spacing: 4) {
        HStack {
          Text("工作树改动").font(.system(size: 13, weight: .semibold)).fixedSize()
          Text(verbatim: state.list?.branch ?? state.project.name)
            .font(.system(size: 12)).foregroundStyle(.secondary)
            .lineLimit(1).truncationMode(.middle)
          Spacer(minLength: 0)
          if let list = state.list {
            Text(state.loading ? "刷新中" : list.hasHead ? "相对 HEAD" : "尚无提交 · 相对空树")
              .font(.system(size: 11)).foregroundStyle(.secondary).fixedSize()
          }
        }
        let root = WorkspaceDirectory.display(state.root)
        Text(verbatim: root)
          .font(.system(size: 11))
          .foregroundStyle(.secondary)
          .lineLimit(1)
          .truncationMode(.middle)
          .help(root)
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
        Text(
          state.openError ?? (state.list != nil ? "没有改动" : state.loading ? "正在读取改动…" : "暂时无法读取改动")
        )
        .font(.system(size: 12))
        .foregroundStyle(state.openError == nil ? Theme.neutral.color : Theme.amber.color)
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
    .contextMenu {
      if file.available {
        let canCopy = String(bytes: file.path, encoding: .utf8) != nil
        Button("拷贝工作树相对路径") { state.copyPath(of: file, relative: true) }
          .disabled(!canCopy)
        Button("拷贝完整路径") { state.copyPath(of: file, relative: false) }
          .disabled(!canCopy)
      }
    }
    .help(file.displayPath)
    .accessibilityLabel("\(file.displayPath)，\(file.status.accessibility)")
    .accessibilityValue(file.accessibilityLineCounts)
    .accessibilityAddTraits(selected ? .isSelected : [])
  }
}

@MainActor
final class WorkspaceChangesHostingView: NSHostingView<WorkspaceChangesView> {
  convenience init(state: WorkspaceChangesState) {
    self.init(rootView: WorkspaceChangesView(state: state))
    wantsLayer = true
    refreshBackground()
  }

  override func viewDidChangeEffectiveAppearance() {
    super.viewDidChangeEffectiveAppearance()
    refreshBackground()
  }

  private func refreshBackground() {
    effectiveAppearance.performAsCurrentDrawingAppearance {
      layer?.backgroundColor = Theme.popover.native.cgColor
    }
  }

  override var acceptsFirstResponder: Bool { true }

  override func keyDown(with event: NSEvent) {
    if !rootView.state.handle(event) { super.keyDown(with: event) }
  }
}

@MainActor
final class WorkspaceChangesPopover: NSObject, NSPopoverDelegate, WorkspacePanel {
  let state: WorkspaceChangesState
  private let popover = NSPopover()
  private let hosting: WorkspaceChangesHostingView
  var onDismiss: () -> Void = {}

  init(
    project: WorkspaceSnapshot.Project, owner: WorkspaceWindow,
    session: WorkspaceSnapshot.Session? = nil
  ) {
    state = WorkspaceChangesState(project: project, session: session)
    state.owner = owner
    hosting = WorkspaceChangesHostingView(state: state)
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

  func invalidate(_ message: String) {
    state.invalidate(message)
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
