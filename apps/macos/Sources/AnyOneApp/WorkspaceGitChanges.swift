import CAnyoneCore
import Foundation

private func lineChanges(added: UInt64, removed: UInt64) -> [String] {
  [
    added > 0 ? "增加 \(added) 行" : nil,
    removed > 0 ? "删除 \(removed) 行" : nil,
  ].compactMap { $0 }
}

struct WorkspaceGitSummary: Equatable, Sendable {
  var state: UInt32 = AnyoneGitUnknown.rawValue
  var branch: String? = nil
  var changedFiles = 0
  var added: UInt64 = 0
  var removed: UInt64 = 0

  var isReady: Bool { state == AnyoneGitReady.rawValue }
  var showsChanges: Bool { isReady && changedFiles > 0 }
  var accessibilityValue: String {
    (["\(changedFiles) 个文件改动"] + lineChanges(added: added, removed: removed))
      .joined(separator: "，")
  }
}

extension WorkspaceGitSummary {
  init(_ project: AnyoneProjectSnapshot) {
    self.init(
      state: project.git_state, branch: copy(project.branch), changedFiles: project.changed_files,
      added: project.lines_added, removed: project.lines_removed)
  }
}

struct WorkspaceGitChanges: Equatable, Sendable {
  struct File: Equatable, Identifiable, Sendable {
    let path: [UInt8]
    let kind: UInt32
    let added: UInt64
    let removed: UInt64
    var binary = false
    var available = true

    var id: [UInt8] { path }
    var displayPath: String {
      String(decoding: path, as: UTF8.self)
        .replacingOccurrences(of: "\\", with: "\\\\")
        .replacingOccurrences(of: "\n", with: "\\n")
        .replacingOccurrences(of: "\r", with: "\\r")
        .replacingOccurrences(of: "\t", with: "\\t")
    }

    var status: (letter: String, accessibility: String) {
      switch kind {
      case AnyoneGitAdded.rawValue: ("A", "新增")
      case AnyoneGitCopied.rawValue: ("C", "复制")
      case AnyoneGitDeleted.rawValue: ("D", "删除")
      case AnyoneGitModified.rawValue: ("M", "修改")
      case AnyoneGitRenamed.rawValue: ("R", "改名")
      case AnyoneGitConflicted.rawValue: ("U", "冲突")
      default: ("?", "未跟踪")
      }
    }

    private var isUntracked: Bool { kind == AnyoneGitUntracked.rawValue }

    var lineCountPlaceholder: String? {
      if isUntracked { return "—" }
      return binary ? "–" : nil
    }

    var accessibilityLineCounts: String {
      if isUntracked { return "未统计行数" }
      if binary { return "二进制文件" }
      return lineChanges(added: added, removed: removed).joined(separator: "，")
    }

    func url(in root: String) -> URL {
      let base = URL(fileURLWithPath: root, isDirectory: true)
      let terminated = (path + [0]).map { CChar(bitPattern: $0) }
      return terminated.withUnsafeBufferPointer {
        URL(
          fileURLWithFileSystemRepresentation: $0.baseAddress!, isDirectory: false, relativeTo: base
        )
      }
    }
  }

  let files: [File]
  let total: Int
  var omitted: Int { max(0, total - files.count) }
}

extension WorkspaceGitChanges {
  init(_ list: AnyoneGitChangeList) {
    files = UnsafeBufferPointer(start: list.files, count: list.file_count).map { file in
      File(
        path: Array(UnsafeBufferPointer(start: file.path, count: file.path_len)),
        kind: file.kind, added: file.lines_added, removed: file.lines_removed,
        binary: file.binary, available: file.available)
    }
    total = list.total_count
  }
}
