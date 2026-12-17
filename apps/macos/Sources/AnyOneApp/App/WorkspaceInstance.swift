import CAnyoneCore
import Foundation

/// One identity for every window and sheet in this process. Show the PID
/// instead of a path so even two homes with the same basename are distinct.
enum WorkspaceInstance: Equatable, Sendable {
  case standard
  case isolated(pid_t)

  static let current: Self = anyone_uses_custom_home() ? .isolated(getpid()) : .standard

  var marker: String? {
    guard case .isolated(let pid) = self else { return nil }
    return "测试实例 \(pid)"
  }

  func title(_ text: String) -> String {
    guard let marker else { return text }
    return "\(marker) · \(text)"
  }

  func activationTarget(
    ownPID: pid_t, candidates: [pid_t], hasOpenLock: (pid_t) -> Bool
  ) -> pid_t? {
    guard self == .standard else { return nil }
    let matches = candidates.filter { $0 > 0 && $0 != ownPID && hasOpenLock($0) }
    return matches.count == 1 ? matches.first : nil
  }
}
