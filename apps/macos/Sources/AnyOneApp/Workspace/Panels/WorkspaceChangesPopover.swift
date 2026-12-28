import AppKit
import Observation
import SwiftUI

@discardableResult
@MainActor
func copyWorkspacePath(_ path: String, to board: NSPasteboard = .general) -> Bool {
  board.clearContents()
  guard board.setString(path, forType: .string) else {
    NSSound.beep()
    return false
  }
  return true
}

struct GitLineCounts: View {
  static let addedColor = DesignTokens.Semantic.gitAdded.color
  static let removedColor = DesignTokens.Semantic.gitRemoved.color
  let added: UInt64
  let removed: UInt64

  var body: some View {
    HStack(spacing: 5) {
      if added > 0 { Text(verbatim: "+\(added)").foregroundStyle(Self.addedColor) }
      if removed > 0 { Text(verbatim: "−\(removed)").foregroundStyle(Self.removedColor) }
    }
    .font(.system(size: 11, weight: .medium, design: .monospaced))
    .fixedSize()
  }
}

struct WorkspaceGitSummaryRow: View {
  static let height: CGFloat = DesignTokens.SidebarGeometry.gitRowHeight
  let summary: WorkspaceGitSummary
  let projectRoot: String
  let branch: String?
  let showsShortcut: Bool
  var hasSessionsBelow = true
  let open: () -> Void
  @State private var hovering = false
  @Environment(\.accessibilityReduceMotion) private var reduceMotion

  var body: some View {
    let dirty = summary.isReady && summary.showsChanges
    let scope = summary.scope(in: projectRoot)
    Button(action: open) {
      HStack(spacing: 6) {
        ZStack(alignment: .topTrailing) {
          Image(systemName: "doc.text")
            .font(.system(size: 11, weight: .medium))
            .foregroundStyle(
              dirty ? DesignTokens.Text.primary.color : DesignTokens.Text.tertiary.color)
          if dirty {
            Circle()
              .fill(DesignTokens.Semantic.waiting.color)
              .frame(width: 4.5, height: 4.5)
              .offset(x: 2, y: -1)
          }
        }
        .frame(width: 12)
        .accessibilityHidden(true)

        if let branch {
          HStack(spacing: 4) {
            GitBranchIcon(size: 10)
              .foregroundStyle(DesignTokens.Semantic.gitBranch.color)
            Text(branch)
              .font(.system(size: 11, weight: .medium, design: .monospaced))
              .lineLimit(1)
              .truncationMode(.middle)
          }
          .frame(minWidth: 36, alignment: .leading)
          .layoutPriority(1)
        }
        if let scope, scope != branch {
          Text(verbatim: scope)
            .lineLimit(1)
            .truncationMode(.middle)
            .frame(minWidth: 36, maxWidth: 86, alignment: .leading)
            .layoutPriority(1)
        } else if summary.isReady && branch == nil {
          Text(dirty ? "文件改动" : "文件")
            .foregroundStyle(
              dirty ? DesignTokens.Text.primary.color : DesignTokens.Text.secondary.color
            )
            .fixedSize()
        }

        if !summary.isReady {
          Text(summary.failed ? "读取失败，点按重试" : "正在核对工作树…")
            .lineLimit(1)
          Spacer(minLength: 0)
        } else if summary.showsChanges {
          Spacer(minLength: 2)
          ViewThatFits(in: .horizontal) {
            if summary.added > 0 || summary.removed > 0 {
              let lines = GitLineCounts(added: summary.added, removed: summary.removed)
              HStack(spacing: 6) {
                lines
                fileCount
              }.fixedSize()
              lines
            }
            fileCount
          }
          .layoutPriority(2)
        } else {
          Text("无改动")
            .foregroundStyle(DesignTokens.Text.tertiary.color)
            .fixedSize()
          Spacer(minLength: 0)
        }

        if summary.refreshing && summary.isReady {
          Text("刷新中")
            .font(.system(size: 10.5))
            .foregroundStyle(DesignTokens.Text.tertiary.color)
            .fixedSize()
        } else if showsShortcut {
          ViewThatFits(in: .horizontal) {
            keycapBadge
            Color.clear.frame(width: 0, height: 0)
          }
        }
      }
      .font(.system(size: 11, weight: .medium).monospacedDigit())
      .foregroundStyle(DesignTokens.Text.secondary.color)
      .lineLimit(1)
      .padding(.leading, 8)
      .padding(.trailing, 10)
      .frame(height: Self.height)
      .overlay(alignment: .bottom) {
        if hasSessionsBelow {
          Rectangle()
            .fill(DesignTokens.Stroke.subtle.color)
            .frame(height: 0.5)
            .accessibilityHidden(true)
        }
      }
      .contentShape(Rectangle())
    }
    .buttonStyle(SidebarRowStyle(radius: DesignTokens.Radius.chip, pressScale: 0.994))
    .onHover { hovering = $0 }
    .accessibilityLabel("查看工作树改动")
    .accessibilityValue(
      [scope, summary.branch.map { "分支 \($0)" }, summary.detail].compactMap { $0 }.joined(
        separator: "，")
    )
    .help(
      ([summary.worktree.map(WorkspaceDirectory.display), summary.branch, summary.detail].compactMap
      { $0 }.joined(
        separator: " · "))
        + (showsShortcut ? "（⌘O）" : ""))
  }

