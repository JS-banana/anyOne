import Foundation

struct LaunchOptions {
  enum Mode {
    case window
    case report(URL)
    case snapshot(URL, NSSize)
  }

  let mode: Mode

  init?(_ args: [String]) {
    switch args.first {
    case nil:
      mode = .window
    case "--startup-report" where args.count == 2:
      guard !args[1].isEmpty else { return nil }
      mode = .report(URL(filePath: args[1], directoryHint: .notDirectory))
    case "--snapshot-ui":
      guard args.count == 3 || args.count == 5, args[1] == "--out", !args[2].isEmpty else {
        return nil
      }
      var size = NSSize(width: 1440, height: 900)
      if args.count == 5 {
        let parts = args[4].split(separator: "x", omittingEmptySubsequences: false)
        guard args[3] == "--size", parts.count == 2,
          let width = Int(parts[0]), let height = Int(parts[1]),
          (1...4096).contains(width), (1...4096).contains(height)
        else { return nil }
        size = NSSize(width: width, height: height)
      }
      mode = .snapshot(URL(filePath: args[2], directoryHint: .notDirectory), size)
    default:
      return nil
    }
  }
}

struct StartupReport: Encodable, Sendable {
  let firstFrameMS: Double?
  let cacheHit: Bool
  let refreshMS: Double
  let refreshMode: String?
  let agents: [Agent]
  let selfcheck: Selfcheck

  enum CodingKeys: String, CodingKey {
    case firstFrameMS = "first_frame_ms"
    case cacheHit = "cache_hit"
    case refreshMS = "refresh_ms"
    case refreshMode = "refresh_mode"
    case agents, selfcheck
  }

  func encode(to encoder: any Encoder) throws {
    var values = encoder.container(keyedBy: CodingKeys.self)
    try values.encode(firstFrameMS, forKey: .firstFrameMS)
    try values.encode(cacheHit, forKey: .cacheHit)
    try values.encode(refreshMS, forKey: .refreshMS)
    try values.encode(refreshMode, forKey: .refreshMode)
    try values.encode(agents, forKey: .agents)
    try values.encode(selfcheck, forKey: .selfcheck)
  }

  static func processStart() -> TimeInterval? {
    var name: [Int32] = [CTL_KERN, KERN_PROC, KERN_PROC_PID, getpid()]
    var info = kinfo_proc()
    var size = MemoryLayout<kinfo_proc>.size
    guard sysctl(&name, u_int(name.count), &info, &size, nil, 0) == 0,
      size == MemoryLayout<kinfo_proc>.size
    else { return nil }
    let start = info.kp_proc.p_un.__p_starttime
    return Double(start.tv_sec) + Double(start.tv_usec) / 1_000_000
  }
}
