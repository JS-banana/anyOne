import AppKit
import CAnyoneCore
import UniformTypeIdentifiers

enum TerminalPaste: Equatable, Sendable {
  case paths([String])
  case text(String)
  case image

  static let dragTypes: [NSPasteboard.PasteboardType] = [.fileURL, .string]

  static func read(_ board: NSPasteboard, acceptsImage: Bool = true) -> Self? {
    let paths =
      board.pasteboardItems?.compactMap { item -> String? in
        guard let value = item.string(forType: .fileURL), let url = URL(string: value),
          url.isFileURL, !url.path.isEmpty
        else { return nil }
        return url.path
      } ?? []
    if !paths.isEmpty { return .paths(paths) }
    if let text = board.string(forType: .string) { return .text(text) }
    // Leave the actual bytes on the clipboard for the program to read.
    if acceptsImage,
      board.types?.contains(where: { UTType($0.rawValue)?.conforms(to: .image) == true }) == true
    {
      return .image
    }
    return nil
  }

  @MainActor
  static func confirmUnsafe(
    _ status: UInt32, ask: (@escaping @MainActor (Bool) -> Void) -> Void,
    retry: @escaping @MainActor () -> Void
  ) {
    guard status == UInt32(AnyoneUnsafe.rawValue) else { return }
    ask { confirmed in
      if confirmed { retry() }
    }
  }
}

extension TerminalInputSession {
  // Blocking for text and paths. Only call on the paste worker, never main.
  func paste(_ payload: TerminalPaste, allowUnsafe: Bool) -> UInt32 {
    guard let runtime else { return UInt32(AnyoneStopped.rawValue) }
    defer { withExtendedLifetime(runtime) {} }
    switch payload {
    case .paths(let paths):
      let bytes = paths.flatMap(\.utf8)
      return bytes.withUnsafeBufferPointer { bytes in
        var offset = 0
        let values = paths.map { path in
          let len = path.utf8.count
          defer { offset += len }
          return AnyoneText(ptr: bytes.baseAddress?.advanced(by: offset), len: len)
        }
        return values.withUnsafeBufferPointer { values in
          if allowUnsafe {
            return anyone_session_paste_paths_confirmed(
              runtime.raw, id, values.baseAddress, values.count)
          }
          return anyone_session_paste_paths(runtime.raw, id, values.baseAddress, values.count)
        }
      }
    case .text(let text):
      return withTerminalText(text) { anyone_session_paste(runtime.raw, id, $0, allowUnsafe) }
    case .image:
      return TerminalKey.imagePaste.withEvent { anyone_session_key(runtime.raw, id, &$0) }
    }
  }
}
