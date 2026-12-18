import CAnyoneCore
import os

/// The only place that creates loggers and signposters. Subsystem is the bundle
/// identifier; categories are named after the module that logs.
enum Log {
  static let subsystem = "dev.anyone.app"

  static let core = Logger(subsystem: subsystem, category: "Core")
  static let profileSettings = Logger(subsystem: subsystem, category: "ProfileSettings")
  static let terminalDisplayLink = Logger(subsystem: subsystem, category: "TerminalDisplayLink")
  static let terminalInput = Logger(subsystem: subsystem, category: "TerminalInput")

  static let terminalSignposter = OSSignposter(subsystem: subsystem, category: "Terminal")

  /// Writes core diagnostics to the unified log from whichever core thread
  /// reports them. The core builds each line from a stage, an error class and
  /// an errno only (03 §10), so the text is public.
  static func receiveCoreDiagnostics() {
    anyone_set_diagnostic_handler { isError, text in
      guard let message = copy(text) else { return }
      if isError {
        Log.core.error("\(message, privacy: .public)")
      } else {
        Log.core.notice("\(message, privacy: .public)")
      }
    }
  }
}
