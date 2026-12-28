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

    // Enqueue a marker after the 100 ms retry on the same queue. Other suites
    // can keep the main actor busy past a wall-clock polling deadline.
    func waitPastRetry() async {
      await withCheckedContinuation { done in
        DispatchQueue.main.asyncAfter(deadline: .now() + .milliseconds(250)) { done.resume() }
      }
    }

    // A busy queue retries the stop for the current subscription only.
    replies[2](.failure(busy))
    await waitPastRetry()
    try #require(stops() == 2 && replies.count == 4)
    replies[3](.failure(busy))
    controller.followLog(.stderr)
    await waitPastRetry()
    withExtendedLifetime(controller) {
      #expect(stops() == 2 && commands.count == 5)
    }
  }
}
