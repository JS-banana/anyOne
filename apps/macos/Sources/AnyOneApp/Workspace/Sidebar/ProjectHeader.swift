import SwiftUI

/// The name, checkout and launch action have independent targets. Reserving
/// the menu slot keeps both the title and the plus still during tracking.
struct ProjectHeader<MenuContent: View>: View {
  private enum Target { case name, branch, more, launch }
  let group: WorkspaceSidebarContent.Group
  let active: Bool
  let narrow: Bool
  let launching: Bool
  let copiedRoot: Bool
  let canManage: Bool
  let contrast: ColorSchemeContrast
  let pointDetail: String?
  let toggle: () -> Void
  let changes: () -> Void
  let newSession: () -> Void
  let registerLaunch: (NSView) -> Void
  @ViewBuilder let menu: () -> MenuContent

  @State private var hovering = false
  @FocusState private var focused: Target?
  @Environment(\.accessibilityReduceMotion) private var reduceMotion

  private var tint: Color { SidebarAppearance.folderColor(group.id) }
  private var root: String { WorkspaceDirectory.display(group.root) }
  private var branch: String? { group.git.isReady ? group.git.branch : nil }
  private var reveal: Bool { hovering || focused != nil || launching || contrast == .increased }

  var body: some View {
    HStack(spacing: 4) {
      name
        .layoutPriority(1)
      if group.git.isReady {
        checkout
      }
      Spacer(minLength: 0)
      Menu {
        menu()
      } label: {
        Image(systemName: "ellipsis")
          .font(.system(size: 13, weight: .medium))
          .foregroundStyle(DesignTokens.Text.secondary.color)
          .frame(width: 24, height: 25)
          .contentShape(Rectangle())
      }
      .menuStyle(.borderlessButton)
      .menuIndicator(.hidden)
      .frame(width: 24, height: 25)
      .focused($focused, equals: .more)
      .opacity(reveal ? 1 : 0)
      .allowsHitTesting(reveal)
      .animation(MotionTokens.animation(.hover, reduceMotion: reduceMotion), value: reveal)
      .accessibilityLabel("管理项目 \(group.name)")
      .help("管理项目 \(group.name)")

      Button(action: newSession) {
        Image(systemName: "plus")
          .font(.system(size: 14, weight: .medium))
          .frame(
            width: DesignTokens.SidebarGeometry.plusSize,
            height: DesignTokens.SidebarGeometry.plusSize
          )
          .contentShape(Rectangle())
      }
      .buttonStyle(
        ProjectLaunchStyle(
          current: active, open: launching, focused: focused == .launch,
          highContrast: contrast == .increased)
      )
      .focusable(interactions: .activate)
      .focused($focused, equals: .launch)
      .accessibilityLabel("在\(group.name)新建会话")
      .background(WorkspaceControlAnchor(register: registerLaunch).allowsHitTesting(false))
      .accessibilityValue(launching ? "已展开" : "")
      .accessibilityHint("按住 ⌥ 选择工作目录")
      .help("在\(group.name)新建会话（按住 ⌥ 选择工作目录）")
    }
    .padding(.leading, 11)
    .padding(.trailing, DesignTokens.SidebarGeometry.plusTrailing)
    .frame(height: SidebarAppearance.projectHeader)
    .background {
      if active {
        DesignTokens.Surface.cardHeaderActive.color
        tint.opacity(0.07)
      } else if !group.collapsed {
        DesignTokens.Surface.cardHeader.color
      }
    }
    .overlay(alignment: .leading) {
      if active {
        Capsule().fill(tint).frame(width: 2.5, height: 20).padding(.leading, 3).allowsHitTesting(
          false)
      }
    }
    .contentShape(Rectangle())
    .onHover { hovering = $0 }
    .contextMenu { menu() }
    .disabled(!canManage)
  }

