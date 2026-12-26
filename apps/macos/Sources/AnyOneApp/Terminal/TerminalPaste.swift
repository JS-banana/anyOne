import AppKit
import CAnyoneCore
import UniformTypeIdentifiers

enum TerminalPaste: Equatable, Sendable {
  case paths([String])
  case text(String)
  case image

  static let dragTypes: [NSPasteboard.PasteboardType] = [.fileURL, .string]

  // Only calculate this on the paste queue after the terminal rejected
  // the payload. The alert never receives its contents.
  var warningDetail: String {
    let value: String
    switch self {
    case .text(let text): value = text
    case .paths(let paths): value = paths.joined(separator: " ") + " "
    case .image: return ""
    }
    // Swift counts CRLF as one Character. A trailing newline can submit
    // the last line but does not add another line of content.
    let breaks = value.reduce(0) { $0 + ($1.isNewline ? 1 : 0) }
    let lines = breaks + (value.last?.isNewline == true ? 0 : 1)
    var detail = "共 \(lines) 行。"
    if breaks > 0 { detail += "没有括号粘贴保护时，换行可能直接提交前一行并执行命令。" }
    if value.utf8.contains(0x1b) { detail += "ESC 控制字符会被替换为空格。" }
    return detail
  }

  @MainActor static func warningAlert(detail: String, instance: WorkspaceInstance) -> NSAlert {
    let alert = NSAlert()
    alert.alertStyle = .warning
    alert.messageText = instance.title("确认粘贴到终端？")
    alert.informativeText = detail
    alert.addButton(withTitle: "取消").keyEquivalent = "\r"
    alert.addButton(withTitle: "粘贴").keyEquivalent = ""
    return alert
  }

  struct Snapshot: Sendable {
    let fileURLs: [String]
    let fallback: TerminalPaste?

    // File references can query the filesystem; only resolve on the paste queue.
    func resolve() -> TerminalPaste? {
      let paths = fileURLs.compactMap { raw -> String? in
        guard let url = NSURL(string: raw), url.isFileURL else { return nil }
        let path = url.isFileReferenceURL() ? url.filePathURL?.path : url.path
        guard let path, !path.isEmpty else { return nil }
        return path
      }
      return paths.isEmpty ? fallback : .paths(paths)
    }
  }

  static func read(_ board: NSPasteboard, acceptsImage: Bool = true) -> Snapshot? {
    let urls = board.pasteboardItems?.compactMap { $0.string(forType: .fileURL) } ?? []
    let fallback: TerminalPaste?
    if let text = board.string(forType: .string), !text.isEmpty {
      fallback = .text(text)
    } else if acceptsImage,
      board.types?.contains(where: { UTType($0.rawValue)?.conforms(to: .image) == true }) == true
    {
      // Leave the actual bytes on the clipboard for the program to read.
      fallback = .image
    } else {
      fallback = nil
    }
    guard !urls.isEmpty || fallback != nil else { return nil }
    return Snapshot(fileURLs: urls, fallback: fallback)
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
