import CAnyoneCore
import Foundation

enum WorkspaceSubcallStream: CaseIterable, Sendable {
  case stderr, stdout, result

  var code: UInt32 {
    switch self {
    case .stderr: AnyoneSubcallStderr.rawValue
    case .stdout: AnyoneSubcallStdout.rawValue
    case .result: AnyoneSubcallResult.rawValue
    }
  }

  var label: String {
    switch self {
    case .stderr: "stderr"
    case .stdout: "stdout"
    case .result: "结果文件"
    }
  }

  func path(in call: WorkspaceSnapshot.Subcall) -> String? {
    switch self {
    case .stderr: call.stderrPath
    case .stdout: call.stdoutPath
    case .result: call.resultPath
    }
  }
}

struct WorkspaceSubcallLog: Sendable {
  let id: UInt64
  let stream: WorkspaceSubcallStream
  let reset: Bool
  let text: String

  init(id: UInt64, stream: WorkspaceSubcallStream, reset: Bool, text: String) {
    self.id = id
    self.stream = stream
    self.reset = reset
    self.text = text
  }

  init?(_ borrowed: AnyoneSubcallLog) {
    guard let stream = WorkspaceSubcallStream.allCases.first(where: { $0.code == borrowed.stream })
    else { return nil }
    self.init(
      id: borrowed.id, stream: stream, reset: borrowed.reset, text: copy(borrowed.text) ?? "")
  }
}

struct WorkspaceSubcallLogBuffer {
  enum Edit: Equatable {
    case replace(String)
    case append(String, droppingUTF16: Int)
  }

  static let capacity = 256 * 1024
  let id: UInt64
  private(set) var stream: WorkspaceSubcallStream?
  private(set) var text = ""
  private var accepting = false

  mutating func select(_ stream: WorkspaceSubcallStream?) {
    self.stream = stream
    text = ""
    accepting = false
  }

  mutating func begin() { accepting = stream != nil }

  mutating func receive(_ event: WorkspaceSubcallLog) -> Edit? {
    guard accepting, event.id == id, event.stream == stream else { return nil }
    if event.reset {
      text = String(event.text[Self.tailStart(event.text, keeping: Self.capacity)...])
      return .replace(text)
    }
    guard !event.text.isEmpty else { return nil }

    let appended = String(event.text[Self.tailStart(event.text, keeping: Self.capacity)...])
    let keep = max(0, Self.capacity - event.text.utf8.count)
    let start = Self.tailStart(text, keeping: keep)
    let dropped = text[..<start].utf16.count
    if dropped > 0 { text = String(text[start...]) }
    text.append(appended)
    return .append(appended, droppingUTF16: dropped)
  }

  private static func tailStart(_ text: String, keeping count: Int) -> String.Index {
    let bytes = text.utf8
    guard bytes.count > count else { return bytes.startIndex }
    var start = bytes.index(bytes.endIndex, offsetBy: -count)
    // A UTF-8 suffix can start inside a scalar.
    while start < bytes.endIndex, bytes[start] & 0xc0 == 0x80 {
      bytes.formIndex(after: &start)
    }
    return start
  }
}
