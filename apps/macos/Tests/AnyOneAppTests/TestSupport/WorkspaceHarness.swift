import AppKit
import CAnyoneCore
import Darwin
import Foundation
import Testing

@testable import AnyOneApp

@MainActor func withDaemonHome(_ run: (URL) async throws -> Void) async throws {
  let home = URL(fileURLWithPath: "/tmp").appendingPathComponent("anyone-\(UUID().uuidString)")
  let result: Result<Void, any Error>
  do {
    try await Task.detached {
      try FileManager.default.createDirectory(
        at: home, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
    }.value
    try await run(home)
    result = .success(())
  } catch {
    result = .failure(error)
  }
  await Task.detached { removeDaemonHome(home) }.value
  try result.get()
}

// The expected identity and hello must describe the same executable file.
func copyDaemonExecutable(into home: URL) throws -> URL {
  // Same target directory and configuration the package manifest links against.
  var package = URL(fileURLWithPath: #filePath)
  let manifest = { package.appendingPathComponent("Package.swift").path }
  while !FileManager.default.fileExists(atPath: manifest()) {
    try #require(package.path != "/")
    package.deleteLastPathComponent()
  }
  let target =
    ProcessInfo.processInfo.environment["ANYONE_RUST_TARGET"]
    .map { URL(fileURLWithPath: $0) }
    ?? package.appendingPathComponent("../../target")
  let binary = target.appendingPathComponent("release/anyoned")
  try #require(FileManager.default.isExecutableFile(atPath: binary.path))
  let executable = home.appendingPathComponent("anyoned-test")
  try FileManager.default.copyItem(at: binary, to: executable)
  return executable
}

// Check that the socket peer really runs this test's copy before signaling it.
func fixtureDaemonToken(in home: URL) -> audit_token_t? {
  let path = home.appendingPathComponent("run/anyoned.sock").path
  let bytes = Array(path.utf8CString)
  var address = sockaddr_un()
  guard bytes.count <= MemoryLayout.size(ofValue: address.sun_path) else { return nil }
  address.sun_family = sa_family_t(AF_UNIX)
  address.sun_len = UInt8(MemoryLayout<sockaddr_un>.size)
  withUnsafeMutableBytes(of: &address.sun_path) { destination in
    bytes.withUnsafeBytes { destination.copyMemory(from: $0) }
  }
  let fd = socket(AF_UNIX, SOCK_STREAM, 0)
  guard fd >= 0 else { return nil }
  defer { close(fd) }
  let connected = withUnsafePointer(to: &address) {
    $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
      connect(fd, $0, socklen_t(MemoryLayout<sockaddr_un>.size))
    }
  }
  guard connected == 0 else { return nil }
  var pid: pid_t = 0
  var size = socklen_t(MemoryLayout<pid_t>.size)
  guard getsockopt(fd, SOL_LOCAL, LOCAL_PEERPID, &pid, &size) == 0, pid > 1 else { return nil }
  var token = audit_token_t()
  size = socklen_t(MemoryLayout<audit_token_t>.size)
  guard getsockopt(fd, SOL_LOCAL, LOCAL_PEERTOKEN, &token, &size) == 0,
    size == MemoryLayout<audit_token_t>.size, token.val.5 == UInt32(pid)
  else { return nil }
  // Darwin sys/proc_info.h defines PROC_PIDPATHINFO_MAXSIZE as 4 * MAXPATHLEN.
  let capacity = 4 * Int(MAXPATHLEN)
  var executable = [UInt8](repeating: 0, count: capacity)
  guard proc_pidpath(pid, &executable, UInt32(capacity)) > 0 else { return nil }
  let actual = String(decoding: executable.prefix { $0 != 0 }, as: UTF8.self)
  let expected = home.appendingPathComponent("anyoned-test").path
  guard let resolved = realpath(expected, nil) else { return nil }
  defer { free(resolved) }
  return actual == String(cString: resolved) ? token : nil
}

func makeExecutable(
  _ script: String, in home: URL, name: String = "start-daemon"
) throws -> URL {
  let wrapper = home.appendingPathComponent(name)
  try script.write(to: wrapper, atomically: false, encoding: .utf8)
  try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: wrapper.path)
  return wrapper
}

