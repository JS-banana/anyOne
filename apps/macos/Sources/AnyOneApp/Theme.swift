import AppKit
import SwiftUI

/// One set of semantic colors for native views, SwiftUI and the layer-backed chrome.
enum Theme {
  struct Tone: Equatable, Sendable {
    let dark: UInt32
    let light: UInt32
    let native: NSColor
    var color: Color { Color(nsColor: native) }

    init(_ dark: UInt32, _ light: UInt32) {
      self.dark = dark
      self.light = light
      let night = Theme.solid(dark)
      let day = Theme.solid(light)
      native = NSColor(name: nil) { Theme.isDark($0) ? night : day }
    }

    static func == (lhs: Self, rhs: Self) -> Bool {
      lhs.dark == rhs.dark && lhs.light == rhs.light
    }
  }

  static func solid(_ rgb: UInt32) -> NSColor {
    NSColor(
      srgbRed: CGFloat(rgb >> 16 & 255) / 255, green: CGFloat(rgb >> 8 & 255) / 255,
      blue: CGFloat(rgb & 255) / 255, alpha: 1)
  }

  static func isDark(_ appearance: NSAppearance) -> Bool {
    appearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua
  }

  // Explicit high-contrast appearances in an offscreen window need not
  // change the desktop-wide SwiftUI accessibility setting.
  @MainActor static func contrast(_ environment: ColorSchemeContrast) -> ColorSchemeContrast {
    switch NSApp?.appearance?.name {
    case .accessibilityHighContrastAqua, .accessibilityHighContrastDarkAqua: .increased
    default: environment
    }
  }

  static let surface = Tone(0x1a1c24, 0xfcfcfe)
  static let panel = Tone(0x1f212b, 0xfafafd)
  static let banner = Tone(0x262b38, 0xe9eef8)
  static let separator = Tone(0x4f596b, 0xc3c9d4)
  static let popover = Tone(0x262933, 0xfafaff)
  static let pickerSide = Tone(0x191b24, 0xeff1f7)
  static let pickerBody = Tone(0x21232f, 0xfafafe)
  static let settingsSide = Tone(0x161825, 0xeeeff5)
  static let settingsBody = Tone(0x1c1e2b, 0xf8f9fd)
  static let settingsCard = Tone(0x252734, 0xedeff5)
  static let settingsField = Tone(0x32343e, 0xffffff)
  static let settingsSelection = Tone(0x3a455f, 0xd3e4fc)
  static let rowSelection = Tone(0x324562, 0xd5e6fc)
  static let projectLetter = Color(nsColor: solid(0x182031))
  static let projectAccents = [0x9bdcc5, 0x88c8fa, 0xe9aecf, 0xbca7fb, 0xf2bd92].map {
    Color(nsColor: solid($0))
  }

  static let neutral = Tone(0xa3b0c4, 0x55637b)
  static let muted = Tone(0x858c9c, 0x586174)
  static let amber = Tone(0xf4ac65, 0x935004)
  static let warning = Tone(0xf2cd77, 0x875300)
  static let running = Tone(0x78aaff, 0x225aa2)
  static let ready = Tone(0x9acb84, 0x267042)
  static let error = Tone(0xf38b89, 0xb01b32)
  static let highlight = Tone(0x6edbdd, 0x006c75)
  static let success = Tone(0x78dbaf, 0x147047)
  static let link = Tone(0x9cc9ff, 0x175aa6)
  static let connector = Tone(0x668ab5, 0x8b9eb8)
  static let trail = Tone(0x64fffa, 0x009594)
  static let tip = Tone(0xe8fffa, 0x00646f)
  static let branch = Tone(0xe0abc4, 0x724092)
  static let removal = Tone(0xf78fa8, 0xb62548)
  static let claude = Tone(0xf69b76, 0xa7451c)
  static let codex = Tone(0x8bddc6, 0x096b59)
  static let agy = Tone(0x8abaff, 0x1958a4)
  static let pi = Tone(0xc6aaff, 0x734198)
  static let shell = Tone(0xbac6d9, 0x49566b)
  static let testMarker = Tone(0xffc969, 0x7d4300)
  static let cpu = Tone(0xabcfff, 0x195794)
  static let memory = Tone(0xd1b5f0, 0x724191)
  static let metricsLabel = Tone(0x9ea3b0, 0x555d70)

  static let flatSidebar = Tone(0x151720, 0xf0f1f5)
  static let flatContent = Tone(0x1a1c27, 0xffffff)
  static let toolbar = [
    Tone(0x222736, 0xfafbfe), Tone(0x1e2130, 0xf7f8fc), Tone(0x222333, 0xfafbff),
  ].map(\.color)
  static let sidebar = [
    Tone(0x1b2030, 0xeff1f7), Tone(0x171924, 0xf2f3f8), Tone(0x181823, 0xeeeef6),
  ].map(\.color)
  static let sidebarGlow = Tone(0x759aff, 0x9dbaff)
  static let welcome = Tone(0x181a25, 0xfdfdff)
  static let welcomeGlow = Tone(0x637fee, 0xabc6ff)
  static let cornerGlow = Tone(0x764fcf, 0xd9c5ff)
}

/// A CGColor captures one appearance. Refresh only when AppKit changes it.
@MainActor
class ThemePane: NSView {
  private let fill: Theme.Tone
  var appearanceChanged: (() -> Void)?

  init(_ fill: Theme.Tone, frame: NSRect = .zero) {
    self.fill = fill
    super.init(frame: frame)
    wantsLayer = true
    updateColors()
  }

  required init?(coder: NSCoder) { nil }

  override func viewDidChangeEffectiveAppearance() {
    super.viewDidChangeEffectiveAppearance()
    updateColors()
    appearanceChanged?()
  }

  private func updateColors() {
    effectiveAppearance.performAsCurrentDrawingAppearance {
      layer?.backgroundColor = fill.native.cgColor
    }
  }
}
