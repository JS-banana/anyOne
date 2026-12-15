import AppKit
import CAnyoneCore

enum TerminalPalette: String, Codable, CaseIterable, Sendable {
  case midnight = "午夜"
  case ocean = "深海"
  case forest = "青松"
  case plum = "暮紫"
  case paper = "白纸"

  static var darkChoices: [Self] { allCases.filter { $0 != .paper } }

  var colors: AnyoneTerminalTheme {
    switch self {
    case .midnight: anyone_terminal_default_theme()
    case .ocean:
      AnyoneTerminalTheme(
        foreground: 0xd2e7f4, background: 0x101c30, cursor: 0x9de9fc, selection: 0x224d70,
        ansi: (
          0x233653, 0xff818e, 0x8ad9b4, 0xffda87, 0x8abbff, 0xc5a3ff, 0x66dae0, 0xc2d6ec,
          0x7389a8, 0xff9aa7, 0xacf3c5, 0xffe5a8, 0x9bcaff, 0xd6baff, 0x8ce9f4, 0xf7fbff
        ))
    case .forest:
      AnyoneTerminalTheme(
        foreground: 0xd4e6df, background: 0x11231f, cursor: 0xacedd7, selection: 0x205648,
        ansi: (
          0x263b36, 0xfa887c, 0x9ad47c, 0xebd68b, 0x89bcf5, 0xdaa0cd, 0x75d8c0, 0xc5d9d1,
          0x728e86, 0xffa39a, 0xb9ed98, 0xffe8ae, 0xa3d6ff, 0xf2bedf, 0xa4f4d7, 0xf0fff8
        ))
    case .plum:
      AnyoneTerminalTheme(
        foreground: 0xe5ddef, background: 0x251d30, cursor: 0xffd3e8, selection: 0x5b3a6d,
        ansi: (
          0x392f48, 0xff829d, 0xa7da89, 0xf5cd7f, 0x97b8fc, 0xea9cf8, 0x78d4d9, 0xd8cce7,
          0x94869d, 0xffadc4, 0xc3fba9, 0xffdfac, 0xb0ceff, 0xf8bfff, 0x99e6e1, 0xfff7ff
        ))
    case .paper:
      AnyoneTerminalTheme(
        foreground: 0x242734, background: 0xfcfcfe, cursor: 0x1d212e, selection: 0xc4dcff,
        ansi: (
          0x232838, 0xb52542, 0x217544, 0x8a570d, 0x255ab6, 0x864093, 0x096e78, 0x555e6e,
          0x60677c, 0xc12a3e, 0x14773d, 0x845c00, 0x1d52ae, 0x8a3a98, 0x037278, 0x687183
        ))
    }
  }
}

struct TerminalStyle: Equatable, Sendable {
  var palette: TerminalPalette = .midnight
  var increasedContrast = false

  var colors: AnyoneTerminalTheme {
    var value = palette.colors
    if increasedContrast {
      let light = palette == .paper
      value.foreground = light ? 0x11131a : 0xffffff
      value.background = light ? 0xffffff : 0x101119
      value.cursor = value.foreground
    }
    return value
  }

  @discardableResult
  func apply(to runtime: TerminalRuntime) -> Bool {
    anyone_runtime_set_theme(runtime.raw, colors) == AnyoneOk.rawValue
  }
}

enum SnapshotAppearance: String, Sendable, CaseIterable {
  case dark, light
  case darkContrast = "dark-contrast"
  case lightContrast = "light-contrast"

  var native: NSAppearance? {
    let name: NSAppearance.Name =
      switch self {
      case .dark: .darkAqua
      case .light: .aqua
      case .darkContrast: .accessibilityHighContrastDarkAqua
      case .lightContrast: .accessibilityHighContrastAqua
      }
    return NSAppearance(named: name)
  }

  var terminal: TerminalStyle {
    TerminalStyle(
      palette: self == .light || self == .lightContrast ? .paper : .midnight,
      increasedContrast: self == .lightContrast || self == .darkContrast)
  }
}
