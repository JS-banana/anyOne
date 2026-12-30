import SwiftUI

struct LaunchPicker: View {
  @Bindable var state: LaunchPickerState
  @Environment(\.accessibilityReduceMotion) private var reduceMotion
  @Environment(\.colorSchemeContrast) private var contrast
  @Environment(\.accessibilityReduceTransparency) private var reduceTransparency
  private var layout: LaunchPickerLayout { state.layout }
  private let shape = RoundedRectangle(cornerRadius: 16, style: .continuous)

  var body: some View {
    let size = layout.frame(expanded: state.expanded).size
    let stack =
      layout.stacked ? AnyLayout(VStackLayout(spacing: 0)) : AnyLayout(HStackLayout(spacing: 0))
    stack {
      tools
        .frame(width: layout.primary, height: layout.height)
      if state.expanded, let profile = state.preview {
        LaunchOptionsView(state: state, profile: profile)
          .frame(width: layout.options, height: layout.optionsHeight)
          .overlay(alignment: layout.stacked ? .top : .leading) {
            if layout.stacked {
              divider
            } else {
              Rectangle().fill(DesignTokens.Stroke.hairline.color).frame(width: 1)
            }
          }
          .transition(
            reduceMotion
              ? .identity
              : .opacity.combined(
                with: .offset(x: layout.stacked ? 0 : -4, y: layout.stacked ? -4 : 0)))
      }
    }
    .frame(width: size.width, height: size.height, alignment: .topLeading)
    .foregroundStyle(DesignTokens.Text.primary.color)
    .background {
      DesignTokens.Surface.elevated.color
      if !reduceTransparency && Theme.contrast(contrast) != .increased {
        LinearGradient(
          colors: [DesignTokens.Surface.launcherTint.color.opacity(0.08), .clear],
          startPoint: .topLeading, endPoint: UnitPoint(x: 0.82, y: 0.82))
      }
    }
    .clipShape(shape)
    .overlay {
      shape.strokeBorder(
        Theme.contrast(contrast) == .increased
          ? DesignTokens.Stroke.control.color : DesignTokens.Stroke.hairline.color, lineWidth: 1
      )
      .allowsHitTesting(false)
    }
    .coordinateSpace(name: "launch")
    .contentShape(Rectangle())
    .onContinuousHover(coordinateSpace: .named("launch")) { phase in
      switch phase {
      case .active(let point): state.moved(point)
      case .ended: state.track(.outside, at: state.pointer() ?? .zero)
      }
    }
    .accessibilityElement(children: .contain)
    .accessibilityLabel("新建会话")
  }

  private var divider: some View {
    Rectangle().fill(DesignTokens.Stroke.hairline.color).frame(height: 1)
      .accessibilityHidden(true).allowsHitTesting(false)
  }

  private var tools: some View {
    VStack(spacing: 0) {
      header
      ScrollViewReader { scroll in
        ScrollView {
          let visible = state.visible
          VStack(spacing: 1) {
            ForEach(visible) { profile in
              if state.separatesShell(profile) { divider.padding(.vertical, 4) }
              LaunchToolRow(state: state, profile: profile)
                .id(profile.id)
            }
            if visible.isEmpty {
              Text(state.profiles.isEmpty ? "还没有启动预设" : "没有匹配的预设")
                .foregroundStyle(DesignTokens.Text.secondary.color)
                .font(.system(size: 12))
                .padding(.vertical, 12)
            }
          }
          .padding(.top, 5).padding(.bottom, 7).padding(.horizontal, 8)
        }
        .scrollIndicators(.never)
        .onChange(of: state.selected?.id, initial: true) { _, id in
          if let id { scroll.scrollTo(id) }
        }
        .onChange(of: state.filter) { _, _ in
          if let id = state.visible.first?.id { scroll.scrollTo(id, anchor: .top) }
        }
      }
      footer
    }
  }