func readPID(_ path: URL) -> pid_t? {
  guard let text = try? String(contentsOf: path, encoding: .utf8),
    let pid = pid_t(text.trimmingCharacters(in: .whitespacesAndNewlines)), pid > 1
  else { return nil }
  return pid
}

func removeDaemonHome(_ home: URL) {
  if var token = fixtureDaemonToken(in: home) {
    #expect(proc_signal_with_audittoken(&token, SIGTERM) == 0)
    let pid = pid_t(token.val.5)
    _ = pollOnWorker(
      until: { kill(pid, 0) == -1 && errno == ESRCH },
      timeout: .seconds(5), interval: 0.01)
  }
  try? FileManager.default.removeItem(at: home)
}

func workspaceFixtures(in home: URL, claude: String? = nil, withDaemon: Bool = true) throws -> (
  URL?, URL, URL
) {
  let daemon = withDaemon ? try copyDaemonExecutable(into: home) : nil
  let shell = try makeExecutable(
    #"""
    #!/bin/sh
    /bin/stty raw -echo
    printf '\033[?1004;1003;1006h\033[>10u%s' "${PWD##*/}"
    exec /usr/bin/tee "$PWD/input-log"
    """#, in: home, name: "fake-shell")
  if let claude { _ = try makeExecutable(claude, in: home, name: "claude") }
  let variables = [
    ["PATH", home.path + ":/usr/bin:/bin"], ["HOME", home.path], ["SHELL", shell.path],
    ["GIT_CONFIG_GLOBAL", "/dev/null"], ["GIT_CONFIG_NOSYSTEM", "1"],
  ]
  // Match env.rs's Vec<(OsString, OsString)> cache representation.
  let cache = try JSONSerialization.data(withJSONObject: [
    "mode": "-lc", "variables": variables.map { $0.map { ["Unix": Array($0.utf8)] } },
  ])
  try #require(
    FileManager.default.createFile(
      atPath: home.appendingPathComponent("env-cache.json").path, contents: cache,
      attributes: [.posixPermissions: 0o600]))
  let project = home.appendingPathComponent("项目")
  let secondCWD = project.appendingPathComponent("second-directory")
  try FileManager.default.createDirectory(at: secondCWD, withIntermediateDirectories: true)
  return (daemon, project, secondCWD)
}

@MainActor func withWorkspaceWindow(
  connectWindow: Bool = true, withDaemon: Bool = true,
  claude: String? = nil,
  nativeWindow: WorkspaceWindow? = nil,
  _ run: (
    MainWindow, WorkspaceRuntime, WorkspaceSnapshot.Project, WorkspaceSnapshot.Profile, URL
  ) async throws -> Void
) async throws {
  try await withDaemonHome { home in
    let fixtures = await onUtility {
      Result { try workspaceFixtures(in: home, claude: claude, withDaemon: withDaemon) }
    }
    let (daemon, directory, cwd) = try fixtures.get()
    let workspace = try await WorkspaceRuntime.open(
      home: home, daemonURL: daemon, refreshEnvironment: false)
    _ = NSApplication.shared
    let window = MainWindow(size: NSSize(width: 900, height: 600), nativeWindow: nativeWindow)
    if connectWindow { window.connect(workspace) }
    let result: Result<Void, any Error>
    do {
      let added = try await submit(.addProject(directory.path), to: workspace)
      guard case .project(let id) = added else { throw WorkspaceTestError.unexpectedOutcome }
      let project = try #require(workspace.snapshot?.projects.first { $0.id == id })
      let profile = try #require(workspace.snapshot?.profiles.first { $0.agentKind == "shell" })
      try await run(window, workspace, project, profile, cwd)
      result = .success(())
    } catch {
      result = .failure(error)
    }
    await window.stop()
    await workspace.shutdown()
    window.window.close()
    try result.get()
  }
}

@MainActor func submit(
  _ command: WorkspaceRuntime.Command, to workspace: WorkspaceRuntime
)
  async throws -> WorkspaceOutcome
{
  let result = await withCheckedContinuation { done in
    workspace.submit(command) { done.resume(returning: $0) }
  }
  return try result.get()
}
