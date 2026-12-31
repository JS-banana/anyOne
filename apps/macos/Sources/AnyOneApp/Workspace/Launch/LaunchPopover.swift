import AppKit
import SwiftUI

/// The launcher lives inside the workspace. AppKit can flip an NSPopover
/// when it grows, taking the clicked row out from under the pointer.
@MainActor
final class LaunchPopover: WorkspacePanel {
  let state: LaunchPickerState
  let host = WorkspaceOverlay()
  private weak var owner: WorkspaceWindow?
  private weak var anchor: NSView?
  private var fromProject = false
  private var sourceRect = CGRect.zero
  private var opened = false
  var onDismiss: () -> Void = {}

  init(_ state: LaunchPickerState, owner: WorkspaceWindow) {
    self.state = state
    self.owner = owner
    state.onCancel = { [weak self] in self?.close() }
    state.composing = { [weak owner] in
      (owner?.firstResponder as? NSTextView)?.hasMarkedText() == true
    }
    state.onLayout = { [weak self] in self?.position() }
    state.onFocus = { [weak self] in self?.focusHost() }
    state.pointer = { [weak self] in
      guard let self, let window = host.window else { return nil }
      return host.convert(window.mouseLocationOutsideOfEventStream, from: nil)
    }
    state.moved = { [weak self] point in self?.trackPointer(point) }
    host.onPointer = state.moved
    host.onKey = { [weak self] event in self?.handle(event) == true }
    host.onClose = { [weak self] in self?.close() }
    host.onReposition = { [weak self] in self?.position() }
  }

  func show(at rect: NSRect, in view: NSView, edge: NSRectEdge) {
    guard !opened, let owner, view.window === owner, owner.contentView != nil else {
      state.dismiss()
      onDismiss()
      return
    }
    opened = true
    anchor = view
    sourceRect = rect
    fromProject = edge == .maxX
    if fromProject && view !== owner.contentView { host.trigger = view }
    position()
    let body = NSHostingView(rootView: LaunchPicker(state: state))
    body.sizingOptions = []
    body.safeAreaRegions = []
    host.show(in: owner, content: body)
    state.animateOptions = owner.isVisible && !MotionTokens.reduceMotion
    state.presented = true
    state.pausePointer()
    host.layoutSubtreeIfNeeded()
  }

  private func position() {
    guard opened, let owner, let root = owner.contentView else { return }
    var viewport = CGRect(origin: .zero, size: root.bounds.size)
    if let screen = owner.screen {
      let area = owner.convertFromScreen(screen.visibleFrame)
      let visible = viewport.intersection(WorkspaceOverlay.rect(area, from: root, in: root))
      if visible.width >= 260, visible.height >= 360 { viewport = visible }
    }
    let button: CGRect?
    if fromProject, let anchor, anchor.window === owner, !anchor.visibleRect.isEmpty {
      button = WorkspaceOverlay.rect(
        host.trigger === anchor ? anchor.bounds : sourceRect, from: anchor, in: root)
    } else {
      button = nil
    }
    let layout = LaunchPickerLayout(viewport: viewport, button: button, rows: state.profiles.count)
    if state.layout != layout { state.layout = layout }
    let frame = layout.frame(expanded: state.expanded)
    host.place(frame, in: root)
    if let button, frame.minX > button.maxX {
      host.pointLeft(at: button.midY - frame.minY)
    } else {
      host.pointLeft(at: nil)
    }
  }

  // Resolve movement against the same mounted rows as clicks. SwiftUI may
  // skip hover callbacks while the option pane or its scroller is laid out.
  private func trackPointer(_ point: CGPoint) {
    guard host.bounds.contains(point) else {
      state.track(.outside, at: point)
      return
    }
    if point.x >= state.layout.primary || point.y >= state.layout.height {
      state.track(.options, at: point)
    } else if point.y >= LaunchPickerLayout.head,
      point.y < state.layout.height - LaunchPickerLayout.foot
    {
      for profile in state.profiles {
        guard let row = state.rowAnchors.object(forKey: NSNumber(value: profile.id)),
          row.window === owner,
          row.visibleRect.contains(row.convert(point, from: host))
        else { continue }
        state.track(.row(profile.id), at: point)
        return
      }
      state.enter()
    } else {
      state.track(.gap, at: point)
    }
  }

  private func focusHost() {
    guard let owner, host.window === owner, owner.overlay === host else { return }
    owner.makeFirstResponder(host)
  }