  private var fileCount: some View {
    Text(verbatim: "\(summary.changedFiles)")
      .font(.system(size: 10.5, weight: .semibold).monospacedDigit())
      .foregroundStyle(DesignTokens.Text.primary.color)
      .padding(.horizontal, 5)
      .padding(.vertical, 1)
      .background(
        DesignTokens.Fill.chip.color,
        in: RoundedRectangle(cornerRadius: DesignTokens.Radius.micro, style: .continuous)
      )
      .fixedSize()
  }

  private var keycapBadge: some View {
    let shape = RoundedRectangle(cornerRadius: DesignTokens.Radius.micro, style: .continuous)
    return Text("⌘O")
      .font(.system(size: 10.5, weight: .medium, design: .rounded))
      .tracking(0.5)
      .foregroundStyle(
        hovering ? DesignTokens.Text.accent.color : DesignTokens.Text.secondary.color
      )
      .padding(.horizontal, 5)
      .padding(.vertical, 1)
      .background(
        hovering
          ? DesignTokens.Semantic.accent.color.opacity(0.14) : DesignTokens.Fill.chip.color,
        in: shape
      )
      .overlay {
        shape.strokeBorder(
          hovering
            ? DesignTokens.Semantic.accent.color.opacity(0.38)
            : DesignTokens.Stroke.hairline.color,
          lineWidth: 0.5)
      }
      .fixedSize()
      .animation(MotionTokens.animation(.hover, reduceMotion: reduceMotion), value: hovering)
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
  private(set) var copiedNotice: String?
  @ObservationIgnored private var copyTask: Task<Void, Never>?
  @ObservationIgnored weak var owner: WorkspaceWindow?
  @ObservationIgnored var onOpen: (WorkspaceGitChanges.File) -> Void = { _ in }
  @ObservationIgnored var onPreview: ((WorkspaceGitChanges.File) -> Void)?
  @ObservationIgnored var preferredFile: (tree: String, branch: String?, path: [UInt8])?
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
    let firstResult = self.list?.files.isEmpty != false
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
    } else if firstResult, let preferredFile {
      selected =
        list?.worktree?.utf8.elementsEqual(preferredFile.tree.utf8) == true
          && list?.branch == preferredFile.branch
        ? list?.files.first(where: { $0.id == preferredFile.path })?.id : nil
    } else if firstResult {
      selected = list?.files.first(where: selectable)?.id
    } else if list?.files.contains(where: { $0.id == selected && selectable($0) }) != true {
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
    case 49:
      guard onPreview != nil else { return false }
      owner?.holdPopoverKey(event.keyCode)
      if !event.isARepeat, let file = list?.files.first(where: { $0.id == selected }) {
        preview(file)
      }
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

  func preview(_ file: WorkspaceGitChanges.File) {
    guard !opening, let onPreview,
      let current = list?.files.first(where: { $0 == file })
    else { return }
    selected = current.id
    onPreview(current)
  }

  private func selectable(_ file: WorkspaceGitChanges.File) -> Bool {
    file.available || onPreview != nil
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
    guard copyWorkspacePath(relative ? path : prefix + path, to: board) else { return }
    copyTask?.cancel()
    copiedNotice = relative ? "已拷贝相对路径" : "已拷贝完整路径"
    copyTask = Task { @MainActor [weak self] in
      try? await Task.sleep(for: MotionTokens.confirmationDwell)
      guard !Task.isCancelled else { return }
      self?.copiedNotice = nil
    }
  }

  func cancelCopyNotice() {
    copyTask?.cancel()
    copyTask = nil
    copiedNotice = nil
  }

  private func move(_ step: Int) {
    let selectable = list?.files.filter(self.selectable) ?? []
    guard !selectable.isEmpty else { return }
    let index =
      selectable.firstIndex(where: { $0.id == selected }) ?? (step > 0 ? -1 : selectable.count)
    selected = selectable[min(max(index + step, 0), selectable.count - 1)].id
  }
}

struct WorkspaceChangesView: View {
  static let width: CGFloat = 420
  let state: WorkspaceChangesState
  @State private var hovered: WorkspaceGitChanges.File.ID?
  @Environment(\.accessibilityReduceMotion) private var reduceMotion

