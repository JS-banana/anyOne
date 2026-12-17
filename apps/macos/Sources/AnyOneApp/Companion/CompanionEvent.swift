import CAnyoneCore
import Foundation

/// An edge from the state thread. Resolve the quota in the *same* borrowed
/// snapshot. A later snapshot may contain accounts in a different order.
enum CompanionEvent: Equatable, Sendable {
  case waiting(UUID)
  case finished(UUID, UInt64)
  case stalled(UUID, UInt64)
  case low(WorkspaceSnapshot.Quota)
  case rest
  case recap(UInt32)

  init?(_ raw: AnyoneCompanionSnapshot, quotas: [WorkspaceSnapshot.Quota]) {
    let id = UUID(uuid: raw.session.bytes)
    switch raw.kind {
    case AnyoneCompanionWaiting.rawValue: self = .waiting(id)
    case AnyoneCompanionFinished.rawValue: self = .finished(id, raw.elapsed_seconds)
    case AnyoneCompanionStalled.rawValue: self = .stalled(id, raw.subcall_id)
    case AnyoneCompanionLowQuota.rawValue where quotas.indices.contains(raw.quota_index):
      self = .low(quotas[raw.quota_index])
    case AnyoneCompanionBreak.rawValue: self = .rest
    case AnyoneCompanionRecap.rawValue: self = .recap(raw.recap_day)
    default: return nil
    }
  }
}
