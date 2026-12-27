import AppKit
import SwiftUI

struct LaunchPicker: View {
  @Bindable var state: LaunchPickerState
  @Environment(\.colorSchemeContrast) private var contrast
  @FocusState private var focusedPreset: Int64?
  @State private var effortMenu = LaunchEffortMenu()
  private let tint = DesignTokens.Semantic.accent.color
  private let selection = RoundedRectangle(
    cornerRadius: DesignTokens.Radius.control, style: .continuous)
  private let rowHeight: CGFloat = 28

  var body: some View {
    let issue = state.problem
    let unavailable = state.selected.flatMap { state.tools.unavailableReason(for: $0.agentKind) }
    VStack(alignment: .leading, spacing: 6) {
      HStack {
        Text("新建会话")
          .font(.system(size: 14, weight: .semibold))
          .accessibilityAddTraits(.isHeader)
        if state.profiles.count > LaunchPickerState.visibleRows {
          Text("\(state.profiles.count) 个预设")
            .font(.system(size: 11)).foregroundStyle(Theme.neutral.color)
        }
        Spacer()
        Button(action: state.onEdit) {
          Label("编辑预设…", systemImage: "slider.horizontal.3")
            .font(.system(size: 12, weight: .medium))
            .foregroundStyle(Theme.neutral.color)
            .padding(.horizontal, 5)
            .frame(height: 23)
            .contentShape(Rectangle())
        }
        .buttonStyle(SidebarRowStyle(radius: 5))
      }
      .padding(.leading, 7)

      if let selected = state.selected {
        presets
        if let unavailable, state.isCurrent {
          unavailableTool(unavailable)
        } else {
          if selected.agentKind != "shell" { options }
          if let issue { warning(issue, icon: false) }
        }
        if selected.launchRisks != 0 {
          warning(LaunchReview.effects(selected.launchRisks, for: selected.agentKind))
        }
      } else {
        Text("还没有启动预设")
          .font(.system(size: 12)).foregroundStyle(Theme.neutral.color)
          .frame(maxWidth: .infinity, minHeight: 40)
      }
      Divider()
      actionRow(blocked: issue != nil || state.modelQuery != nil)
    }
    .padding(.horizontal, 10)
    .padding(.vertical, 8)
    .frame(width: 332)
    .fixedSize(horizontal: false, vertical: true)
    .foregroundStyle(DesignTokens.Text.primary.color)
    .background(Theme.pickerBody.color)
    .onExitCommand {
      if state.modelQuery != nil { state.modelQuery = nil } else { state.onCancel() }
    }
    .onChange(of: state.presented) { focusedPreset = state.selected?.id }
    .onChange(of: state.modelQuery != nil) { _, filtering in
      if !filtering { focusedPreset = state.selected?.id }
    }
  }

  private var presets: some View {
    ScrollViewReader { scroll in
      ScrollView {
        VStack(spacing: 0) {
          ForEach(state.profiles) { profile in presetRow(profile) }
        }
      }
      .frame(height: CGFloat(min(LaunchPickerState.visibleRows, state.profiles.count)) * rowHeight)
      .onChange(of: state.selected?.id, initial: true) {
        if let id = state.selected?.id { scroll.scrollTo(id) }
      }
    }
  }

