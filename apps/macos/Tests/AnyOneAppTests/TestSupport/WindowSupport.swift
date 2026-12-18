import AppKit
import Testing

@testable import AnyOneApp

// SwiftPM runs with activation prohibited. Use the real responder chain without
// ordering the window onto the desktop.
final class VisibleWorkspaceWindow: WorkspaceWindow {
  var key = true
  override var isKeyWindow: Bool { key }
  override var isVisible: Bool { true }
  override var occlusionState: NSWindow.OcclusionState { .visible }
}

// Retain panel owners to deliver a dismissal after another panel has replaced them.
@MainActor func panel<T: AnyObject>(_ type: T.Type, in owner: AnyObject) -> T? {
  if let main = owner as? MainWindow,
    let current = main.panels.open.values.lazy.compactMap({ $0 as? T }).first
  {
    return current
  }
  return Mirror(reflecting: owner).children.lazy.compactMap { $0.value as? T }.first
}

@MainActor
func key(_ code: UInt16, repeatKey: Bool = false) throws -> NSEvent {
  try key(code, "", repeatKey: repeatKey, timestamp: 0)
}

@MainActor
func key(
  _ code: UInt16, _ characters: String, ignoring: String? = nil,
  modifiers: NSEvent.ModifierFlags = [], type: NSEvent.EventType = .keyDown,
  repeatKey: Bool = false, timestamp: TimeInterval = 1, windowNumber: Int = 0
) throws -> NSEvent {
  try #require(
    NSEvent.keyEvent(
      with: type, location: .zero, modifierFlags: modifiers, timestamp: timestamp,
      windowNumber: windowNumber, context: nil, characters: characters,
      charactersIgnoringModifiers: ignoring ?? characters, isARepeat: repeatKey, keyCode: code))
}