  private var name: some View {
    Button(action: toggle) {
      HStack(spacing: 6) {
        Image(systemName: "chevron.right")
          .font(.system(size: 9, weight: .semibold))
          .rotationEffect(.degrees(group.collapsed ? 0 : 90))
          .animation(
            MotionTokens.animation(.disclosure, reduceMotion: reduceMotion), value: group.collapsed
          )
          .frame(width: 11)
          .foregroundStyle(DesignTokens.Text.tertiary.color)
        if !narrow || copiedRoot || branch == nil {
          Image(systemName: copiedRoot ? "checkmark.circle.fill" : "folder")
            .font(.system(size: 13, weight: .medium))
            .foregroundStyle(copiedRoot ? DesignTokens.Semantic.success.color : tint)
            .frame(width: 16)
        }
        Text(group.name)
          .font(.system(size: 14, weight: active ? .semibold : .medium))
          .foregroundStyle(DesignTokens.Text.primary.color)
          .lineLimit(1)
          .truncationMode(.middle)
      }
      .frame(height: 30)
      .contentShape(Rectangle())
    }
    .buttonStyle(SidebarRowStyle(radius: DesignTokens.Radius.compact))
    .focused($focused, equals: .name)
    .accessibilityLabel(group.name)
    .accessibilityValue(
      [
        group.collapsed ? "已折叠" : "已展开", group.git.scope(in: group.root),
        branch.map { "分支 \($0)" }, pointDetail, copiedRoot ? "已拷贝项目根路径" : root,
      ].compactMap { $0 }.joined(separator: "，")
    )
    .help(
      copiedRoot
        ? "已拷贝项目根路径" : [group.name, branch, root].compactMap { $0 }.joined(separator: "\n"))
  }

  private var checkout: some View {
    let summary = group.git
    let label = [
      branch, summary.scope(in: group.root), summary.accessibilityValue,
      summary.worktree.map(WorkspaceDirectory.display),
    ].compactMap { $0 }.joined(separator: " · ")
    return Button(action: changes) {
      HStack(spacing: 3) {
        if !narrow && !summary.showsChanges || branch == nil { GitBranchIcon(size: 10) }
        if let branch {
          Text(branch).lineLimit(1).truncationMode(.middle)
        }
        if summary.showsChanges {
          Text("\(summary.changedFiles)").foregroundStyle(DesignTokens.Text.primary.color)
            .padding(.leading, 4)
            .overlay(alignment: .leading) {
              Rectangle().fill(DesignTokens.Stroke.control.color).frame(width: 0.5, height: 11)
            }
            .fixedSize()
        }
      }
      .font(.system(size: 11, weight: .regular, design: .monospaced))
      .foregroundStyle(DesignTokens.Semantic.branch.color)
      .padding(.horizontal, 5)
      .frame(height: 20)
      .background(
        DesignTokens.Semantic.branch.color.opacity(0.08), in: RoundedRectangle(cornerRadius: 5)
      )
      .frame(minWidth: 30, minHeight: 26)
      .contentShape(Rectangle())
    }
    .buttonStyle(SidebarRowStyle(radius: DesignTokens.Radius.chip))
    .focused($focused, equals: .branch)
    .accessibilityLabel("查看\(group.name)的改动")
    .accessibilityValue(label)
    .help(label)
  }
}

private struct ProjectLaunchStyle: ButtonStyle {
  let current: Bool
  let open: Bool
  let focused: Bool
  let highContrast: Bool
  @Environment(\.accessibilityReduceMotion) private var reduceMotion
  @Environment(\.isEnabled) private var enabled
  @State private var hovering = false

  func makeBody(configuration: Configuration) -> some View {
    let pressed = enabled && configuration.isPressed
    let highlighted = enabled && (hovering || focused || pressed)
    let action = DesignTokens.Semantic.action.color
    let shape = RoundedRectangle(cornerRadius: 8, style: .continuous)
    return configuration.label
      .foregroundStyle(open ? DesignTokens.Text.onAccent.color : action)
      .rotationEffect(.degrees(open ? 45 : 0))
      .background {
        shape.fill(action.opacity(open ? 1 : highlighted ? 0.24 : current ? 0.16 : 0.07))
        shape.strokeBorder(
          action.opacity(highContrast || focused ? 1 : highlighted ? 0.75 : current ? 0.44 : 0.23),
          lineWidth: focused ? 2 : 1)
      }
      .opacity(enabled ? 1 : 0.45)
      .scaleEffect(pressed && !reduceMotion ? 0.95 : 1)
      .animation(MotionTokens.animation(.hover, reduceMotion: reduceMotion), value: highlighted)
      .animation(MotionTokens.animation(.press, reduceMotion: reduceMotion), value: pressed)
      .animation(
        reduceMotion ? nil : MotionTokens.animation(.selection, reduceMotion: false), value: open
      )
      .onHover { hovering = $0 }
  }
}