  private func presetRow(_ profile: WorkspaceSnapshot.Profile) -> some View {
    let selected = profile.id == state.selected?.id
    let availability = state.tools.availability(of: profile.agentKind)
    let issue = state.tools.unavailableReason(for: profile.agentKind)
    let agent = AgentAppearance.name(profile.agentKind)
    let shell = profile.agentKind == "shell"
    let detail = shell ? "登录 Shell" : issue ?? availability?.rawValue
    return Button {
      state.select(profile.id)
      focusedPreset = profile.id
    } label: {
      HStack(spacing: 8) {
        AgentIcon(agent: profile.agentKind, size: 18).accessibilityHidden(true)
        Text(verbatim: profile.displayName)
          .font(.system(size: 13, weight: selected ? .semibold : .regular))
          .truncationMode(.middle)
        if profile.displayName != agent {
          Text("· \(agent)").foregroundStyle(Theme.neutral.color).fixedSize()
        } else if shell {
          Text("Shell").foregroundStyle(Theme.neutral.color).fixedSize()
        }
        if profile.isDefault && profile.hasAlternatives(in: state.profiles) {
          Text("默认").foregroundStyle(Theme.neutral.color).fixedSize()
        }
        Spacer(minLength: 0)
        if let availability, availability != .available {
          Text(availability.rawValue)
            .foregroundStyle(issue == nil ? Theme.neutral.color : Theme.amber.color)
            .fixedSize()
        }
        Image(systemName: "checkmark")
          .font(.system(size: 11, weight: .semibold))
          .foregroundStyle(tint).opacity(selected ? 1 : 0)
      }
      .font(.system(size: 11, weight: .medium))
      .lineLimit(1)
      .padding(.horizontal, 8)
      .frame(height: rowHeight)
      .contentShape(Rectangle())
      .background {
        if selected {
          selection.fill(DesignTokens.Fill.rowSelected.color)
            .strokeBorder(
              DesignTokens.Stroke.selectedRim.color,
              lineWidth: Theme.contrast(contrast) == .increased ? 1 : 0.5)
        }
      }
    }
    .buttonStyle(SidebarRowStyle(radius: 7))
    .overlay(alignment: .top) {
      if shell, profile.id == state.profiles.first(where: { $0.agentKind == "shell" })?.id,
        profile.id != state.profiles.first?.id, !selected
      {
        Rectangle().fill(DesignTokens.Stroke.hairline.color)
          .frame(height: 0.5)
          .padding(.horizontal, 8)
          .allowsHitTesting(false)
          .accessibilityHidden(true)
      }
    }
    // Only the selected row belongs to the tab loop. Tab and initial
    // AppKit focus must never change the chosen launch arguments.
    .focusable(selected)
    .focusEffectDisabled()
    .focused($focusedPreset, equals: profile.id)
    .onKeyPress(keys: [.upArrow, .downArrow], phases: [.down, .repeat]) { key in
      // SwiftUI can deliver a quick second arrow or Return to the previous
      // responder. Use the current selection for both actions.
      state.move(key.key == .downArrow ? 1 : -1)
      focusedPreset = state.selected?.id
      return .handled
    }
    .onKeyPress(.return) {
      state.start()
      return .handled
    }
    .onKeyPress(.rightArrow) {
      guard let choice = state.selected, choice.agentKind != "shell",
        state.isCurrent, state.tools.unavailableReason(for: choice.agentKind) == nil
      else { return .ignored }
      state.modelQuery = ""
      return .handled
    }
    .help(
      [profile.spokenName, detail].compactMap { $0 }.joined(
        separator: "\n")
    )
    .accessibilityLabel(profile.spokenName)
    .accessibilityValue(
      [profile.isDefault ? "默认预设" : "预设", detail]
        .compactMap { $0 }.joined(separator: "，")
    )
    .accessibilityAddTraits(selected ? .isSelected : [])
  }