  private var header: some View {
    let path = state.directory.map(WorkspaceDirectory.display)
    let project =
      state.targetName ?? state.verified?.worktree.map { ($0 as NSString).lastPathComponent }
      ?? path.map { ($0 as NSString).lastPathComponent } ?? "新建会话"
    return HStack(spacing: 10) {
      Image(systemName: "folder").font(.system(size: 15))
        .foregroundStyle(DesignTokens.Semantic.project.color)
        .frame(width: 21)
      VStack(alignment: .leading, spacing: 3) {
        Text(verbatim: project.isEmpty ? "/" : project)
          .font(.system(size: 14, weight: .semibold))
          .lineLimit(1).truncationMode(.middle)
          .accessibilityAddTraits(.isHeader)
        Button(action: state.openLocations) {
          HStack(spacing: 3) {
            Text(verbatim: path ?? "启动时选择目录")
              .lineLimit(1).truncationMode(.middle)
              .font(.system(size: 11, design: .monospaced))
            if state.onChooseDirectory != nil {
              Image(systemName: "chevron.down").font(.system(size: 9))
            }
          }
          .foregroundStyle(DesignTokens.Text.secondary.color)
          .frame(maxWidth: .infinity, alignment: .leading)
          .frame(height: 20)
          .contentShape(Rectangle())
        }
        .buttonStyle(SidebarRowStyle(radius: 4))
        .focusable(false)
        .disabled(state.onChooseDirectory == nil)
        .accessibilityLabel("本次启动目录")
        .accessibilityValue(path ?? "尚未选择")
        .background(WorkspaceControlAnchor { state.locationAnchor = $0 }.allowsHitTesting(false))
        .overlay { LaunchFocusRing(selected: state.focus == .directory) }
        .help(
          [path, state.verified?.branch, state.launchNote].compactMap { $0 }.joined(separator: "\n")
        )
      }
      Button(action: state.onCancel) {
        Image(systemName: "xmark").font(.system(size: 12)).frame(width: 26, height: 26)
          .foregroundStyle(DesignTokens.Text.secondary.color)
          .contentShape(Rectangle())
      }
      .buttonStyle(SidebarRowStyle(radius: 7))
      .focusable(false)
      .accessibilityLabel("取消新建会话")
      .help("取消新建会话（Esc）")
    }
    .padding(.leading, 18).padding(.trailing, 10)
    .frame(height: LaunchPickerLayout.head)
    .onHover { if $0 { state.track(.gap, at: state.pointer() ?? .zero) } }
    .overlay(alignment: .bottom) { divider.padding(.horizontal, 15) }
  }

  private var footer: some View {
    let warning = state.directoryError ?? state.issue ?? (!state.isCurrent ? "预设或目录已变更，请重新打开" : nil)
    return HStack(spacing: 5) {
      if state.filtering {
        LaunchFilterField(state: state, kind: .tool)
      } else if let warning {
        Text(warning).lineLimit(1).foregroundStyle(DesignTokens.Semantic.waiting.color).help(
          warning
        )
        .accessibilityLabel(warning)
      } else {
        Text(
          state.checkingDirectory ? "正在核对工作目录…" : state.fromSubcall ? "仅沿用目录，不带入任务" : "↑ ↓ 选择　↩ 启动"
        )
        .lineLimit(1)
      }
      Spacer(minLength: 0)
      Button(action: state.onEdit) {
        Label("预设", systemImage: "gearshape").labelStyle(.titleAndIcon)
          .frame(minWidth: 55, minHeight: 25).contentShape(Rectangle())
      }
      .focusable(false)
      .buttonStyle(SidebarRowStyle(radius: 6))
      .overlay { LaunchFocusRing(selected: state.focus == .presets) }
      .accessibilityLabel("编辑启动预设")
    }
    .font(.system(size: 11.5))
    .foregroundStyle(DesignTokens.Text.secondary.color)
    .padding(.leading, 16).padding(.trailing, 9)
    .frame(height: LaunchPickerLayout.foot)
    .onHover { if $0 { state.track(.gap, at: state.pointer() ?? .zero) } }
    .overlay(alignment: .top) { divider }
  }
}

struct LaunchFocusRing: View {
  let selected: Bool
  var body: some View {
    if selected {
      RoundedRectangle(cornerRadius: 7, style: .continuous)
        .strokeBorder(DesignTokens.Semantic.action.color, lineWidth: 2)
        .allowsHitTesting(false).accessibilityHidden(true)
    }
  }
}

