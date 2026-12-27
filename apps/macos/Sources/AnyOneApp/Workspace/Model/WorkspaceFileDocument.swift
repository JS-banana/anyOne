struct WorkspaceFileDocument: Equatable, Sendable {
  enum Mode: UInt32, Sendable {
    case diff = 0
    case source = 1
    case base = 2
  }

  enum LineKind: UInt32, Sendable {
    case text = 0
    case context = 1
    case added = 2
    case removed = 3
    case hunk = 4
    case note = 5
  }

  struct Line: Equatable, Sendable {
    let kind: LineKind
    // One-based file coordinates. Zero leaves that side of the gutter blank.
    let old: Int
    let new: Int
    let text: String
  }

  let token: UInt64
  let mode: Mode
  let head: String?
  let previousPath: [UInt8]?
  let allowsDiff: Bool
  let truncated: Bool
  let lines: [Line]
}