  private var options: some View {
    let current = state.models.first { $0.matches(state.model) }
    let name = state.model.isEmpty ? "CLI 默认模型" : current?.name ?? state.model
    let effort = state.selectedEffort
    return VStack(spacing: 4) {
      HStack(spacing: 8) {
        if state.modelQuery != nil {
          HStack(spacing: 6) {
            Image(systemName: "magnifyingglass").foregroundStyle(Theme.neutral.color)
            ModelFilterField(state: state)
            Button {
              state.modelQuery = nil
            } label: {
              Image(systemName: "xmark.circle.fill").foregroundStyle(Theme.neutral.color)
            }
            .buttonStyle(.plain)
            .accessibilityLabel("取消筛选")
          }
          .padding(.horizontal, 8)
          .frame(height: 28)
          .background(DesignTokens.Surface.field.color, in: selection)
          .overlay(selection.strokeBorder(tint))
        } else {
          Button {
            state.modelQuery = ""
          } label: {
            HStack(spacing: 6) {
              Image(systemName: "magnifyingglass")
                .font(.system(size: 11, weight: .medium))
                .foregroundStyle(Theme.neutral.color)
                .accessibilityHidden(true)
              Text(verbatim: name).lineLimit(1).truncationMode(.middle)
              Spacer(minLength: 4)
              Image(systemName: "chevron.down").font(.system(size: 10, weight: .semibold))
                .foregroundStyle(Theme.neutral.color)
            }
            .padding(.horizontal, 9)
            .frame(height: 28)
            .background(DesignTokens.Surface.field.color, in: selection)
            .overlay(selection.strokeBorder(DesignTokens.Stroke.control.color, lineWidth: 0.5))
            .contentShape(Rectangle())
          }
          .buttonStyle(SidebarRowStyle(radius: DesignTokens.Radius.control))
          .focusable()
          .onKeyPress(.space) {
            state.modelQuery = ""
            return .handled
          }
          .accessibilityLabel("模型")
          .accessibilityValue(name)
          .accessibilityHint("筛选或输入模型 ID")
          .help((state.model.isEmpty ? "使用 CLI 默认模型" : state.model) + "\n筛选或输入模型 ID（在预设行按 →）")
        }
        Button {
          effortMenu.show(state)
        } label: {
          HStack(spacing: 4) {
            Text("思考")
              .font(.system(size: 10.5, weight: .medium))
              .fixedSize()
              .foregroundStyle(Theme.neutral.color)
            Text(LaunchSuggestions.effortTitle(effort))
              .font(.system(size: 11.5, weight: .semibold))
              .foregroundStyle(DesignTokens.Text.accent.color)
              .lineLimit(1).frame(maxWidth: .infinity, alignment: .leading)
            Image(systemName: "chevron.down").font(.system(size: 10, weight: .semibold))
              .foregroundStyle(Theme.neutral.color)
              .accessibilityHidden(true)
          }
          .padding(.horizontal, 8)
          .frame(width: 98, height: 28)
          .background(DesignTokens.Surface.field.color, in: selection)
          .overlay(selection.strokeBorder(DesignTokens.Stroke.control.color, lineWidth: 0.5))
          .contentShape(Rectangle())
        }
        .buttonStyle(SidebarRowStyle(radius: DesignTokens.Radius.control))
        .background(WorkspaceControlAnchor { effortMenu.anchor = $0 }.allowsHitTesting(false))
        .focusable()
        .onKeyPress(keys: [.space, .upArrow, .downArrow]) { key in
          guard key.modifiers.intersection([.command, .control, .option, .shift]).isEmpty else {
            return .ignored
          }
          effortMenu.show(state)
          return .handled
        }
        .fixedSize()
        .accessibilityLabel("思考档位")
        .accessibilityValue(LaunchSuggestions.effortTitle(effort))
        .help(effort.isEmpty ? "使用 CLI 默认思考档位" : "思考档位 · \(effort)")
      }
      if state.modelQuery != nil {
        let results = state.modelResults
        ScrollViewReader { proxy in
          ScrollView {
            VStack(spacing: 0) {
              ForEach(Array(results.enumerated()), id: \.element.id) { index, model in
                let active = state.modelIndex == index
                let selected = model.matches(state.model)
                Button {
                  state.choose(model)
                } label: {
                  HStack {
                    Text(verbatim: model.name).lineLimit(1).truncationMode(.middle)
                    Spacer(minLength: 4)
                    if selected { Image(systemName: "checkmark").foregroundStyle(tint) }
                    if active { Image(systemName: "return").foregroundStyle(Theme.neutral.color) }
                  }
                  .padding(.horizontal, 9)
                  .frame(height: 25)
                  .background(selection.fill(active ? DesignTokens.Fill.rowSelected.color : .clear))
                  .contentShape(Rectangle())
                }
                .buttonStyle(SidebarRowStyle(radius: DesignTokens.Radius.control))
                .help(model.id.isEmpty ? model.name : model.id)
                .accessibilityAddTraits(active ? .isSelected : [])
                .accessibilityValue(selected ? "当前模型" : "")
                .id(index)
              }
            }
          }
          .frame(height: CGFloat(min(4, results.count)) * 25)
          .onChange(of: state.modelIndex, initial: true) { proxy.scrollTo(state.modelIndex) }
        }
      }
    }
    .font(.system(size: 12, weight: .medium))
    .padding(.horizontal, 6)
  }

