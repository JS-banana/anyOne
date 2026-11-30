import CAnyoneCore
import Foundation

struct Agent: Encodable, Equatable, Sendable {
  let kind: String
  let path: String?
  let nodeOK: Bool

  var found: Bool { path != nil }

  enum CodingKeys: String, CodingKey {
    case kind, path, found
    case nodeOK = "node_ok"
  }

  func encode(to encoder: any Encoder) throws {
    var values = encoder.container(keyedBy: CodingKeys.self)
    try values.encode(kind, forKey: .kind)
    try values.encode(found, forKey: .found)
    try values.encode(path, forKey: .path)
    try values.encode(nodeOK, forKey: .nodeOK)
  }
}

struct Detection: Equatable, Sendable {
  let mode: String
  let agents: [Agent]
}

struct Selfcheck: Encodable, Equatable, Sendable {
  let version: String
  let vtCreated: Bool
  let vtWritten: Bool
  let vtReadbackOK: Bool

  enum CodingKeys: String, CodingKey {
    case version
    case vtCreated = "vt_created"
    case vtWritten = "vt_written"
    case vtReadbackOK = "vt_readback_ok"
  }
}

// All C-owned dynamic data is copied before free, on the calling thread.
enum Core {
  static func version() -> String { text(anyone_version()) }

  static func selfcheck() -> Selfcheck {
    let result = anyone_selfcheck()
    return Selfcheck(
      version: text(result.version), vtCreated: result.vt_created, vtWritten: result.vt_written,
      vtReadbackOK: result.vt_readback_ok)
  }

  static func readCache() -> Detection? { copy(anyone_cached_detection()) }

  static func refresh(budgetMS: UInt32) -> Detection? {
    copy(anyone_refresh_detection(budgetMS))
  }

  private static func copy(_ pointer: UnsafePointer<AnyoneDetection>?) -> Detection? {
    guard let pointer else { return nil }
    defer { anyone_detection_free(pointer) }
    let result = pointer.pointee
    let rows = UnsafeBufferPointer(start: result.agents, count: result.count)
    return Detection(
      mode: text(result.mode),
      agents: rows.map {
        Agent(kind: text($0.kind), path: $0.found ? text($0.path) : nil, nodeOK: $0.node_ok)
      })
  }

  private static func text(_ value: AnyoneText) -> String {
    String(decoding: UnsafeBufferPointer(start: value.ptr, count: value.len), as: UTF8.self)
  }
}
