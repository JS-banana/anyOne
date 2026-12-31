import SwiftUI

/// The name, checkout and launch action have independent targets. Reserving
/// the menu slot keeps both the title and the plus still during tracking.
struct ProjectHeader<MenuContent: View>: View {
  private enum Target { case name, branch, more }
  let group: WorkspaceSidebarContent.Group
  let active: Bool
  let narrow: Bool
  @FocusState.Binding var launchFocus: Int64?
  let launching: Bool
  let copiedRoot: Bool
  let canManage: Bool
  let contrast: ColorSchemeContrast
  let pointDetail: String?
  let toggle: () -> Void
  let changes: () -> Void
  let newSession: () -> Void
  let registerLaunch: (NSView) -> Void
  let move: (Int) -> Void
  let returnToSessions: () -> Void
  @ViewBuilder let menu: () -> MenuContent

  @State private var hovering = false
  @FocusState private var focused: Target?
  @Environment(\.accessibilityReduceMotion) private var reduceMotion

  private var tint: Color { SidebarAppearance.folderColor(group.id) }
  private var root: String { WorkspaceDirectory.display(group.root) }
  private var branch: String? { group.git.isReady ? group.git.branch : nil }
  private var other: Bool { group.sessions.isEmpty }
  private var launchFocused: Bool { launchFocus == group.id }
  private var reveal: Bool {
    hovering || focused != nil || launchFocused || launching || contrast == .increased
  }

  var body: some View {
    HStack(spacing: narrow ? 2 : 4) {
      name
        .layoutPriority(1)
      if let hint = group.parentHint {
        Text(verbatim: hint)
          .lineLimit(1).truncationMode(.middle)
          .font(.system(size: 11))
          .foregroundStyle(DesignTokens.Text.secondary.color)
          .help(root)
          .layoutPriority(0.5)
      }
      if group.git.isReady {
        checkout
      } else if group.git.failed || group.git.refreshing {
        Button(action: changes) {
          Image(
            systemName: group.git.failed
              ? "exclamationmark.triangle" : "arrow.triangle.2.circlepath"
          )
          .font(.system(size: 11)).frame(width: 24, height: 26)
          .foregroundStyle(
            group.git.failed
              ? DesignTokens.Semantic.warning.color : DesignTokens.Text.secondary.color
          )
          .contentShape(Rectangle())
        }
        .buttonStyle(SidebarRowStyle(radius: DesignTokens.Radius.compact))
        .accessibilityLabel(group.git.failed ? "读取改动失败，重新检查" : "正在核对工作树")
        .help(group.git.failed ? "读取失败，点按重试" : "正在核对工作树…")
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
          .rotationEffect(.degrees(launching ? 45 : 0))
          .animation(
            reduceMotion ? nil : MotionTokens.animation(.selection, reduceMotion: false),
            value: launching
          )
          .frame(
            width: DesignTokens.SidebarGeometry.plusSize,
            height: DesignTokens.SidebarGeometry.plusSize
          )
          .contentShape(Rectangle())
      }
      .buttonStyle(
        ProjectLaunchStyle(
          current: active, open: launching, focused: launchFocused, other: other,
          highContrast: contrast == .increased)
      )
      .focusable(interactions: [.activate, .edit])
      .focusEffectDisabled()
      .focused($launchFocus, equals: group.id)
      .onKeyPress(.return) {
        newSession()
        return .handled
      }
      .onKeyPress(keys: [.upArrow, .downArrow], phases: [.down, .repeat]) { key in
        move(key.key == .upArrow ? -1 : 1)
        return .handled
      }
      .onKeyPress(.rightArrow) {
        guard !other else { return .ignored }
        returnToSessions()
        return .handled
      }
      .accessibilityLabel("在\(group.name)新建会话")
      .background(WorkspaceControlAnchor(register: registerLaunch).allowsHitTesting(false))
      .accessibilityValue(launching ? "已展开" : "")
      .accessibilityHint("按住 ⌥ 选择工作目录")
      .help("在\(group.name)新建会话（按住 ⌥ 选择工作目录）")
    }
    .padding(.leading, other ? 12 : narrow ? 7 : 11)
    .padding(.trailing, DesignTokens.SidebarGeometry.plusTrailing)
    .frame(height: other ? 36 : SidebarAppearance.projectHeader)
    .background {
      if other {
        if hovering || launching || launchFocused {
          RoundedRectangle(cornerRadius: 8).fill(DesignTokens.Fill.rowHover.color)
        }
      } else if active {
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
    Button(action: other ? newSession : toggle) {
      HStack(spacing: other ? 9 : narrow ? 5 : 6) {
        if !other {
          Image(systemName: "chevron.right")
            .font(.system(size: 9, weight: .semibold))
            .rotationEffect(.degrees(group.collapsed ? 0 : 90))
            .animation(
              MotionTokens.animation(.disclosure, reduceMotion: reduceMotion),
              value: group.collapsed
            )
            .frame(width: 11)
            .foregroundStyle(DesignTokens.Text.tertiary.color)
        }
        if other || !narrow || copiedRoot || branch == nil {
          Image(systemName: copiedRoot ? "checkmark.circle.fill" : "folder")
            .font(.system(size: 13, weight: .medium))
            .foregroundStyle(
              copiedRoot
                ? DesignTokens.Semantic.success.color
                : other ? DesignTokens.Text.tertiary.color : tint
            )
            .frame(width: 16)
        }
        Text(group.name)
          .font(
            .system(
              size: other ? 13 : narrow ? 13.5 : 14,
              weight: other ? .regular : active ? .semibold : .medium)
          )
          .foregroundStyle(
            other ? DesignTokens.Text.secondary.color : DesignTokens.Text.primary.color
          )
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
        other ? "没有会话，点按新建" : group.collapsed ? "已折叠" : "已展开", group.git.scope(in: group.root),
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
        if !other && !group.collapsed && !narrow && !summary.showsChanges || branch == nil {
          GitBranchIcon(size: 10)
        }
        if let branch {
          Text(branch).lineLimit(1).truncationMode(narrow ? .tail : .middle)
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
      .padding(.horizontal, narrow ? 3 : 5)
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
  let other: Bool
  let highContrast: Bool
  @Environment(\.accessibilityReduceMotion) private var reduceMotion
  @Environment(\.isEnabled) private var enabled
  @State private var hovering = false

  func makeBody(configuration: Configuration) -> some View {
    let pressed = enabled && configuration.isPressed
    let highlighted = enabled && (hovering || focused || pressed)
    let action = DesignTokens.Semantic.action.color
    let emphasized = open || highlighted
    let shape = RoundedRectangle(cornerRadius: 8, style: .continuous)
    return configuration.label
      .foregroundStyle(
        emphasized
          ? DesignTokens.Text.onAccent.color
          : other ? DesignTokens.Text.secondary.color : action
      )
      .background {
        if emphasized {
          shape.fill(action)
        } else if current && !highContrast {
          shape.fill(
            LinearGradient(
              colors: [action.opacity(0.27), action.opacity(0.12)],
              startPoint: .topLeading, endPoint: .bottomTrailing))
        } else {
          shape.fill(action.opacity(current ? 0.16 : other ? 0 : 0.07))
        }
        shape.strokeBorder(
          action.opacity(
            highContrast || emphasized ? 1 : current ? 0.46 : other ? 0 : 0.23),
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
