import os

/// The only place that creates loggers and signposters. Subsystem is the bundle
/// identifier; categories are named after the module that logs.
enum Log {
  static let subsystem = "dev.anyone.app"

  static let profileSettings = Logger(subsystem: subsystem, category: "ProfileSettings")
  static let terminalDisplayLink = Logger(subsystem: subsystem, category: "TerminalDisplayLink")
  static let terminalInput = Logger(subsystem: subsystem, category: "TerminalInput")

  static let terminalSignposter = OSSignposter(subsystem: subsystem, category: "Terminal")
}