  func handle(_ event: NSEvent) -> Bool {
    let flags = event.modifierFlags.intersection([.command, .control, .option, .shift])
    let editor = owner?.firstResponder as? NSTextView
    guard !flags.contains(.command), !flags.contains(.control), editor?.hasMarkedText() != true
    else { return false }
    if event.keyCode == 53 {
      if state.modelQuery != nil {
        state.cancelEditing()
      } else if state.expanded {
        state.collapse()
        focusHost()
      } else if state.filtering {
        state.cancelEditing()
      } else {
        close(trigger: event)
      }
      return true
    }
    guard opened else { return false }
    if event.isARepeat && [36, 76, 48, 49].contains(event.keyCode) { return true }
    state.pausePointer()
    state.keyboardNavigation = true
    if !state.editingKeys.isEmpty {
      // Rapid keystrokes can all arrive before SwiftUI mounts the editor.
      // Consume confirmation until the current input method has seen them.
      if ![36, 76, 48, 125, 126, 123, 124].contains(event.keyCode) {
        state.editingKeys.append(event)
      }
      return true
    }
    if state.modelQuery != nil {
      switch event.keyCode {
      case 125, 126: arrows(event)
      case 36, 76: state.confirmModel()
      case 48: state.cancelEditing()
      default: return false
      }
      return true
    }
    if state.filtering, editor != nil, !([125, 126, 124, 48, 36, 76].contains(event.keyCode)) {
      return false
    }
    switch event.keyCode {
    case 125, 126: arrows(event)
    case 123:
      if case .level = state.focus {
        moveLevel(-1)
      } else {
        state.collapse()
        focusHost()
      }
    case 124:
      if case .level = state.focus {
        moveLevel(1)
      } else if state.focus == .tools, let id = state.selected?.id {
        state.expand(id, keyboard: true)
        focusHost()
      } else {
        tab(reverse: false)
      }
    case 48: tab(reverse: flags.contains(.shift))
    case 36, 76, 49: activate()
    default:
      guard let text = event.characters, !text.isEmpty, !flags.contains(.option),
        text.unicodeScalars.allSatisfy({
          !CharacterSet.controlCharacters.contains($0)
            && $0.properties.generalCategory != .privateUse
        })
      else { return true }
      if state.focus == .tools {
        if state.filtering, let field = state.filterField, let owner,
          field.window === owner, field.isDescendant(of: host),
          owner.makeFirstResponder(field), let editor = field.currentEditor() as? NSTextView
        {
          editor.setSelectedRange(.init(location: field.stringValue.utf16.count, length: 0))
          editor.interpretKeyEvents([event])
        } else {
          state.filtering = true
          state.editingKeys.append(event)
        }
      } else if state.expanded {
        state.beginCustom()
        state.editingKeys.append(event)
      }
    }
    return true
  }

  private func arrows(_ event: NSEvent) {
    let step = event.keyCode == 125 ? 1 : -1
    arrow(step)
    owner?.holdPopoverKey(event.keyCode) { [weak self] in
      guard let self, opened else { return }
      arrow(step)
    }
  }

  private func arrow(_ step: Int) {
    if state.modelQuery != nil {
      state.moveModel(step)
      return
    }
    switch state.focus {
    case .tools: state.move(step)
    case .model(let index):
      let next = index + step
      if state.options.indices.contains(next) {
        state.focus = .model(next)
      } else if next >= state.options.count {
        state.focus = firstLevel
      }
    case .level: moveLevel(3 * step)
    default: tab(reverse: step < 0)
    }
  }

  private var firstLevel: LaunchPickerState.Focus {
    if state.choices.isEmpty { return .launch }
    return .level(state.choices.firstIndex(of: state.selectedEffort) ?? 0)
  }

  private func moveLevel(_ step: Int) {
    guard case .level(let current) = state.focus else { return }
    let next = current + step
    if next < 0 {
      if step == -1 && state.levels.contains("") && current >= 0 {
        state.focus = .level(-1)
      } else {
        state.focus = .model(max(0, state.options.count - 1))
      }
    } else if next >= state.choices.count {
      state.focus = .launch
    } else {
      state.focus = .level(next)
    }
  }

  private func tab(reverse: Bool) {
    if state.focus == .tools && !reverse, let row = state.selected, row.agentKind != "shell" {
      state.expand(row.id, keyboard: true)
      focusHost()
      return
    }
    let model = state.options.firstIndex(where: { $0.matches(state.model) }) ?? 0
    var stops: [LaunchPickerState.Focus] = [.tools]
    if state.expanded {
      stops.append(.model(model))
      if !state.choices.isEmpty { stops.append(firstLevel) }
      stops += [.launch, .custom]
      if state.modified { stops.append(.reset) }
    }
    if state.onChooseDirectory != nil { stops.append(.directory) }
    stops.append(.presets)
    let current: LaunchPickerState.Focus =
      switch state.focus {
      case .model: .model(model)
      case .level: firstLevel
      default: state.focus
      }
    let index = stops.firstIndex(of: current) ?? 0
    let next = stops[(index + (reverse ? -1 : 1) + stops.count) % stops.count]
    if next == .tools { state.collapse() } else { state.focus = next }
    focusHost()
  }

  private func activate() {
    switch state.focus {
    case .tools: state.start()
    case .model(let index):
      let models = state.options
      guard models.indices.contains(index) else { return }
      state.pick(models[index])
      state.focus = firstLevel
    case .level(let index):
      let choices = state.choices
      guard index == -1 || choices.indices.contains(index) else { return }
      state.selectLevel(index == -1 ? "" : choices[index])
      state.focus = .launch
    case .launch: if let id = state.preview?.id { state.launch(id) }
    case .custom: state.beginCustom()
    case .reset:
      state.reset()
      state.focus = .launch
    case .presets: state.onEdit()
    case .directory: state.openLocations()
    }
  }

  func close() { close(trigger: NSApp.currentEvent) }

  func close(trigger event: NSEvent?) {
    if let event, event.type == .keyDown, [36, 76, 53, 49].contains(event.keyCode) {
      owner?.holdPopoverKey(event.keyCode)
    }
    state.dismiss()
    guard opened else { return }
    opened = false
    host.dismiss(animated: true)
    onDismiss()
  }
}
