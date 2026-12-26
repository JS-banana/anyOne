import AppKit
import SwiftUI

struct LaunchPicker: View {
  @Bindable var state: LaunchPickerState
  @Environment(\.accessibilityReduceMotion) private var reduceMotion
  @FocusState private var focusedPreset: Int64?
  private let tint = Theme.link.color
  private let selection = RoundedRectangle(cornerRadius: 8, style: .continuous)

  var body: some View {
    let issue = state.problem
    let unavailable = state.selected.flatMap { state.tools.unavailableReason(for: $0.agentKind) }
    HStack(spacing: 0) {
      presets
        .frame(width: 174)
        .background(Theme.pickerSide.color)
      Divider()
      VStack(alignment: .leading, spacing: 10) {
        if let selected = state.selected {
          if let unavailable, state.isCurrent {
            unavailableTool(selected, reason: unavailable)
          } else if selected.agentKind == "shell" {
            Spacer()
            AgentIcon(agent: "shell", size: 34).frame(maxWidth: .infinity)
            Text("在此目录打开终端")
              .font(.headline)
              .frame(maxWidth: .infinity)
            Spacer()
          } else {
            modelField
            models
            levels
          }
        } else {
          Spacer()
          Text("还没有启动预设").frame(maxWidth: .infinity)
          Spacer()
        }
        if let issue, unavailable == nil || !state.isCurrent {
          Text(issue)
            .font(.system(size: 11))
            .foregroundStyle(Theme.amber.color)
            .lineLimit(2)
            .fixedSize(horizontal: false, vertical: true)
            .help(issue)
        }
        Divider()
        actionRow(blocked: issue != nil)
      }
      .padding(16)
      .frame(maxWidth: .infinity, maxHeight: .infinity)
      .animation(reduceMotion ? nil : .easeOut(duration: 0.15), value: state.selected?.id)
    }
    .frame(width: 576, height: 332)
    .background(Theme.pickerBody.color)
    .onExitCommand(perform: state.onCancel)
    .onChange(of: state.presented) { focusedPreset = state.selected?.id }
    .onChange(of: focusedPreset) { _, id in
      if let id { state.select(id) }
    }
  }

  private func unavailableTool(_ profile: WorkspaceSnapshot.Profile, reason: String) -> some View {
    VStack(spacing: 10) {
      Spacer()
      AgentIcon(agent: profile.agentKind, size: 30).accessibilityHidden(true)
      Text("\(AgentAppearance.name(profile.agentKind)) 暂不可用").font(.headline)
      Text(reason).font(.system(size: 12)).multilineTextAlignment(.center)
      Text(state.tools.phase.text)
        .font(.system(size: 11)).foregroundStyle(Theme.neutral.color)
      if let shell = state.profiles.first(where: { $0.agentKind == "shell" && $0.isDefault }) {
        Button {
          state.select(shell.id)
          focusedPreset = shell.id
        } label: {
          Label("选择普通终端", systemImage: "terminal")
        }
        .help("切换到终端预设，确认后再打开")
      } else {
        Text("可在“编辑预设”中添加普通终端。")
          .font(.system(size: 11)).foregroundStyle(Theme.neutral.color)
      }
      Spacer()
    }
    .frame(maxWidth: .infinity)
  }