  private func warning(_ message: String, icon: Bool = true) -> some View {
    HStack(alignment: .firstTextBaseline, spacing: 5) {
      if icon { Image(systemName: "exclamationmark.triangle").accessibilityHidden(true) }
      Text(verbatim: message).lineLimit(4).fixedSize(horizontal: false, vertical: true)
    }
    .font(.system(size: 11))
    .foregroundStyle(Theme.amber.color)
    .padding(.horizontal, 5)
    .help(message)
  }

  private func unavailableTool(_ reason: String) -> some View {
    VStack(alignment: .leading, spacing: 6) {
      warning(reason)
      HStack(spacing: 6) {
        Text(state.tools.phase.text)
          .font(.system(size: 11)).foregroundStyle(Theme.neutral.color)
        Spacer(minLength: 0)
        if let shell = state.profiles.first(where: { $0.agentKind == "shell" && $0.isDefault }) {
          Button("选择普通终端") {
            state.select(shell.id)
            focusedPreset = shell.id
          }
          .controlSize(.small)
          .help("切换到终端预设，确认后再打开")
        } else {
          Text("可在“编辑预设”中添加普通终端。")
            .font(.system(size: 11)).foregroundStyle(Theme.neutral.color)
        }
      }
      .padding(.horizontal, 6)
    }
  }

  private func actionRow(blocked: Bool) -> some View {
    let path = state.directory.map(WorkspaceDirectory.display)
    return HStack(spacing: 0) {
      VStack(alignment: .leading, spacing: 3) {
        Label(path ?? "下一步选择工作目录", systemImage: "folder")
          .font(.system(size: 12, weight: .medium))
          .lineLimit(1).truncationMode(.middle)
          .help(path ?? "确认目录后再添加项目并启动")
          .accessibilityLabel(path ?? "下一步选择工作目录")
        HStack(spacing: 5) {
          if let checkout = state.verified?.worktree {
            let branch = state.verified?.branch ?? (checkout as NSString).lastPathComponent
            Label {
              Text(branch)
            } icon: {
              GitBranchIcon(size: 10)
            }
            .lineLimit(1).truncationMode(.middle)
            .help("\(checkout)\n\(branch)")
            .accessibilityLabel("工作树 \(checkout)，\(branch)")
            Text("·").accessibilityHidden(true)
          }
          Text(state.launchNote)
            .fixedSize()
        }
        .font(.system(size: 11))
        .foregroundStyle(Theme.neutral.color)
      }
      Spacer(minLength: 9)
      Button(action: state.start) {
        HStack(spacing: 7) {
          Text(path == nil ? "选择目录…" : state.selected?.agentKind == "shell" ? "打开终端" : "启动会话")
          Image(systemName: "return").font(.caption)
        }
        .font(.system(size: 12.5, weight: .semibold))
        .padding(.horizontal, 11)
        .frame(height: 30)
        .fixedSize()
      }
      .buttonStyle(ProminentActionStyle())
      .keyboardShortcut(.defaultAction)
      .disabled(blocked)
    }
    .padding(.horizontal, 6)
    .padding(.bottom, 2)
  }
}

// A custom SwiftUI Menu label can take focus without opening on Space.
// Mouse, keyboard and accessibility actions share one native menu instead.
@MainActor private final class LaunchEffortMenu: NSObject {
  weak var anchor: NSView?
  private weak var picker: LaunchPickerState?

