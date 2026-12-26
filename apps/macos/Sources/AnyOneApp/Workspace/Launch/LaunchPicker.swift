import AppKit
import SwiftUI

struct LaunchPicker: View {
  static let size = NSSize(width: 496, height: 280)
  @Bindable var state: LaunchPickerState
  @Environment(\.colorSchemeContrast) private var systemContrast
  @Environment(\.accessibilityReduceMotion) private var reduceMotion
  @FocusState private var focusedPreset: Int64?
  @Namespace private var effortScope
  private let rowShape = RoundedRectangle(
    cornerRadius: DesignTokens.Radius.control, style: .continuous)

  private var contrast: ColorSchemeContrast { Theme.contrast(systemContrast) }

  private var filteredModels: [LaunchPickerState.Model] {
    let all = state.models
    let query = state.model.trimmingCharacters(in: .whitespacesAndNewlines)
    guard !query.isEmpty, !all.contains(where: { $0.matches(query) }) else { return all }
    let matches = all.filter {
      $0.id.localizedCaseInsensitiveContains(query)
        || $0.name.localizedCaseInsensitiveContains(query)
    }
    return matches.isEmpty ? all : matches
  }

  var body: some View {
    let issue = state.problem
    let unavailable = state.selected.flatMap { state.tools.unavailableReason(for: $0.agentKind) }
    HStack(spacing: 0) {
      presets
        .frame(width: 152)
        .background(DesignTokens.Surface.elevatedSide.color)
      Rectangle()
        .fill(DesignTokens.Stroke.hairline.color)
        .frame(width: 0.5)
        .accessibilityHidden(true)
      VStack(alignment: .leading, spacing: 10) {
        Group {
          if let selected = state.selected {
            if let unavailable, state.isCurrent {
              unavailableTool(selected, reason: unavailable)
            } else if selected.agentKind == "shell" {
              VStack(spacing: 8) {
                Spacer(minLength: 0)
                AgentIcon(agent: "shell", size: 32)
                Text("在此目录打开终端")
                  .font(.system(size: 13.5, weight: .semibold))
                  .foregroundStyle(DesignTokens.Text.primary.color)
                Text("使用默认登录 Shell")
                  .font(.system(size: 11.5))
                  .foregroundStyle(DesignTokens.Text.secondary.color)
                Spacer(minLength: 0)
              }
              .frame(maxWidth: .infinity)
            } else {
              VStack(alignment: .leading, spacing: 8) {
                modelField
                models
                levels
              }
            }
          } else {
            Spacer(minLength: 0)
            Text("还没有启动预设")
              .font(.system(size: 13))
              .foregroundStyle(DesignTokens.Text.secondary.color)
              .frame(maxWidth: .infinity)
            Spacer(minLength: 0)
          }
        }
        .id(state.selected?.id)
        .transition(.opacity)
        .animation(
          MotionTokens.animation(.hover, reduceMotion: reduceMotion), value: state.selected?.id)

        if let issue, unavailable == nil || !state.isCurrent {
          Text(issue)
            .font(.system(size: 11))
            .foregroundStyle(DesignTokens.Semantic.waiting.color)
            .lineLimit(2)
            .fixedSize(horizontal: false, vertical: true)
            .help(issue)
        }
        Rectangle()
          .fill(DesignTokens.Stroke.subtle.color)
          .frame(height: 0.5)
          .accessibilityHidden(true)
        actionRow(blocked: issue != nil)
      }
      .padding(14)
      .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
    .frame(width: Self.size.width, height: Self.size.height)
    .background(DesignTokens.Surface.elevated.color)
    .onExitCommand(perform: state.onCancel)
    .onChange(of: state.presented) { focusedPreset = state.selected?.id }
    .onChange(of: focusedPreset) { _, id in
      if let id { state.select(id) }
    }
  }

  private func unavailableTool(_ profile: WorkspaceSnapshot.Profile, reason: String) -> some View {
    VStack(spacing: 8) {
      Spacer(minLength: 0)
      AgentIcon(agent: profile.agentKind, size: 28).accessibilityHidden(true)
      Text("\(AgentAppearance.name(profile.agentKind)) 暂不可用")
        .font(.system(size: 13.5, weight: .semibold))
        .foregroundStyle(DesignTokens.Text.primary.color)
      Text(reason)
        .font(.system(size: 12))
        .foregroundStyle(DesignTokens.Text.secondary.color)
        .multilineTextAlignment(.center)
      Text(state.tools.phase.text)
        .font(.system(size: 11))
        .foregroundStyle(DesignTokens.Text.tertiary.color)
      if let shell = state.profiles.first(where: { $0.agentKind == "shell" && $0.isDefault }) {
        Button {
          state.select(shell.id)
          focusedPreset = shell.id
        } label: {
          HStack(spacing: 5) {
            ShellActionIcon(size: 11)
            Text("选择普通终端")
          }
          .font(.system(size: 12, weight: .medium))
          .padding(.horizontal, 10)
          .frame(height: 26)
          .background(DesignTokens.Fill.chip.color, in: rowShape)
          .overlay(rowShape.strokeBorder(DesignTokens.Stroke.hairline.color, lineWidth: 0.5))
        }
        .buttonStyle(SidebarRowStyle(radius: DesignTokens.Radius.control, pressScale: 0.985))
        .help("切换到终端预设，确认后再打开")
      } else {
        Text("可在“编辑预设”中添加普通终端。")
          .font(.system(size: 11))
          .foregroundStyle(DesignTokens.Text.secondary.color)
      }
      Spacer(minLength: 0)
    }
    .frame(maxWidth: .infinity)
  }

  private var presets: some View {
    VStack(alignment: .leading, spacing: 8) {
      Text("新建会话")
        .font(.system(size: 12, weight: .semibold))
        .foregroundStyle(DesignTokens.Text.secondary.color)
        .padding(.leading, 8)
        .padding(.top, 4)
      ScrollViewReader { scroll in
        ScrollView {
          VStack(spacing: 2) {
            ForEach(state.profiles) { profile in
              presetRow(profile)
            }
          }
        }
        .onChange(of: state.selected?.id, initial: true) {
          if let id = state.selected?.id { scroll.scrollTo(id) }
        }
      }
      Button(action: state.onEdit) {
        Label("编辑预设…", systemImage: "slider.horizontal.3")
          .font(.system(size: 12, weight: .medium))
          .foregroundStyle(DesignTokens.Text.secondary.color)
          .frame(maxWidth: .infinity, alignment: .leading)
          .frame(height: 28)
          .padding(.horizontal, 8)
          .contentShape(Rectangle())
      }
      .buttonStyle(SidebarRowStyle(radius: DesignTokens.Radius.control, pressScale: 0.99))
    }
    .padding(10)
  }

  private func presetRow(_ profile: WorkspaceSnapshot.Profile) -> some View {
    let selected = profile.id == state.selected?.id
    let availability = state.tools.availability(of: profile.agentKind)
    let issue = state.tools.unavailableReason(for: profile.agentKind)
    let subtitle: String? =
      if let availability, issue != nil {
        availability.rawValue
      } else if profile.displayName != AgentAppearance.name(profile.agentKind) {
        AgentAppearance.name(profile.agentKind)
      } else if let model = profile.model, !model.isEmpty {
        LaunchSuggestions.family(kind: profile.agentKind, model: model)?.name
          ?? model.split(separator: "/").last.map(String.init)
      } else {
        nil
      }

    return Button {
      state.select(profile.id)
      focusedPreset = profile.id
    } label: {
      HStack(spacing: 8) {
        AgentIcon(agent: profile.agentKind, size: 18)
          .opacity(issue == nil ? 1 : 0.6)
        VStack(alignment: .leading, spacing: 1.5) {
          Text(profile.displayName)
            .font(.system(size: 12.5, weight: selected ? .semibold : .medium))
            .foregroundStyle(
              issue == nil ? DesignTokens.Text.primary.color : DesignTokens.Text.secondary.color)
          if let subtitle {
            Text(verbatim: subtitle)
              .font(.system(size: 10.5, weight: .medium))
              .foregroundStyle(
                issue == nil
                  ? DesignTokens.Text.secondary.color : DesignTokens.Semantic.waiting.color
              )
              .truncationMode(.middle)
          }
        }
        .lineLimit(1)
        Spacer(minLength: 0)
        if profile.isDefault && profile.hasAlternatives(in: state.profiles) {
          Image(systemName: "checkmark")
            .font(.system(size: 10, weight: .semibold))
            .foregroundStyle(DesignTokens.Text.tertiary.color)
            .help("该智能体的默认预设")
        }
      }
      .padding(.leading, 9)
      .padding(.trailing, 8)
      .frame(height: 36)
      .contentShape(Rectangle())
      .background {
        if selected {
          rowShape
            .fill(DesignTokens.Fill.rowSelected.color)
            .overlay {
              rowShape.strokeBorder(
                DesignTokens.Stroke.selectedRim.color,
                lineWidth: contrast == .increased ? 1 : 0.5)
            }
            .overlay(alignment: .leading) {
              Capsule()
                .fill(DesignTokens.Semantic.accent.color)
                .frame(width: 2.5, height: 18)
                .padding(.leading, 1.5)
            }
        }
      }
      .overlay {
        if focusedPreset == profile.id {
          rowShape.strokeBorder(DesignTokens.Semantic.accent.color, lineWidth: 1.5)
        }
      }
    }
    .buttonStyle(SidebarRowStyle(radius: DesignTokens.Radius.control, pressScale: 0.992))
    .focusable()
    .focusEffectDisabled()
    .focused($focusedPreset, equals: profile.id)
    .onKeyPress(keys: [.upArrow, .downArrow], phases: [.down, .repeat]) { key in
      state.select(profile.id)
      state.move(key.key == .downArrow ? 1 : -1)
      focusedPreset = state.selected?.id
      return .handled
    }
    .onKeyPress(.return) {
      state.select(profile.id)
      state.start()
      return .handled
    }
    .help(
      [profile.spokenName, issue ?? availability?.rawValue].compactMap { $0 }.joined(
        separator: "\n")
    )
    .accessibilityLabel(profile.spokenName)
    .accessibilityValue(
      [profile.isDefault ? "默认预设" : "预设", issue ?? availability?.rawValue]
        .compactMap { $0 }.joined(separator: "，")
    )
    .accessibilityAddTraits(selected ? .isSelected : [])
  }

  private var modelField: some View {
    HStack(spacing: 8) {
      Text("模型")
        .font(.system(size: 12, weight: .medium))
        .foregroundStyle(DesignTokens.Text.secondary.color)
      TextField("输入或筛选模型 ID", text: $state.model)
        .textFieldStyle(.plain)
        .font(.system(size: 12, design: .monospaced))
        .foregroundStyle(DesignTokens.Text.primary.color)
        .accessibilityLabel("模型 ID")
        .onSubmit { state.start() }
      if !state.model.isEmpty {
        Button {
          state.model = ""
        } label: {
          Image(systemName: "xmark.circle.fill")
            .font(.system(size: 12))
            .foregroundStyle(DesignTokens.Text.secondary.color)
        }
        .buttonStyle(SidebarRowStyle(radius: 6, pressScale: 0.94))
        .accessibilityLabel("使用 CLI 默认模型")
      }
    }
    .padding(.horizontal, 10)
    .frame(height: 30)
    .background(rowShape.fill(DesignTokens.Surface.field.color))
    .overlay(
      rowShape.strokeBorder(
        DesignTokens.Stroke.control.color, lineWidth: contrast == .increased ? 1 : 0.5))
  }

  private var models: some View {
    ScrollViewReader { scroll in
      let choices = filteredModels
      ScrollView {
        VStack(spacing: 1) {
          ForEach(choices) { model in
            let selected = model.matches(state.model)
            Button {
              state.choose(model)
            } label: {
              HStack {
                Text(model.name)
                  .font(.system(size: 12.5, weight: selected ? .semibold : .regular))
                  .lineLimit(1)
                  .truncationMode(.middle)
                Spacer(minLength: 4)
                if selected {
                  Image(systemName: "checkmark")
                    .font(.system(size: 10.5, weight: .semibold))
                }
              }
              .foregroundStyle(
                selected ? DesignTokens.Text.accent.color : DesignTokens.Text.primary.color
              )
              .padding(.horizontal, 9)
              .frame(height: 26)
              .background(
                rowShape.fill(
                  selected ? DesignTokens.Fill.rowSelected.color.opacity(0.8) : .clear)
              )
              .contentShape(Rectangle())
            }
            .buttonStyle(SidebarRowStyle(radius: DesignTokens.Radius.control, pressScale: 0.994))
            .help(model.id.isEmpty ? model.name : model.id)
            .accessibilityAddTraits(selected ? .isSelected : [])
          }
        }
      }
      .onChange(of: state.selected?.id, initial: true) {
        scroll.scrollTo(choices.first { $0.matches(state.model) }?.id ?? "")
      }
    }
  }

  @ViewBuilder
  private var levels: some View {
    let options = state.levels
    if options.count > 5 {
      compactEffortMenu(options)
    } else {
      segmentedEffortBar(options)
    }
  }

  private func compactEffortMenu(_ options: [String]) -> some View {
    let selected = state.selectedEffort
    let pill = RoundedRectangle(cornerRadius: DesignTokens.Radius.control, style: .continuous)
    return HStack(spacing: 8) {
      Text("思考档位")
        .font(.system(size: 11.5, weight: .medium))
        .foregroundStyle(DesignTokens.Text.secondary.color)
      Spacer(minLength: 0)
      HStack(spacing: 6) {
        EffortBars(level: selected, totalOptions: options)
        Menu {
          ForEach(options, id: \.self) { level in
            Button {
              state.setEffort(level)
            } label: {
              if selected == level {
                Label(LaunchSuggestions.effortTitle(level), systemImage: "checkmark")
              } else {
                Text(LaunchSuggestions.effortTitle(level))
              }
            }
          }
        } label: {
          Text(LaunchSuggestions.effortTitle(selected))
            .font(.system(size: 11.5, weight: .semibold))
            .foregroundStyle(DesignTokens.Text.primary.color)
        }
        .menuStyle(.borderlessButton)
        .fixedSize()
        .accessibilityLabel("思考档位")
        .accessibilityValue(selected.isEmpty ? "默认" : selected)
      }
      .padding(.leading, 9)
      .padding(.trailing, 7)
      .frame(height: 26)
      .background(DesignTokens.Surface.field.color, in: pill)
      .overlay(
        pill.strokeBorder(
          DesignTokens.Stroke.hairline.color, lineWidth: contrast == .increased ? 1 : 0.5)
      )
      .help("选择思考档位（仅本次生效）")
    }
    .padding(.top, 2)
  }

  private func segmentedEffortBar(_ options: [String]) -> some View {
    let track = RoundedRectangle(cornerRadius: DesignTokens.Radius.row, style: .continuous)
    let thumb = RoundedRectangle(cornerRadius: DesignTokens.Radius.compact, style: .continuous)
    return HStack(spacing: 8) {
      Text("思考档位")
        .font(.system(size: 11.5, weight: .medium))
        .foregroundStyle(DesignTokens.Text.secondary.color)
        .fixedSize()
      HStack(spacing: 1) {
        ForEach(options, id: \.self) { level in
          let selected = state.selectedEffort == level
          Button {
            withAnimation(MotionTokens.animation(.selection, reduceMotion: reduceMotion)) {
              state.setEffort(level)
            }
          } label: {
            Text(LaunchSuggestions.effortTitle(level))
              .font(.system(size: 11, weight: selected ? .semibold : .medium))
              .lineLimit(1)
              .foregroundStyle(
                selected ? DesignTokens.Text.primary.color : DesignTokens.Text.secondary.color
              )
              .frame(maxWidth: .infinity)
              .frame(height: 22)
              .background {
                if selected {
                  thumb
                    .fill(DesignTokens.Surface.card.color)
                    .overlay(
                      thumb.strokeBorder(DesignTokens.Stroke.hairline.color, lineWidth: 0.5)
                    )
                    .modifier(EffortGeometryModifier(active: !reduceMotion, namespace: effortScope))
                }
              }
              .contentShape(Rectangle())
          }
          .buttonStyle(SidebarRowStyle(radius: DesignTokens.Radius.compact, pressScale: 0.99))
          .help(level.isEmpty ? "使用 CLI 默认思考档位" : level)
          .accessibilityLabel(level.isEmpty ? "默认" : level)
          .accessibilityAddTraits(selected ? .isSelected : [])
        }
      }
      .padding(2)
      .background(track.fill(DesignTokens.Surface.field.color))
      .overlay(track.strokeBorder(DesignTokens.Stroke.hairline.color, lineWidth: 0.5))
    }
    .padding(.top, 2)
  }

  private func actionRow(blocked: Bool) -> some View {
    let path = state.directory.map(WorkspaceDirectory.display)
    return HStack(spacing: 8) {
      VStack(alignment: .leading, spacing: 2.5) {
        HStack(spacing: 6) {
          Label(path ?? "下一步选择工作目录", systemImage: "folder")
            .font(.system(size: 11.5, weight: .medium))
            .foregroundStyle(DesignTokens.Text.primary.color)
            .help(path ?? "确认目录后再添加项目并启动")
            .accessibilityLabel(path ?? "下一步选择工作目录")
          if let checkout = state.verified?.worktree {
            let branch = state.verified?.branch ?? (checkout as NSString).lastPathComponent
            HStack(spacing: 3) {
              GitBranchIcon(size: 10)
                .foregroundStyle(DesignTokens.Semantic.gitBranch.color)
              Text(branch)
            }
            .font(.system(size: 11, design: .monospaced))
            .foregroundStyle(DesignTokens.Text.secondary.color)
            .frame(maxWidth: 88, alignment: .leading)
            .help("\(checkout)\n\(branch)")
            .accessibilityLabel("工作树 \(checkout)，\(branch)")
          }
        }
        .lineLimit(1).truncationMode(.middle)
        if let selected = state.selected, selected.launchRisks != 0 {
          let detail = LaunchReview.effects(selected.launchRisks, for: selected.agentKind)
          Label(detail, systemImage: "exclamationmark.triangle.fill")
            .font(.system(size: 11))
            .foregroundStyle(DesignTokens.Semantic.waiting.color)
            .lineLimit(1).help(detail)
        } else {
          Text(state.fromSubcall ? "仅沿用目录，不带入任务" : "仅本次生效，不改预设")
            .font(.system(size: 11))
            .foregroundStyle(DesignTokens.Text.secondary.color)
        }
      }
      Spacer(minLength: 4)
      Button(action: state.start) {
        HStack(spacing: 6) {
          Text(
            path == nil
              ? "选择目录…" : state.selected?.agentKind == "shell" ? "打开终端" : "启动会话"
          )
          .font(.system(size: 12.5, weight: .semibold))
          Image(systemName: "return")
            .font(.system(size: 10.5, weight: .semibold))
        }
        .padding(.horizontal, 12)
        .frame(height: 30)
        .fixedSize()
      }
      .buttonStyle(ProminentActionStyle(radius: DesignTokens.Radius.control))
      .keyboardShortcut(.defaultAction)
      .disabled(blocked)
    }
    .frame(height: 34)
  }
}

private struct EffortGeometryModifier: ViewModifier {
  let active: Bool
  let namespace: Namespace.ID