  private var presets: some View {
    VStack(alignment: .leading, spacing: 10) {
      Text("新建会话")
        .font(.system(size: 13, weight: .semibold))
        .padding(.leading, 8)
        .padding(.top, 7)
      ScrollViewReader { scroll in
        ScrollView {
          VStack(spacing: 3) {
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
          .foregroundStyle(.secondary)
          .frame(maxWidth: .infinity, alignment: .leading)
          .frame(height: 30)
          .padding(.horizontal, 9)
          .contentShape(Rectangle())
      }
      .buttonStyle(SidebarRowStyle(radius: 7))
    }
    .padding(10)
  }

  private func presetRow(_ profile: WorkspaceSnapshot.Profile) -> some View {
    let selected = profile.id == state.selected?.id
    let availability = state.tools.availability(of: profile.agentKind)
    let issue = state.tools.unavailableReason(for: profile.agentKind)
    return Button {
      state.select(profile.id)
      focusedPreset = profile.id
    } label: {
      HStack(spacing: 9) {
        AgentIcon(agent: profile.agentKind, size: 18)
        VStack(alignment: .leading, spacing: 2) {
          Text(profile.displayName)
            .font(.system(size: 13, weight: selected ? .semibold : .regular))
          if let availability {
            let name = AgentAppearance.name(profile.agentKind)
            Text(
              profile.displayName == name
                ? availability.rawValue : "\(name) · \(availability.rawValue)"
            )
            .font(.system(size: 11, weight: .medium))
            .foregroundStyle(
              issue == nil ? selected ? tint : Theme.neutral.color : Theme.amber.color)
          }
        }
        .lineLimit(1)
        Spacer(minLength: 0)
        if profile.isDefault && profile.hasAlternatives(in: state.profiles) {
          Image(systemName: "checkmark").font(.caption).foregroundStyle(.secondary)
            .help("该智能体的默认预设")
        }
      }
      .padding(.horizontal, 9)
      .frame(height: 40)
      .contentShape(Rectangle())
      .background(selection.fill(selected ? Theme.rowSelection.color : .clear))
      .overlay(alignment: .leading) {
        if selected { Capsule().fill(tint).frame(width: 2.5, height: 20) }
      }
      .overlay {
        if focusedPreset == profile.id {
          selection.strokeBorder(tint.opacity(0.65), lineWidth: 1.5)
        }
      }
    }
    .buttonStyle(SidebarRowStyle(radius: 8))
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
    HStack(spacing: 9) {
      Text("模型").fontWeight(.medium)
      TextField("输入模型 ID 或从下方选择", text: $state.model)
        .textFieldStyle(.plain)
        .font(.system(size: 12, design: .monospaced))
        .accessibilityLabel("模型 ID")
        .onSubmit { state.start() }
      if !state.model.isEmpty {
        Button {
          state.model = ""
        } label: {
          Image(systemName: "xmark.circle.fill").foregroundStyle(.secondary)
        }
        .buttonStyle(.plain)
        .accessibilityLabel("使用 CLI 默认模型")
      }
    }
    .padding(.horizontal, 10)
    .frame(height: 34)
    .background(selection.fill(.primary.opacity(0.055)))
    .overlay(selection.strokeBorder(.primary.opacity(0.09)))
  }

  private var models: some View {
    ScrollViewReader { scroll in
      let choices = state.models
      ScrollView {
        VStack(spacing: 1) {
          ForEach(choices) { model in
            let selected = model.matches(state.model)
            Button {
              state.choose(model)
            } label: {
              HStack {
                Text(model.name)
                  .lineLimit(1)
                  .truncationMode(.middle)
                Spacer(minLength: 3)
                if selected {
                  Image(systemName: "checkmark").font(.system(size: 11, weight: .semibold))
                }
              }
              .foregroundStyle(selected ? tint : .primary)
              .padding(.horizontal, 10)
              .frame(height: 26)
              .background(selection.fill(tint.opacity(selected ? 0.1 : 0)))
              .contentShape(Rectangle())
            }
            .buttonStyle(SidebarRowStyle(radius: 7))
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

  private var levels: some View {
    VStack(alignment: .leading, spacing: 6) {
      Text("思考档位")
        .font(.system(size: 11, weight: .medium))
        .foregroundStyle(.secondary)
      HStack(spacing: 1) {
        ForEach(state.levels, id: \.self) { level in
          let selected = state.selectedEffort == level
          Button {
            state.setEffort(level)
          } label: {
            Text(LaunchSuggestions.effortTitle(level))
              .font(.system(size: 11, weight: .medium))
              .lineLimit(1)
              .foregroundStyle(selected ? .primary : .secondary)
              .frame(maxWidth: .infinity)
              .frame(height: 24)
              .background(.primary.opacity(selected ? 0.13 : 0), in: .rect(cornerRadius: 6))
              .contentShape(Rectangle())
          }
          .buttonStyle(SidebarRowStyle(radius: 6))
          .help(level.isEmpty ? "使用 CLI 默认思考档位" : level)
          .accessibilityLabel(level.isEmpty ? "默认" : level)
          .accessibilityAddTraits(selected ? .isSelected : [])
        }
      }
      .padding(3)
      .background(selection.fill(Color.primary.opacity(0.07)))
      .animation(reduceMotion ? nil : .easeOut(duration: 0.13), value: state.selectedEffort)
    }
  }

  private func actionRow(blocked: Bool) -> some View {
    let path = state.directory.map(WorkspaceDirectory.display)
    return HStack(spacing: 8) {
      VStack(alignment: .leading, spacing: 3) {
        HStack(spacing: 7) {
          Label(path ?? "下一步选择工作目录", systemImage: "folder")
            .font(.system(size: 12, weight: .medium))
            .help(path ?? "确认目录后再添加项目并启动")
            .accessibilityLabel(path ?? "下一步选择工作目录")
          if let checkout = state.verified?.worktree {
            let branch = state.verified?.branch ?? (checkout as NSString).lastPathComponent
            Label(branch, systemImage: "arrow.triangle.branch")
              .font(.system(size: 11)).foregroundStyle(Theme.neutral.color)
              .frame(maxWidth: 94, alignment: .leading)
              .help("\(checkout)\n\(branch)")
              .accessibilityLabel("工作树 \(checkout)，\(branch)")
          }
        }
        .lineLimit(1).truncationMode(.middle)
        if let selected = state.selected, selected.launchRisks != 0 {
          let detail = LaunchReview.effects(selected.launchRisks, for: selected.agentKind)
          Label(detail, systemImage: "exclamationmark.triangle.fill")
            .font(.system(size: 11)).foregroundStyle(Theme.amber.color)
            .lineLimit(1).help(detail)
        } else {
          Text(state.fromSubcall ? "仅沿用目录，不带入任务" : "仅本次生效，不改预设")
            .font(.system(size: 11))
            .foregroundStyle(Theme.neutral.color)
        }
      }
      Spacer(minLength: 4)
      Button(action: state.start) {
        HStack(spacing: 10) {
          Text(path == nil ? "选择目录…" : state.selected?.agentKind == "shell" ? "打开终端" : "启动会话")
          Image(systemName: "return").font(.caption)
        }.fixedSize()
      }
      .buttonStyle(.borderedProminent)
      .controlSize(.large)
      .keyboardShortcut(.defaultAction)
      .disabled(blocked)
    }
    .frame(height: 36)
  }
}

@MainActor
final class LaunchPopover: NSObject, NSPopoverDelegate, WorkspacePanel {
  let state: LaunchPickerState
  private let popover = NSPopover()
  private weak var owner: WorkspaceWindow?
  var onDismiss: () -> Void = {}

  init(_ state: LaunchPickerState, owner: WorkspaceWindow) {
    self.state = state
    self.owner = owner
    super.init()
    state.onCancel = { [weak self] in self?.close() }
    popover.contentViewController = NSHostingController(rootView: LaunchPicker(state: state))
    popover.behavior = .transient
    popover.animates = !NSWorkspace.shared.accessibilityDisplayShouldReduceMotion
    popover.delegate = self
  }

  func show(at rect: NSRect, in view: NSView, edge: NSRectEdge) {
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

  func popoverDidShow(_ notification: Notification) { state.presented = true }
  func popoverDidClose(_ notification: Notification) {
    state.dismiss()
    onDismiss()
  }
}
