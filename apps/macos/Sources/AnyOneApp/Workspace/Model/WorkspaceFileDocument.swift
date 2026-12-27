import CAnyoneCore

enum WorkspaceFileIssue: Error, Equatable, Sendable {
  case changed, missing, unsafe, denied, conflict, binary, encoding, unavailable

  init(_ value: UInt32) {
    self =
      switch value {
      case AnyonePreviewChanged.rawValue: .changed
      case AnyonePreviewMissing.rawValue: .missing
      case AnyonePreviewUnsafe.rawValue: .unsafe
      case AnyonePreviewDenied.rawValue: .denied
      case AnyonePreviewConflict.rawValue: .conflict
      case AnyonePreviewBinary.rawValue: .binary
      case AnyonePreviewEncoding.rawValue: .encoding
      default: .unavailable
      }
  }

  var message: String {
    switch self {
    case .changed: "文件、分支或工作树已变化。请刷新后重新读取。"
    case .missing: "文件已移除或不在当前改动清单中。"
    case .unsafe: "仅能预览工作树内的普通文件，无法读取链接或特殊文件。"
    case .denied: "无权读取此文件。"
    case .conflict: "文件存在未解决的冲突，无法可靠显示差异。"
    case .binary: "二进制文件，无法显示文本预览。"
    case .encoding: "文件不是有效的 UTF-8 文本。"
    case .unavailable: "暂时无法读取文件或基准内容，请刷新后重试。"
    }
  }

  var permitsExternalCheck: Bool {
    switch self {
    case .binary, .encoding, .conflict: true
    case .changed, .missing, .unsafe, .denied, .unavailable: false
    }
  }
}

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

  // The callback owns the entire C document. Copy its bytes and line table
  // before dispatching to the main actor. Never put the body in a snapshot.
  static func decode(_ preview: AnyoneFilePreview, token: UInt64) -> Result<
    Self, WorkspaceFileIssue
  > {
    guard preview.issue == AnyonePreviewOK.rawValue else {
      return .failure(WorkspaceFileIssue(preview.issue))
    }
    guard token != 0, let mode = Mode(rawValue: preview.mode),
      (0...5000).contains(preview.line_count), preview.line_count == 0 || preview.lines != nil,
      preview.previous_len >= 0, preview.previous_len == 0 || preview.previous_path != nil
    else { return .failure(.unavailable) }
    let previous = preview.previous_path.map {
      Array(UnsafeBufferPointer(start: $0, count: preview.previous_len))
    }
    var rows: [Line] = []
    rows.reserveCapacity(preview.line_count)
    for line in UnsafeBufferPointer(start: preview.lines, count: preview.line_count) {
      guard let kind = LineKind(rawValue: line.kind), let text = copy(line.text) else {
        return .failure(.unavailable)
      }
      rows.append(.init(kind: kind, old: line.old_line, new: line.new_line, text: text))
    }
    return .success(
      Self(
        token: token, mode: mode, head: copy(preview.head), previousPath: previous,
        allowsDiff: preview.allows_diff, truncated: preview.truncated, lines: rows))
  }
}