  @ViewBuilder
  func body(content: Content) -> some View {
    if active {
      content.matchedGeometryEffect(id: "effortPill", in: namespace)
    } else {
      content
    }
  }
}

/// 4-step tactile signal-bar glyph conveying reasoning effort at a glance.
private struct EffortBars: View {
  let level: String
  let totalOptions: [String]

  private var filledBars: Int {
    let lower = level.lowercased()
    switch lower {
    case "", "none", "off": return 0
    case "minimal", "low": return 1
    case "medium": return 2
    case "high": return 3
    case "xhigh", "max", "ultra": return 4
    default:
      let nonEmpty = totalOptions.filter { !$0.isEmpty }
      guard let index = nonEmpty.firstIndex(of: level), !nonEmpty.isEmpty else { return 2 }
      return max(1, min(4, Int(ceil(Double(index + 1) * 4.0 / Double(nonEmpty.count)))))
    }
  }

  var body: some View {
    let count = filledBars
    HStack(alignment: .bottom, spacing: 1.5) {
      ForEach(0..<4, id: \.self) { index in
        RoundedRectangle(cornerRadius: 0.75, style: .continuous)
          .fill(
            index < count
              ? DesignTokens.Semantic.accent.color
              : DesignTokens.Text.tertiary.color.opacity(0.45)
          )
          .frame(width: 2.2, height: CGFloat(4 + index * 2))
      }
    }
    .frame(height: 11, alignment: .bottom)
    .accessibilityHidden(true)
  }
}

@MainActor
final class LaunchPopover: NSObject, NSPopoverDelegate, WorkspacePanel {
  let state: LaunchPickerState
  private let popover = NSPopover()
  private weak var owner: WorkspaceWindow?
  private var lastEdge: NSRectEdge = .minY
  var onDismiss: () -> Void = {}