private struct LaunchToolRow: View {
  @Bindable var state: LaunchPickerState
  let profile: WorkspaceSnapshot.Profile
  var body: some View {
    let shell = profile.agentKind == "shell"
    let selected = state.active?.id == profile.id
    let draft = state.draft(for: profile)
    let missing = state.tools.unavailableReason(for: profile.agentKind)
    let title = state.toolName(profile)
    let description = state.summary(for: profile)
    let risk =
      profile.launchRisks == 0
      ? nil : LaunchReview.effects(profile.launchRisks, for: profile.agentKind)
    let tile = RoundedRectangle(cornerRadius: 9, style: .continuous)
    let help = [profile.spokenName, draft.model, draft.effort, risk, missing, state.launchNote]
      .compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: "\n")
    return HStack(spacing: 0) {
      Button {
        state.launch(profile.id)
      } label: {
        HStack(spacing: 9) {
          AgentIcon(agent: profile.agentKind, size: 24)
          Text(verbatim: title).font(.system(size: 13.5, weight: .semibold))
            .lineLimit(1).truncationMode(.tail)
          if let risk {
            Image(systemName: "exclamationmark.triangle.fill")
              .font(.system(size: 11)).foregroundStyle(DesignTokens.Semantic.waiting.color)
              .help(risk)
          }
          Spacer(minLength: 0)
          if shell {
            Text("Shell").font(.system(size: 11.5, design: .monospaced))
              .foregroundStyle(DesignTokens.Text.secondary.color).padding(.trailing, 14)
          }
        }
        .padding(.leading, 9)
        .frame(maxWidth: .infinity, minHeight: LaunchPickerLayout.row)
        .contentShape(Rectangle())
      }
      .buttonStyle(SidebarRowStyle(radius: 8))
      .focusable(false)
      .accessibilityLabel("启动\(profile.spokenName)")
      .accessibilityValue(help)
      .accessibilityAddTraits(selected ? .isSelected : [])
      .help(help)
      if !shell {
        Button {
          state.expand(profile.id, keyboard: false)
        } label: {
          HStack(spacing: 3) {
            Text(
              verbatim: missing == nil
                ? description : state.tools.availability(of: profile.agentKind)?.rawValue ?? "不可用"
            )
            .lineLimit(1).truncationMode(.middle)
            Image(systemName: "chevron.right").font(.system(size: 9))
          }
          .font(.system(size: 11.5))
          .foregroundStyle(
            missing != nil
              ? DesignTokens.Semantic.waiting.color
              : selected
                ? DesignTokens.Text.selectedDetail.color : DesignTokens.Text.secondary.color
          )
          .padding(.horizontal, 8)
          .frame(
            maxWidth: state.layout.primary
              * (draft != LaunchPickerState.Draft(profile) ? 0.54 : 0.48),
            minHeight: LaunchPickerLayout.row,
            alignment: .trailing
          )
          .contentShape(Rectangle())
        }
        .layoutPriority(draft != LaunchPickerState.Draft(profile) ? 1 : 0)
        .buttonStyle(SidebarRowStyle(radius: 8))
        .focusable(false)
        .accessibilityLabel("调整\(profile.spokenName)的模型和思考深度")
        .accessibilityValue(description)
        .help(help)
      }
    }
    .frame(height: LaunchPickerLayout.row)
    .foregroundStyle(selected ? DesignTokens.Text.selected.color : DesignTokens.Text.primary.color)
    .background {
      if selected {
        tile.fill(DesignTokens.Fill.currentSession.color)
          .strokeBorder(DesignTokens.Semantic.action.color.opacity(0.42), lineWidth: 1)
      }
    }
    .overlay {
      LaunchFocusRing(
        selected: state.keyboardNavigation && state.focus == .tools
          && state.selected?.id == profile.id)
    }
    .background {
      WorkspaceControlAnchor { view in
        state.rowAnchors.setObject(view, forKey: NSNumber(value: profile.id))
      }.allowsHitTesting(false)
    }
  }
}
