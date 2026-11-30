import Foundation

struct WelcomeState {
  enum Phase: Equatable {
    case readingCache
    case cached
    case refreshing(fromCache: Bool)
    case refreshed(ms: Double, mode: String)
    case failed(fromCache: Bool)

    var text: String {
      switch self {
      case .readingCache: "读取缓存中…"
      case .cached: "来自缓存"
      case .refreshing(false): "刷新中…"
      case .refreshing(true): "来自缓存 · 刷新中…"
      case .refreshed(let ms, let mode):
        String(format: "已刷新（%.1f 秒，%@）", locale: Locale(identifier: "en_US_POSIX"), ms / 1000, mode)
      case .failed(false): "环境刷新失败"
      case .failed(true): "来自缓存 · 刷新失败"
      }
    }
  }

  static let kinds = ["claude", "codex", "agy", "pi"]
  private(set) var phase = Phase.readingCache
  private(set) var detection: Detection?

  mutating func read(_ cache: Detection?) {
    if let cache {
      detection = cache
      phase = .cached
    }
  }

  mutating func beginRefresh() {
    phase = .refreshing(fromCache: detection != nil)
  }

  mutating func finish(_ result: Detection?, ms: Double) {
    if let result {
      detection = result
      phase = .refreshed(ms: ms, mode: result.mode)
    } else {
      phase = .failed(fromCache: detection != nil)
    }
  }

  var rows: [String] {
    Self.kinds.map { kind in
      guard let agent = detection?.agents.first(where: { $0.kind == kind }) else {
        return "待识别"
      }
      let result = agent.path.map { "✓  \($0)" } ?? "未找到"
      guard kind == "codex" else { return result }
      return result + (agent.nodeOK ? "  ·  node 可用" : "  ·  node 未找到")
    }
  }
}