  init(_ state: LaunchPickerState, owner: WorkspaceWindow) {
    self.state = state
    self.owner = owner
    super.init()
    state.onCancel = { [weak self] in self?.close() }
    popover.contentViewController = NSHostingController(rootView: LaunchPicker(state: state))
    popover.behavior = .transient
    popover.animates = false
    popover.delegate = self
  }

  func show(at rect: NSRect, in view: NSView, edge: NSRectEdge) {
    lastEdge = edge
    popover.show(relativeTo: rect, of: view, preferredEdge: edge)
  }

  // AppKit forwards keyboard events through the owner window even while the
  // field editor is active. Leave editing, IME and selection to the popover.
  func handle(_ event: NSEvent) -> Bool {
    guard event.keyCode == 53,
      event.modifierFlags.intersection([.command, .control, .option, .shift]).isEmpty,
      (popover.contentViewController?.view.window?.firstResponder as? NSTextView)?.hasMarkedText()
        != true
    else { return false }
    close(trigger: event)
    return true
  }

  func close() { close(trigger: NSApp.currentEvent) }

  func close(trigger event: NSEvent?) {
    state.dismiss()
    // SwiftUI handles Return in the focused preset or model field. Claim the
    // rest of the gesture only when it actually dismisses the picker.
    if let event, event.type == .keyDown, [36, 76, 53].contains(event.keyCode) {
      owner?.holdPopoverKey(event.keyCode)
    }
    popover.close()
  }

  func popoverDidShow(_ notification: Notification) {
    state.presented = true
    if let view = popover.contentViewController?.view {
      MotionTokens.animatePopoverEntry(view, edge: lastEdge)
    }
  }
  func popoverDidClose(_ notification: Notification) {
    state.dismiss()
    onDismiss()
  }
}
