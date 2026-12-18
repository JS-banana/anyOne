import Foundation

enum WorkspaceTestError: Error { case timeout, unexpectedOutcome }

@MainActor
func poll(
  until check: () async throws -> Bool, timeout: Duration = .seconds(5),
  interval: Duration = .milliseconds(5)
) async throws {
  let deadline = ContinuousClock.now + timeout
  while try await !check() {
    guard ContinuousClock.now < deadline else { throw WorkspaceTestError.timeout }
    try await Task.sleep(for: interval)
  }
}

// Synchronous IO checks run only inside onUtility / detached tasks.
func pollOnWorker(
  until check: () -> Bool, timeout: Duration = .seconds(3), interval: TimeInterval = 0.005
) -> Bool {
  precondition(!Thread.isMainThread)
  let deadline = ContinuousClock.now + timeout
  repeat {
    if check() { return true }
    Thread.sleep(forTimeInterval: interval)
  } while ContinuousClock.now < deadline
  return false
}
