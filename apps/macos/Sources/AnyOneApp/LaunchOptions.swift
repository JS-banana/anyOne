import Foundation

struct LaunchOptions {
  enum Mode {
    case window
    case report(URL)
    case snapshot(UISnapshot)
    case fixture(TerminalFixture)
    case run([String], cwd: String?)
    case sessions
    case attach(String)
  }

  struct InvalidArguments: Error {
    let reason: String
    var diagnostic: String { "anyOne: \(reason)\n\(LaunchOptions.usage)\n" }
  }

  static let usage = #"""
    用法：
      anyOne [--startup-report <path>]
      anyOne --snapshot-ui --out <png> [--size <width>x<height>] [--appearance <模式>]
      anyOne --render-fixture <bytes> --cols <n> --rows <n> --out <png> [--scale <n>] [--font-size <pt>] [--appearance <模式>]
      模式可选 dark、light、dark-contrast、light-contrast
      anyOne --run [--cwd <绝对路径>] <绝对程序路径> [参数…]
      anyOne --sessions
      anyOne --attach <uuid>
    例如：anyOne --run "$(whence -p claude)"
    """#

  let mode: Mode

  private static func appearance(_ raw: String) throws(InvalidArguments) -> SnapshotAppearance {
    guard let mode = SnapshotAppearance(rawValue: raw) else {
      throw InvalidArguments(reason: "--appearance 需要 dark、light、dark-contrast 或 light-contrast")
    }
    return mode
  }

  init(_ args: [String]) throws(InvalidArguments) {
    switch args.first {
    case nil:
      mode = .window
    case "--startup-report":
      guard args.count == 2, !args[1].isEmpty else {
        throw InvalidArguments(reason: "--startup-report 需要一个输出路径")
      }
      mode = .report(URL(filePath: args[1], directoryHint: .notDirectory))
    case "--snapshot-ui":
      guard [3, 5, 7].contains(args.count), args[1] == "--out", !args[2].isEmpty else {
        throw InvalidArguments(reason: "--snapshot-ui 需要 --out <png>，可附加 --size 和 --appearance")
      }
      var size: NSSize?
      var appearance: SnapshotAppearance?
      for index in stride(from: 3, to: args.count, by: 2) {
        let raw = args[index + 1]
        switch args[index] {
        case "--size" where size == nil:
          let parts = raw.split(separator: "x", omittingEmptySubsequences: false)
          guard parts.count == 2, let width = Int(parts[0]), let height = Int(parts[1]),
            (1...4096).contains(width), (1...4096).contains(height)
          else { throw InvalidArguments(reason: "--size 需要 1 至 4096 的宽和高，格式为 widthxheight") }
          size = NSSize(width: width, height: height)
        case "--appearance" where appearance == nil:
          appearance = try Self.appearance(raw)
        default: throw InvalidArguments(reason: "无效或重复的界面截图选项")
        }
      }
      mode = .snapshot(
        UISnapshot(
          output: URL(filePath: args[2], directoryHint: .notDirectory),
          size: size ?? NSSize(width: 1440, height: 900), appearance: appearance ?? .dark))
    case "--run":
      var argv = args.dropFirst()
      var cwd: String?
      if argv.first == "--cwd" {
        argv = argv.dropFirst()
        guard let path = argv.first else { throw InvalidArguments(reason: "--cwd 缺少路径") }
        guard path.hasPrefix("/") else {
          throw InvalidArguments(reason: "工作目录必须是绝对路径，收到的是：\(path)")
        }
        cwd = path
        argv = argv.dropFirst()
      }
      guard let program = argv.first, !program.isEmpty else {
        throw InvalidArguments(reason: "--run 缺少程序路径")
      }
      guard program.hasPrefix("/") else {
        throw InvalidArguments(reason: "程序必须是绝对路径，收到的是：\(program)")
      }
      mode = .run(Array(argv), cwd: cwd)
    case "--sessions":
      guard args.count == 1 else { throw InvalidArguments(reason: "--sessions 不接受参数") }
      mode = .sessions
    case "--attach":
      guard args.count == 2 else { throw InvalidArguments(reason: "--attach 需要一个 UUID") }
      guard args[1].utf8.count == 36, let uuid = UUID(uuidString: args[1]) else {
        throw InvalidArguments(reason: "UUID 格式无效：\(args[1])")
      }
      mode = .attach(uuid.uuidString.lowercased())
    case "--render-fixture":
      guard [8, 10, 12, 14].contains(args.count), !args[1].isEmpty, !args[7].isEmpty,
        args[2] == "--cols", let cols = UInt16(args[3]), cols > 0,
        args[4] == "--rows", let rows = UInt16(args[5]), rows > 0, args[6] == "--out"
      else {
        throw InvalidArguments(reason: "--render-fixture 需要输入路径、正数 --cols 和 --rows，以及 --out <png>")
      }
      var scale: Double?
      var fontSize: TerminalFontSize?
      var appearance: SnapshotAppearance?
      for index in stride(from: 8, to: args.count, by: 2) {
        let raw = args[index + 1]
        switch args[index] {
        case "--appearance" where appearance == nil:
          appearance = try Self.appearance(raw)
        case "--scale" where scale == nil:
          guard let value = Double(raw), (1...4).contains(value) else {
            throw InvalidArguments(reason: "--scale 必须是 1 至 4 的数值")
          }
          scale = value
        case "--font-size" where fontSize == nil:
          guard let value = Int(raw), TerminalFontSize.range.contains(value) else {
            throw InvalidArguments(reason: "--font-size 必须是 9 至 32 的整数")
          }
          fontSize = TerminalFontSize(value)
        default:
          throw InvalidArguments(reason: "无效或重复的渲染选项")
        }
      }
      mode = .fixture(
        TerminalFixture(
          source: URL(filePath: args[1], directoryHint: .notDirectory),
          output: URL(filePath: args[7], directoryHint: .notDirectory),
          grid: TerminalGrid(cols: cols, rows: rows), scale: scale ?? 2,
          fontSize: fontSize ?? .standard, style: (appearance ?? .dark).terminal))
    case let argument?:
      throw InvalidArguments(reason: "无法识别的参数：\(argument)")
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
