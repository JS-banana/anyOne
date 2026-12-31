import SwiftUI

struct LaunchOptionsView: View {
  @Bindable var state: LaunchPickerState
  let profile: WorkspaceSnapshot.Profile
  @Environment(\.accessibilityReduceMotion) private var reduceMotion
  @State private var settled = false
  private let tint = DesignTokens.Semantic.action.color

  var body: some View {
    let compact = state.layout.stacked
    let error = state.problem
    VStack(spacing: 0) {
      ScrollViewReader { scroll in
        ScrollView {
          VStack(spacing: 0) {
            if state.modelQuery != nil {
              filter
            } else {
              heading
            }
            if let error, !state.checkingDirectory {
              Label(error, systemImage: "exclamationmark.triangle")
                .font(.system(size: 11.5))
                .foregroundStyle(DesignTokens.Semantic.waiting.color)
                .frame(maxWidth: .infinity, alignment: .leading)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.horizontal, 6).padding(.vertical, 5)
            }
            if state.tools.unavailableReason(for: profile.agentKind) == nil {
              models(compact: compact)
              if state.modelQuery == nil && !state.choices.isEmpty { levels(compact: compact) }
            }
            if profile.launchRisks != 0 {
              Text(LaunchReview.effects(profile.launchRisks, for: profile.agentKind))
                .font(.system(size: 11.5))
                .foregroundStyle(DesignTokens.Semantic.waiting.color)
                .fixedSize(horizontal: false, vertical: true).padding(.top, 8)
            }
          }
          .padding(.horizontal, 10)
          .padding(.top, compact ? 2 : 10)
          .padding(.bottom, compact ? 2 : 5)
        }
        .onChange(of: state.focus, initial: true) { _, focus in
          switch focus {
          case .model(let index): scroll.scrollTo("m\(index)")
          case .level(let index): scroll.scrollTo("e\(index)")
          default: break
          }
        }
        .onChange(of: state.modelIndex) { _, index in
          if state.modelQuery != nil { scroll.scrollTo("m\(index)") }
        }
      }
      Button {
        if state.preview?.id == profile.id { state.launch(profile.id) }
      } label: {
        HStack(spacing: 8) {
          Text("启动 \(state.toolName(profile))").lineLimit(1)
          Image(systemName: "return").font(.system(size: 11, weight: .medium))
        }
        .font(.system(size: 12, weight: .semibold))
        .frame(maxWidth: .infinity, minHeight: 30)
        .contentShape(Rectangle())
      }
      .buttonStyle(LaunchSubmitStyle())
      .overlay { LaunchFocusRing(selected: state.focus == .launch) }
      .focusable(false)
      .disabled(error != nil || state.modelQuery != nil)
      .accessibilityLabel("启动\(profile.spokenName)")
      .accessibilityHint(error ?? state.launchNote)
      .padding(.leading, 16).padding(.trailing, 15)
      .padding(.top, 4)
      .padding(.bottom, compact ? 9 : 14)
    }
    .background(DesignTokens.Surface.launcherTint.color.opacity(0.04))
    .contentShape(Rectangle())
    .onContinuousHover(coordinateSpace: .named("launch")) { phase in
      if case .active(let point) = phase { state.track(.options, at: point) }
    }
    .opacity(!state.animateOptions || reduceMotion || settled ? 1 : 0.08)
    .offset(
      x: !state.animateOptions || reduceMotion || settled || state.layout.stacked ? 0 : -4,
      y: !state.animateOptions || reduceMotion || settled || !state.layout.stacked ? 0 : -4
    )
    .onAppear {
      guard state.animateOptions, !reduceMotion else { return }
      withAnimation(.easeOut(duration: MotionTokens.pickerOptionsDuration)) { settled = true }
    }
  }

  private var heading: some View {
    HStack(spacing: 5) {
      Text("模型").fontWeight(.semibold)
      Button(action: state.beginCustom) {
        Image(systemName: "magnifyingglass").frame(width: 24, height: 24).contentShape(Rectangle())
      }
      .buttonStyle(SidebarRowStyle(radius: 5))
      .focusable(false)
      .overlay { LaunchFocusRing(selected: state.focus == .custom) }
      .help("筛选或输入模型 ID")
      .accessibilityLabel("筛选或输入模型 ID")
      Spacer(minLength: 0)
      if state.modified {
        Button(action: state.reset) {
          Label("复原", systemImage: "arrow.uturn.backward")
            .frame(minHeight: 24).padding(.horizontal, 5).contentShape(Rectangle())
        }
        .buttonStyle(SidebarRowStyle(radius: 5))
        .focusable(false)
        .foregroundStyle(tint)
        .overlay { LaunchFocusRing(selected: state.focus == .reset) }
        .accessibilityLabel("复原本次临时调整")
      } else {
        Text("仅本次")
      }
    }
    .font(.system(size: 11.5))
    .foregroundStyle(DesignTokens.Text.secondary.color)
    .padding(.horizontal, 6)
    .frame(height: state.layout.stacked ? 24 : 26)
    .padding(.bottom, state.layout.stacked ? 1 : 5)
  }

  private var filter: some View {
    HStack(spacing: 4) {
      LaunchFilterField(state: state, kind: .model)
      Button {
        state.cancelEditing()
      } label: {
        Image(systemName: "xmark.circle.fill").frame(width: 22, height: 22)
      }.buttonStyle(.plain).focusable(false).accessibilityLabel("退出模型筛选")
    }
    .padding(.horizontal, 6)
    .frame(height: 26)
    .background(DesignTokens.Surface.field.color, in: RoundedRectangle(cornerRadius: 6))
    .overlay { LaunchFocusRing(selected: true) }
    .padding(.bottom, 5)
  }

  private func models(compact: Bool) -> some View {
    let filtering = state.modelQuery != nil
    let models = filtering ? state.modelResults : state.options
    return LazyVGrid(
      columns: Array(
        repeating: GridItem(.flexible(), spacing: 4), count: compact && !filtering ? 2 : 1),
      spacing: 2
    ) {
      ForEach(Array(models.enumerated()), id: \.element.id) { index, model in
        let matches = model.matches(state.model)
        let highlighted = filtering ? state.modelIndex == index : state.focus == .model(index)
        Button {
          if state.preview?.id == profile.id { state.pick(model) }
        } label: {
          HStack(spacing: 6) {
            Text(verbatim: AgentAppearance.modelName(model.name, agent: profile.agentKind))
              .font(.system(size: compact ? 11.5 : 12.5, weight: matches ? .semibold : .regular))
              .lineLimit(1).truncationMode(.middle)
            Spacer(minLength: 0)
            if matches {
              Image(systemName: "checkmark").font(.system(size: 12, weight: .semibold))
            }
          }
          .foregroundStyle(matches ? tint : DesignTokens.Text.primary.color)
          .padding(.horizontal, compact ? 6 : 10)
          .frame(height: compact ? 25 : models.count > 3 ? 29 : 37)
          .background(
            matches ? DesignTokens.Semantic.action.color.opacity(0.09) : .clear,
            in: RoundedRectangle(cornerRadius: 8)
          )
          .contentShape(Rectangle())
        }
        .buttonStyle(SidebarRowStyle(radius: 8))
        .focusable(false)
        .overlay {
          LaunchFocusRing(selected: highlighted && (filtering || state.keyboardNavigation))
        }
        .accessibilityAddTraits(matches ? .isSelected : [])
        .help(model.id.isEmpty ? "由 CLI 选择" : model.id)
        .id("m\(index)")
      }
    }
  }

  private func levels(compact: Bool) -> some View {
    let levels = state.choices
    let family = state.options.first { $0.matches(state.model) }?.family
    return VStack(spacing: compact ? 2 : 5) {
      HStack {
        Text("思考深度").fontWeight(.semibold)
        Spacer()
        if family == nil {
          Button {
            state.selectLevel("")
          } label: {
            Text("默认")
              .foregroundStyle(
                state.selectedEffort.isEmpty ? tint : DesignTokens.Text.secondary.color
              )
              .padding(.horizontal, 5)
              .frame(minHeight: 22)
              .contentShape(Rectangle())
          }
          .accessibilityLabel("使用 CLI 默认思考深度")
          .accessibilityAddTraits(state.selectedEffort.isEmpty ? .isSelected : [])
          .buttonStyle(SidebarRowStyle(radius: 5)).focusable(false)
          .overlay { LaunchFocusRing(selected: state.focus == .level(-1)) }
        }
      }
      .font(.system(size: 11.5)).foregroundStyle(DesignTokens.Text.secondary.color)
      .frame(height: 22)
      LazyVGrid(
        columns: Array(repeating: GridItem(.flexible(minimum: 32), spacing: 4), count: 3),
        spacing: 4
      ) {
        ForEach(Array(levels.enumerated()), id: \.element) { index, level in
          let checked = state.selectedEffort == level
          Button {
            if state.preview?.id == profile.id { state.selectLevel(level) }
          } label: {
            Text(LaunchPickerState.levelName(level))
              .font(.system(size: 11.5, weight: checked ? .semibold : .medium))
              .lineLimit(1)
              .foregroundStyle(checked ? tint : DesignTokens.Text.secondary.color)
              .frame(maxWidth: .infinity, minHeight: 25)
              .background(
                checked ? tint.opacity(0.13) : DesignTokens.Fill.rowHover.color,
                in: RoundedRectangle(cornerRadius: 6)
              )
              .overlay {
                if checked {
                  RoundedRectangle(cornerRadius: 6).strokeBorder(tint.opacity(0.65), lineWidth: 1)
                }
              }
              .contentShape(Rectangle())
          }
          .buttonStyle(SidebarRowStyle(radius: 6))
          .overlay {
            LaunchFocusRing(selected: state.keyboardNavigation && state.focus == .level(index))
          }
          .focusable(false)
          .accessibilityAddTraits(checked ? .isSelected : [])
          .help(level)
          .id("e\(index)")
        }
      }
    }
    .padding(.horizontal, 6)
    .padding(.top, compact ? 2 : state.options.count > 3 ? 8 : 16)
  }
}

private struct LaunchSubmitStyle: ButtonStyle {
  @Environment(\.isEnabled) private var enabled
  @Environment(\.accessibilityReduceMotion) private var reduceMotion
  @State private var hovered = false
  func makeBody(configuration: Configuration) -> some View {
    let pressed = configuration.isPressed
    return configuration.label
      .foregroundStyle(DesignTokens.Text.onAccent.color)
      .background(DesignTokens.Semantic.action.color, in: RoundedRectangle(cornerRadius: 8))
      .opacity(!enabled ? 0.48 : pressed ? 0.8 : hovered ? 0.92 : 1)
      .scaleEffect(pressed && !reduceMotion ? MotionTokens.buttonPressScale : 1)
      .animation(MotionTokens.animation(.press, reduceMotion: reduceMotion), value: pressed)
      .onHover { hovered = $0 }
  }
}
