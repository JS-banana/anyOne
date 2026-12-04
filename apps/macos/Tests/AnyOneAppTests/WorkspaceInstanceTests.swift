import Foundation
import Testing

@testable import AnyOneApp

struct WorkspaceInstanceTests {
  @Test func selectsAnExistingProcessWithTheSameBundleID() {
    let id = "com.example.anyone"
    let now = Date(timeIntervalSince1970: 10)
    #expect(existingInstance(bundleID: id, ownPID: 42, candidates: [(42, id, now)]) == nil)
    let candidates: [(pid_t, String?, Date?)] = [
      (2, nil, .distantPast),
      (10, "com.example.other", .distantPast),
      (42, id, now),
      (100, id, nil),
      (55, id, now.addingTimeInterval(-1)),
      (36, id, now.addingTimeInterval(-2)),
    ]
    #expect(existingInstance(bundleID: id, ownPID: 42, candidates: candidates) == 36)
  }
}
