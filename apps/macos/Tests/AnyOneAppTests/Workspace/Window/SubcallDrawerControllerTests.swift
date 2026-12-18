import CAnyoneCore
import Foundation
import Testing

@testable import AnyOneApp

@MainActor
struct SubcallDrawerControllerTests {
  @Test func repliesAndStopRetriesForAnEarlierSubscriptionAreIgnored() async throws {
    var commands: [WorkspaceRuntime.Command] = []
    var replies: [WorkspaceRuntime.Completion] = []
    let controller = SubcallDrawerController {
      { command, completion in
        commands.append(command)
        if let completion { replies.append(completion) }
      }
    }
    func stops() -> Int {
      commands.filter { if case .stopSubcallLog = $0 { true } else { false } }.count
    }
    let busy = WorkspaceError(status: UInt32(AnyoneQueueFull.rawValue))
    let call = WorkspaceSnapshot.Subcall.make(stdoutPath: "/tmp/out", stderrPath: "/tmp/err")
    controller.attach(WorkspaceSubcallDrawer(call: call, now: Date()))
    controller.followLog(.stderr)
    controller.followLog(.stdout)
    #expect(commands.count == 2 && stops() == 0)

    replies[0](.failure(.stopped))
    #expect(stops() == 0)
    replies[1](.failure(.stopped))
    #expect(stops() == 1)

    // A busy queue retries the stop for the current subscription only.
    replies[2](.failure(busy))
    // Other suites can hold the main thread for seconds; this only waits for the retry.
    try await poll(until: { stops() == 2 }, timeout: .seconds(10))
    replies[3](.failure(busy))
    controller.followLog(.stderr)
    // The main queue runs the dropped retry before this later marker.
    var observed = false
    DispatchQueue.main.asyncAfter(deadline: .now() + .milliseconds(250)) { observed = true }
    try await poll(until: { observed }, timeout: .seconds(10))
    withExtendedLifetime(controller) {
      #expect(stops() == 2 && commands.count == 5)
    }
  }
}