  func show(_ state: LaunchPickerState) {
    guard let anchor, anchor.window != nil, let id = state.selected?.id else { return }
    picker = state
    let menu = NSMenu()
    menu.minimumWidth = anchor.bounds.width
    for level in state.levels {
      let item = menu.addItem(
        withTitle: LaunchSuggestions.effortTitle(level), action: #selector(choose(_:)),
        keyEquivalent: "")
      item.target = self
      item.state = state.selectedEffort == level ? .on : .off
      item.representedObject = (id, level)
    }
    menu.popUp(positioning: nil, at: NSPoint(x: 0, y: anchor.bounds.minY), in: anchor)
  }

  @objc private func choose(_ sender: NSMenuItem) {
    guard let picker, let (id, level) = sender.representedObject as? (Int64, String),
      picker.selected?.id == id, picker.levels.contains(level)
    else { return }
    picker.setEffort(level)
  }
}

// Use the field editor's commands. SwiftUI's key handlers run after the
// editor has already used Up/Down to move the insertion point.
private struct ModelFilterField: NSViewRepresentable {
  let state: LaunchPickerState

  func makeCoordinator() -> Coordinator { Coordinator(state) }

  func makeNSView(context: Context) -> NSTextField {
    let field = NSTextField(string: state.modelQuery ?? "")
    field.placeholderString = "筛选或输入模型 ID"
    field.setAccessibilityLabel("筛选或输入模型 ID")
    field.delegate = context.coordinator
    field.isBordered = false
    field.drawsBackground = false
    field.usesSingleLineMode = true
    field.font = .systemFont(ofSize: 12)
    field.focusRingType = .none
    field.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
    DispatchQueue.main.async { [weak field] in
      if let field, let window = field.window, state.modelQuery != nil {
        window.makeFirstResponder(field)
      }
    }
    return field
  }

  func updateNSView(_ field: NSTextField, context: Context) {
    if field.currentEditor() == nil { field.stringValue = state.modelQuery ?? "" }
  }

  @MainActor final class Coordinator: NSObject, NSTextFieldDelegate {
    let state: LaunchPickerState
    init(_ state: LaunchPickerState) { self.state = state }

    func controlTextDidChange(_ notification: Notification) {
      guard state.modelQuery != nil, let field = notification.object as? NSTextField,
        (field.currentEditor() as? NSTextView)?.hasMarkedText() != true
      else { return }
      state.modelQuery = field.stringValue
    }

    func control(_ control: NSControl, textView: NSTextView, doCommandBy selector: Selector) -> Bool
    {
      guard !textView.hasMarkedText(), state.modelQuery != nil else { return false }
      switch selector {
      case #selector(NSResponder.moveDown(_:)): state.moveModel(1)
      case #selector(NSResponder.moveUp(_:)): state.moveModel(-1)
      case #selector(NSResponder.insertNewline(_:)): state.confirmModel()
      case #selector(NSResponder.cancelOperation(_:)): state.modelQuery = nil
      default: return false
      }
      return true
    }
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
    let content = LaunchPicker(state: state)
      .onGeometryChange(for: CGSize.self) {
        $0.size
      } action: { [weak popover] size in
        guard let popover, size != popover.contentSize else { return }
        popover.contentSize = size
      }
    let host = NSHostingController(rootView: content)
    popover.contentViewController = host
    popover.contentSize = host.view.fittingSize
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
    let editor = popover.contentViewController?.view.window?.firstResponder as? NSTextView
    guard event.modifierFlags.intersection([.command, .control, .option, .shift]).isEmpty,
      editor?.hasMarkedText() != true
    else { return false }
    if state.modelQuery != nil && (event.keyCode == 53 || editor != nil) {
      switch event.keyCode {
      case 53: state.modelQuery = nil
      case 125, 126:
        let step = event.keyCode == 125 ? 1 : -1
        state.moveModel(step)
        owner?.holdPopoverKey(event.keyCode) { [weak state] in
          if state?.modelQuery != nil { state?.moveModel(step) }
        }
      case 36, 76: state.confirmModel()
      default: return false
      }
      return true
    }
    guard event.keyCode == 53 else { return false }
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
