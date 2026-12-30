import SwiftUI

/// Keep IME composition in AppKit's field editor. Only committed text filters
/// the list. A model query is never used as a model without an explicit pick.
struct LaunchFilterField: NSViewRepresentable {
  enum Kind { case tool, model }
  let state: LaunchPickerState
  let kind: Kind
  func makeCoordinator() -> Coordinator { Coordinator(state, kind) }

  func makeNSView(context: Context) -> NSTextField {
    let field = NSTextField(string: kind == .model ? state.modelQuery ?? "" : state.filter)
    let label = kind == .model ? "筛选或输入模型 ID" : "筛选启动预设"
    field.placeholderString = label
    field.setAccessibilityLabel(label)
    field.delegate = context.coordinator
    if kind == .tool { state.filterField = field }
    field.isBordered = false
    field.drawsBackground = false
    field.usesSingleLineMode = true
    field.font = .systemFont(ofSize: 12)
    field.focusRingType = .none
    field.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
    return field
  }

  func updateNSView(_ field: NSTextField, context: Context) {
    if field.currentEditor() == nil {
      field.stringValue = kind == .model ? state.modelQuery ?? "" : state.filter
    }
    guard field.currentEditor() == nil else { return }
    DispatchQueue.main.async { [weak field, weak state] in
      guard let state, let field, field.currentEditor() == nil,
        let window = field.window as? WorkspaceWindow, state.presented,
        let panel = window.overlay, field.isDescendant(of: panel),
        kind == .model
          ? state.modelQuery != nil
          : state.filtering && state.modelQuery == nil && state.focus == .tools
      else { return }
      if window.makeFirstResponder(field), let editor = field.currentEditor() as? NSTextView {
        editor.setSelectedRange(NSRange(location: field.stringValue.utf16.count, length: 0))
        if !state.editingKeys.isEmpty {
          let events = state.editingKeys
          state.editingKeys.removeAll()
          editor.interpretKeyEvents(events)
        }
      }
    }
  }

  @MainActor final class Coordinator: NSObject, NSTextFieldDelegate {
    let state: LaunchPickerState
    let kind: Kind
    init(_ state: LaunchPickerState, _ kind: Kind) {
      self.state = state
      self.kind = kind
    }

    func controlTextDidChange(_ notification: Notification) {
      guard let field = notification.object as? NSTextField,
        (field.currentEditor() as? NSTextView)?.hasMarkedText() != true
      else { return }
      if kind == .model {
        if state.modelQuery != nil { state.modelQuery = field.stringValue }
      } else if state.filtering {
        state.filterTools(field.stringValue)
      }
    }

    func control(_ control: NSControl, textView: NSTextView, doCommandBy selector: Selector) -> Bool
    {
      guard !textView.hasMarkedText() else { return false }
      switch selector {
      case #selector(NSResponder.moveDown(_:)): kind == .model ? state.moveModel(1) : state.move(1)
      case #selector(NSResponder.moveUp(_:)): kind == .model ? state.moveModel(-1) : state.move(-1)
      case #selector(NSResponder.insertNewline(_:)):
        kind == .model ? state.confirmModel() : state.start()
      case #selector(NSResponder.cancelOperation(_:)): state.cancelEditing()
      default: return false
      }
      return true
    }
  }
}
