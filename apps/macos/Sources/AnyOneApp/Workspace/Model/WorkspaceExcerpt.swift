import CAnyoneCore
import Foundation

/// A delivery for one explicitly opened panel. The snapshot carries only
/// Session.canExcerpt. No message field is persisted or sent to diagnostics.
enum WorkspaceExcerpt: Equatable, Sendable {
  struct Turn: Equatable, Sendable {
    let date: Date?
    let prompt: String
    let reply: String?
  }
  case ready([Turn])
  case missing, denied, changed, invalid, tooLong, unavailable

  init(_ borrowed: AnyoneExcerpt) {
    switch borrowed.status {
    case AnyoneExcerptReady.rawValue:
      guard (0...3).contains(borrowed.count), borrowed.count == 0 || borrowed.turns != nil else {
        self = .invalid
        return
      }
      var turns = [Turn]()
      for turn in UnsafeBufferPointer(start: borrowed.turns, count: borrowed.count) {
        let reply = Self.text(turn.reply)
        guard let prompt = Self.text(turn.prompt), turn.reply.len == 0 || reply != nil
        else {
          self = .invalid
          return
        }
        let date = turn.time_ms > 0 ? Date(timeIntervalSince1970: Double(turn.time_ms) / 1000) : nil
        turns.append(Turn(date: date, prompt: prompt, reply: reply))
      }
      self = .ready(turns)
    case AnyoneExcerptMissing.rawValue: self = .missing
    case AnyoneExcerptDenied.rawValue: self = .denied
    case AnyoneExcerptChanged.rawValue: self = .changed
    case AnyoneExcerptInvalid.rawValue: self = .invalid
    case AnyoneExcerptTooLong.rawValue: self = .tooLong
    default: self = .unavailable
    }
  }

  private static func text(_ value: AnyoneText) -> String? {
    guard let bytes = value.ptr, (1...32_768).contains(value.len) else { return nil }
    return String(bytes: UnsafeBufferPointer(start: bytes, count: value.len), encoding: .utf8)
  }
}
