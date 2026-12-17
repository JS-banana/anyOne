import AppKit
import CAnyoneCore

struct TerminalKey: Equatable, Sendable {
  let action: UInt32
  let keyCode: UInt16
  let modifiers: UInt16
  let text: String
  let unmodified: String
  let composing: Bool

  // A user's paste shortcut translated for the CLI's own image paste.
  static let imagePaste = Self(
    action: UInt32(ANYONE_KEY_PRESS), keyCode: 9, modifiers: UInt16(ANYONE_MOD_CONTROL),
    text: "v", unmodified: "v", composing: false)
}

extension TerminalKey {
  // Device modifier flags from IOKit/hidsystem/IOLLEvent.h, not key codes.
  private static let leftOption = NSEvent.ModifierFlags(rawValue: 0x20)
  private static let rightOption = NSEvent.ModifierFlags(rawValue: 0x40)

  init(
    _ event: NSEvent, action: UInt32, insertedText: String? = nil, composing: Bool = false,
    optionAsAlt: Bool = true
  ) {
    self.action = action
    keyCode = event.keyCode
    let flags = event.modifierFlags
    modifiers = Self.encodeModifiers(flags)
    self.composing = composing
    if event.type == .flagsChanged {
      text = ""
      unmodified = ""
    } else {
      let ignored = event.charactersIgnoringModifiers ?? ""
      let layout = event.characters(byApplyingModifiers: flags.intersection([.shift, .capsLock]))
      if let insertedText, Self.isPrintable(insertedText) {
        text = insertedText
      } else if flags.contains(.option), !optionAsAlt {
        text = Self.printable(event.characters ?? "")
      } else {
        text = Self.printable(layout ?? ignored)
      }
      unmodified = Self.printable(event.characters(byApplyingModifiers: []) ?? ignored.lowercased())
    }
  }

  static func encodeModifiers(_ flags: NSEvent.ModifierFlags) -> UInt16 {
    var mods: UInt16 = 0
    if flags.contains(.shift) { mods |= UInt16(ANYONE_MOD_SHIFT) }
    if flags.contains(.control) { mods |= UInt16(ANYONE_MOD_CONTROL) }
    if flags.contains(.option) {
      mods |= UInt16(ANYONE_MOD_OPTION)
      if flags.contains(Self.rightOption) { mods |= UInt16(ANYONE_MOD_RIGHT_OPTION) }
      if flags.contains(Self.leftOption) { mods |= UInt16(ANYONE_MOD_LEFT_OPTION) }
    }
    if flags.contains(.command) { mods |= UInt16(ANYONE_MOD_COMMAND) }
    if flags.contains(.capsLock) { mods |= UInt16(ANYONE_MOD_CAPS_LOCK) }
    return mods
  }

  func released(with event: NSEvent? = nil) -> Self {
    // Preserve the press's key identity if the layout changed. Command is
    // App-only, and focus loss releases everything with no active modifiers.
    let flags = event?.modifierFlags.subtracting(.command) ?? []
    return Self(
      action: UInt32(ANYONE_KEY_RELEASE), keyCode: keyCode,
      modifiers: Self.encodeModifiers(flags), text: text, unmodified: unmodified, composing: false)
  }

  static func isPrintable(_ text: String) -> Bool {
    text.unicodeScalars.allSatisfy { c in
      c.value >= 0x20 && c.value != 0x7f && !(0xf700...0xf8ff).contains(c.value)
    }
  }

  private static func printable(_ text: String) -> String { isPrintable(text) ? text : "" }

  static func optionMapsToAlt(_ event: NSEvent, policy: UInt32) -> Bool {
    anyone_option_maps_to_alt(policy, encodeModifiers(event.modifierFlags))
  }

  static func interpretingOptionAsAlt(_ event: NSEvent, mapsToAlt: Bool) -> NSEvent {
    guard mapsToAlt else { return event }
    let flags = event.modifierFlags.subtracting([.option, leftOption, rightOption])
    let ignored = event.charactersIgnoringModifiers ?? ""
    return NSEvent.keyEvent(
      with: event.type, location: event.locationInWindow, modifierFlags: flags,
      timestamp: event.timestamp, windowNumber: event.windowNumber, context: nil,
      characters: event.characters(byApplyingModifiers: flags) ?? ignored,
      charactersIgnoringModifiers: ignored, isARepeat: event.isARepeat, keyCode: event.keyCode
    ) ?? event
  }

  static func modifierAction(_ event: NSEvent) -> UInt32? {
    let flag: NSEvent.ModifierFlags
    let side: NSEvent.ModifierFlags
    let sides: NSEvent.ModifierFlags
    switch event.keyCode {
    case 0x38, 0x3c:
      (flag, side, sides) = (
        .shift, .init(rawValue: event.keyCode == 0x38 ? 2 : 4), .init(rawValue: 6)
      )
    case 0x3b, 0x3e:
      (flag, side, sides) = (
        .control, .init(rawValue: event.keyCode == 0x3b ? 1 : 0x2000), .init(rawValue: 0x2001)
      )
    case 0x3a, 0x3d:
      (flag, side, sides) = (
        .option, event.keyCode == 0x3a ? leftOption : rightOption, [leftOption, rightOption]
      )
    case 0x39: (flag, side, sides) = (.capsLock, [], [])
    case 0x3f: (flag, side, sides) = (.function, [], [])
    // Command (including its own flagsChanged) stays AppKit-only.
    default: return nil
    }
    let flags = event.modifierFlags
    let pressed = flags.intersection(sides).isEmpty ? flags.contains(flag) : flags.contains(side)
    return pressed ? UInt32(ANYONE_KEY_PRESS) : UInt32(ANYONE_KEY_RELEASE)
  }

  func withEvent<T>(_ use: (inout AnyoneKeyEvent) -> T) -> T {
    withTerminalText(text) { text in
      withTerminalText(unmodified) { unmodified in
        var event = AnyoneKeyEvent(
          action: action, key_code: keyCode, modifiers: modifiers,
          text: text, unmodified: unmodified, composing: composing)
        return use(&event)
      }
    }
  }
}

enum TerminalInputEvent: Equatable, Sendable {
  case key(TerminalKey)
  case text(String)
  case focus(Bool)
  case selectAll

  var needsBackground: Bool {
    guard case .text(let text) = self else { return false }
    return text.utf8.count > Int(ANYONE_IME_MAIN_LIMIT)
  }
}

func withTerminalText<T>(_ string: String, _ use: (AnyoneText) -> T) -> T {
  var string = string
  return string.withUTF8 { bytes in
    use(AnyoneText(ptr: bytes.baseAddress, len: bytes.count))
  }
}