  static func height(for list: WorkspaceGitChanges?) -> CGFloat {
    guard let list, !list.files.isEmpty else { return 94 }
    return 90 + min(CGFloat(list.files.count) * 26, 312)
  }

  var body: some View {
    VStack(alignment: .leading, spacing: 8) {
      VStack(alignment: .leading, spacing: 4) {
        HStack(spacing: 6) {
          Text("工作树改动")
            .font(.system(size: 13.5, weight: .semibold))
            .foregroundStyle(DesignTokens.Text.primary.color)
            .fixedSize()
          if let branch = state.list?.branch {
            HStack(spacing: 3) {
              GitBranchIcon(size: 10)
                .foregroundStyle(DesignTokens.Semantic.gitBranch.color)
              Text(verbatim: branch)
                .font(.system(size: 11, weight: .medium, design: .monospaced))
                .foregroundStyle(DesignTokens.Text.secondary.color)
            }
            .lineLimit(1).truncationMode(.middle)
          } else {
            Text(verbatim: state.project.name)
              .font(.system(size: 12))
              .foregroundStyle(DesignTokens.Text.secondary.color)
              .lineLimit(1).truncationMode(.middle)
          }
          Spacer(minLength: 4)
          if let notice = state.copiedNotice {
            HStack(spacing: 4) {
              Image(systemName: "checkmark.circle.fill")
                .font(.system(size: 10, weight: .semibold))
                .foregroundStyle(DesignTokens.Semantic.success.color)
              Text(verbatim: notice)
                .font(.system(size: 11, weight: .medium))
                .foregroundStyle(DesignTokens.Text.primary.color)
            }
            .fixedSize()
            .transition(.opacity)
          } else if let list = state.list {
            Text(state.loading ? "刷新中" : list.hasHead ? "相对 HEAD" : "尚无提交 · 相对空树")
              .font(.system(size: 11))
              .foregroundStyle(DesignTokens.Text.tertiary.color)
              .fixedSize()
          }
        }
        .animation(
          MotionTokens.animation(.confirmation, reduceMotion: reduceMotion),
          value: state.copiedNotice)
        let root = WorkspaceDirectory.display(state.root)
        Text(verbatim: root)
          .font(.system(size: 11))
          .foregroundStyle(DesignTokens.Text.secondary.color)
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
        HStack {
          Text("空格 预览    ↩ 外部打开")
          Spacer()
          if list.omitted > 0 { Text("另有 \(list.omitted) 个文件未列出") }
        }
        .font(.system(size: 11))
        .foregroundStyle(DesignTokens.Text.tertiary.color)
      } else {
        Text(
          state.openError ?? (state.list != nil ? "没有改动" : state.loading ? "正在读取改动…" : "暂时无法读取改动")
        )
        .font(.system(size: 12))
        .foregroundStyle(
          state.openError == nil
            ? DesignTokens.Text.secondary.color : DesignTokens.Semantic.waiting.color
        )
        .padding(.vertical, 6)
      }
    }
    .padding(12)
    .frame(width: Self.width, alignment: .leading)
  }

  private func statusColor(_ letter: String) -> Color {
    switch letter {
    case "A": DesignTokens.Semantic.gitAdded.color
    case "D": DesignTokens.Semantic.gitRemoved.color
    case "M": DesignTokens.Semantic.accent.color
    case "R": DesignTokens.Semantic.gitBranch.color
    case "U": DesignTokens.Semantic.waiting.color
    default: DesignTokens.Text.secondary.color
    }
  }

