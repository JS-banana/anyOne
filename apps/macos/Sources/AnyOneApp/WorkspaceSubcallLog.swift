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

  init?(code: UInt32) {
    guard let stream = Self.allCases.first(where: { $0.code == code }) else { return nil }
    self = stream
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
  enum StopReason: Equatable, Sendable {
    case fileReplaced, unknown
  }

  let id: UInt64
  let stream: WorkspaceSubcallStream
  let reset: Bool
  let text: String
  let stopReason: StopReason?

  init(
    id: UInt64, stream: WorkspaceSubcallStream, reset: Bool, text: String,
    stopReason: StopReason? = nil
  ) {
    self.id = id
    self.stream = stream
    self.reset = reset
    self.text = text
    self.stopReason = stopReason
  }

  init?(_ borrowed: AnyoneSubcallLog) {
    guard let stream = WorkspaceSubcallStream(code: borrowed.stream) else { return nil }
    let stopReason: StopReason? =
      switch borrowed.stop_reason {
      case AnyoneSubcallLogFollowing.rawValue: nil
      case AnyoneSubcallLogFileReplaced.rawValue: .fileReplaced
      default: .unknown
      }
    self.init(
      id: borrowed.id, stream: stream, reset: borrowed.reset, text: copy(borrowed.text) ?? "",
      stopReason: stopReason)
  }
}

struct WorkspaceSubcallLogBuffer {
  enum Edit: Equatable {
    case replace(String)
    case append(String, droppingUTF16: Int)
    case stopped(WorkspaceSubcallLog.StopReason)
  }

  private enum Reception { case pending, following, stopped }

  static let capacity = 256 * 1024
  let id: UInt64
  private(set) var stream: WorkspaceSubcallStream?
  private(set) var text = ""
  private var reception = Reception.pending

  mutating func select(_ stream: WorkspaceSubcallStream?) {
    self.stream = stream
    text = ""
    reception = .pending
  }

  mutating func begin() {
    if reception == .pending, stream != nil { reception = .following }
  }

  mutating func receive(_ event: WorkspaceSubcallLog) -> Edit? {
    guard reception == .following, event.id == id, event.stream == stream else { return nil }
    if let reason = event.stopReason {
      reception = .stopped
      return .stopped(reason)
    }
    guard event.reset || !event.text.isEmpty else { return nil }
    let received = event.reset ? event.text : text + event.text
    let start = Self.tailStart(received)
    let kept = String(received[start...])
    if event.reset {
      text = kept
      return .replace(text)
    }
    let previousLength = text.utf16.count
    let dropped = received[..<start].utf16.count
    text = kept
    // The line boundary can fall in either the old text or the new chunk.
    return .append(
      dropped <= previousLength ? event.text : kept,
      droppingUTF16: min(dropped, previousLength))
  }

  private static func tailStart(_ text: String) -> String.Index {
    let bytes = text.utf8
    guard bytes.count > capacity else { return bytes.startIndex }
    var start = bytes.index(bytes.endIndex, offsetBy: -capacity)
    if bytes[bytes.index(before: start)] == 0x0a { return start }
    let limit = bytes.index(start, offsetBy: 4_096, limitedBy: bytes.endIndex) ?? bytes.endIndex
    if let newline = bytes[start..<limit].firstIndex(of: 0x0a) {
      return bytes.index(after: newline)
    }
    // A UTF-8 suffix can start inside a scalar.
    while start < bytes.endIndex, bytes[start] & 0xc0 == 0x80 {
      bytes.formIndex(after: &start)
    }
    return start
  }
}
