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
  var cwd: String?
  var worktree: String?
  var revision: UInt64 = 0
  var refreshing = false

  var isReady: Bool { state == AnyoneGitReady.rawValue }
  var failed: Bool { state == AnyoneGitFailed.rawValue }
  // Only a confirmed root checkout can omit the scope beside the project
  // name. Two sibling checkouts can share a last component or a display name.
  func scope(in root: String) -> String? {
    guard isReady else { return nil }
    guard let cwd else { return "项目根" }
    let path = worktree ?? cwd
    guard !path.utf8.elementsEqual(root.utf8) else { return nil }
    let leaf = (path as NSString).lastPathComponent
    let label =
      leaf == (root as NSString).lastPathComponent
      ? path.split(separator: "/").suffix(2).joined(separator: "/") : leaf
    return WorkspaceDirectory.display(label)
  }
  func matches(_ directory: WorkspaceDirectory) -> Bool {
    guard let cwd else { return directory.isRoot }
    return cwd.utf8.elementsEqual(directory.path.utf8)
  }
  var showsChanges: Bool { isReady && changedFiles > 0 }
  var accessibilityValue: String {
    (["\(changedFiles) 个文件改动"] + lineChanges(added: added, removed: removed))
      .joined(separator: "，")
  }
  var detail: String {
    if failed { return "读取失败，点按重试" }
    guard isReady else { return "正在核对工作树" }
    return accessibilityValue + (refreshing ? "，刷新中" : "")
  }
}

extension WorkspaceGitSummary {
  init(_ project: AnyoneProjectSnapshot) {
    self.init(
      state: project.git_state, branch: copy(project.branch), changedFiles: project.changed_files,
      added: project.lines_added, removed: project.lines_removed,
      cwd: copy(project.git_cwd), worktree: copy(project.worktree),
      revision: project.git_revision, refreshing: project.git_refreshing)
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
      WorkspaceDirectory.display(String(decoding: path, as: UTF8.self))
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
      if kind == AnyoneGitConflicted.rawValue { return "冲突" }
      if isUntracked { return "—" }
      return binary ? "二进制" : nil
    }

    var accessibilityLineCounts: String {
      if isUntracked || kind == AnyoneGitConflicted.rawValue { return "未统计行数" }
      if binary { return "二进制文件" }
      return lineChanges(added: added, removed: removed).joined(separator: "，")
    }

    func url(in root: String) -> URL? {
      // Foundation can substitute U+FFFD when a filename is not UTF-8.
      // Never open that different file on the user's behalf.
      let bytes = Array((root.hasSuffix("/") ? root : root + "/").utf8) + path
      let terminated = (bytes + [0]).map { CChar(bitPattern: $0) }
      let url = terminated.withUnsafeBufferPointer {
        URL(
          fileURLWithFileSystemRepresentation: $0.baseAddress!, isDirectory: false, relativeTo: nil
        )
      }
      return url.path.utf8.elementsEqual(bytes) ? url : nil
    }
  }

  let files: [File]
  let total: Int
  var revision: UInt64 = 0
  var cwd: String?
  var worktree: String?
  var branch: String?
  var hasHead = true
  var omitted: Int { max(0, total - files.count) }
}

extension WorkspaceGitChanges {
  init(_ list: AnyoneGitChangeList) {
    revision = list.revision
    cwd = copy(list.cwd)
    worktree = copy(list.worktree)
    branch = copy(list.branch)
    hasHead = list.has_head
    files = UnsafeBufferPointer(start: list.files, count: list.file_count).map { file in
      File(
        path: Array(UnsafeBufferPointer(start: file.path, count: file.path_len)),
        kind: file.kind, added: file.lines_added, removed: file.lines_removed,
        binary: file.binary, available: file.available)
    }
    total = list.total_count
  }
}