  private func row(_ file: WorkspaceGitChanges.File) -> some View {
    let showEye = hovered == file.id || state.selected == file.id
    return HStack(spacing: 2) {
      fileButton(file)
      Button {
        state.preview(file)
      } label: {
        Image(systemName: "eye")
          .font(.system(size: 11, weight: .medium))
          .foregroundStyle(DesignTokens.Text.secondary.color)
          .frame(width: 24, height: 24)
          .contentShape(Rectangle())
      }
      .buttonStyle(SidebarRowStyle(radius: DesignTokens.Radius.chip))
      .focusable(false)
      .help("预览（空格）")
      .accessibilityLabel("预览 \(file.displayPath)")
      .opacity(showEye ? 1 : 0)
      .animation(MotionTokens.animation(.hover, reduceMotion: reduceMotion), value: showEye)
    }
    .contentShape(Rectangle())
    .onHover { inside in
      if inside { hovered = file.id } else if hovered == file.id { hovered = nil }
    }
  }

  private func fileButton(_ file: WorkspaceGitChanges.File) -> some View {
    let selected = file.id == state.selected
    let shape = RoundedRectangle(cornerRadius: DesignTokens.Radius.compact, style: .continuous)
    return Button {
      if file.available { state.open(file) } else { state.preview(file) }
    } label: {
      HStack(spacing: 8) {
        Text(file.status.letter)
          .font(.system(size: 11, weight: .semibold, design: .monospaced))
          .foregroundStyle(statusColor(file.status.letter))
          .frame(width: 13)
        Text(file.displayPath)
          .foregroundStyle(
            file.available ? DesignTokens.Text.primary.color : DesignTokens.Text.tertiary.color
          )
          .lineLimit(1)
          .truncationMode(.middle)
          .frame(maxWidth: .infinity, alignment: .leading)
        if let placeholder = file.lineCountPlaceholder {
          Text(placeholder).foregroundStyle(
            selected ? DesignTokens.Text.secondary.color : DesignTokens.Text.tertiary.color)
        } else {
          GitLineCounts(added: file.added, removed: file.removed)
        }
      }
      .font(.system(size: 11, design: .monospaced))
      .padding(.leading, 8)
      .padding(.trailing, 6)
      .frame(height: 24)
      .contentShape(Rectangle())
      .background {
        if selected {
          shape
            .fill(DesignTokens.Fill.rowSelected.color)
            .overlay(alignment: .leading) {
              Capsule()
                .fill(DesignTokens.Semantic.accent.color)
                .frame(width: 2.5, height: 14)
                .padding(.leading, 1.5)
            }
        }
      }
    }
    .buttonStyle(SidebarRowStyle(radius: DesignTokens.Radius.compact, pressScale: 0.994))
    .disabled(!file.available && state.onPreview == nil)
    .contextMenu {
      Button("预览") { state.preview(file) }
      if file.available {
        let canCopy = String(bytes: file.path, encoding: .utf8) != nil
        Button("拷贝工作树相对路径") { state.copyPath(of: file, relative: true) }
          .disabled(!canCopy)
        Button("拷贝完整路径") { state.copyPath(of: file, relative: false) }
          .disabled(!canCopy)
      }
    }
    .help(file.displayPath + (file.available ? "\n点按在外部打开，空格预览" : "\n点按预览"))
    .accessibilityAction(named: "预览") { state.preview(file) }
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
      layer?.backgroundColor = DesignTokens.Surface.elevated.native.cgColor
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

  func handle(_ event: NSEvent) -> Bool {
    if event.keyCode == 49 {
      guard let responder = hosting.window?.firstResponder as? NSView,
        responder === hosting || responder.isDescendant(of: hosting)
      else { return false }
    }
    return state.handle(event)
  }

  func popoverDidShow(_ notification: Notification) {
    hosting.window?.makeFirstResponder(hosting)
    MotionTokens.animatePopoverEntry(hosting, edge: .maxX)
  }

  func popoverDidClose(_ notification: Notification) {
    state.cancelCopyNotice()
    onDismiss()
  }

  private func resize() {
    popover.contentSize = NSSize(
      width: WorkspaceChangesView.width, height: WorkspaceChangesView.height(for: state.list))
  }
}
