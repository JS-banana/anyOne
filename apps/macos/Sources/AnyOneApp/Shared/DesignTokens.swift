import AppKit
import SwiftUI
import os

/// Single source of truth for surface planes, interactive fills, hairline
/// strokes, semantic tones, concentric radii, and sidebar tree geometry.
enum DesignTokens {
  private static let highContrastOverride = OSAllocatedUnfairLock<Bool?>(initialState: nil)

  static func setPreviewContrast(_ contrast: ColorSchemeContrast?) {
    highContrastOverride.withLock { $0 = contrast.map { $0 == .increased } }
  }

  private static func isHighContrast(_ appearance: NSAppearance) -> Bool {
    if let override = highContrastOverride.withLock({ $0 }) { return override }
    return appearance.bestMatch(from: [
      .accessibilityHighContrastDarkAqua, .accessibilityHighContrastAqua,
      .darkAqua, .aqua,
    ]).map {
      $0 == .accessibilityHighContrastDarkAqua || $0 == .accessibilityHighContrastAqua
    } ?? false
  }

  static func rgba(_ rgb: UInt32, _ alpha: CGFloat = 1) -> NSColor {
    NSColor(
      srgbRed: CGFloat(rgb >> 16 & 255) / 255, green: CGFloat(rgb >> 8 & 255) / 255,
      blue: CGFloat(rgb & 255) / 255, alpha: alpha)
  }

  /// Appearance-adaptive color supporting standard and increased contrast
  /// across AppKit, SwiftUI, Core Animation layers, and offscreen snapshots.
  struct Tone: Equatable, Sendable {
    let dark: UInt32
    let light: UInt32
    let darkAlpha: CGFloat
    let lightAlpha: CGFloat
    let darkHC: UInt32
    let lightHC: UInt32
    let darkHCAlpha: CGFloat
    let lightHCAlpha: CGFloat
    let native: NSColor
    var color: Color { Color(nsColor: native) }

    init(
      _ dark: UInt32, _ light: UInt32,
      darkAlpha: CGFloat = 1, lightAlpha: CGFloat = 1,
      darkHC: UInt32? = nil, lightHC: UInt32? = nil,
      darkHCAlpha: CGFloat? = nil, lightHCAlpha: CGFloat? = nil
    ) {
      self.dark = dark
      self.light = light
      self.darkAlpha = darkAlpha
      self.lightAlpha = lightAlpha
      self.darkHC = darkHC ?? dark
      self.lightHC = lightHC ?? light
      self.darkHCAlpha = darkHCAlpha ?? darkAlpha
      self.lightHCAlpha = lightHCAlpha ?? lightAlpha
      let d = DesignTokens.rgba(dark, darkAlpha)
      let l = DesignTokens.rgba(light, lightAlpha)
      let dhc = DesignTokens.rgba(self.darkHC, self.darkHCAlpha)
      let lhc = DesignTokens.rgba(self.lightHC, self.lightHCAlpha)
      native = NSColor(name: nil) { appearance in
        let isDark = Theme.isDark(appearance)
        let hc = DesignTokens.isHighContrast(appearance)
        return isDark ? (hc ? dhc : d) : (hc ? lhc : l)
      }
    }

    static func == (lhs: Self, rhs: Self) -> Bool {
      lhs.dark == rhs.dark && lhs.light == rhs.light
        && lhs.darkAlpha == rhs.darkAlpha && lhs.lightAlpha == rhs.lightAlpha
        && lhs.darkHC == rhs.darkHC && lhs.lightHC == rhs.lightHC
        && lhs.darkHCAlpha == rhs.darkHCAlpha && lhs.lightHCAlpha == rhs.lightHCAlpha
    }
  }

  /// Six disciplined elevation planes locked to Midnight Slate (dark) and Porcelain Mist (light).
  enum Surface {
    static let canvas = Tone(0x161822, 0xffffff, darkHC: 0x0e1017, lightHC: 0xffffff)
    static let chrome = Tone(0x161822, 0xf3f4f7, darkHC: 0x12141c, lightHC: 0xeceef2)
    static let card = Tone(0x1e212e, 0xffffff, darkHC: 0x171a24, lightHC: 0xffffff)
    static let cardHeader = Tone(0x222635, 0xf8f9fb, darkHC: 0x1c202c, lightHC: 0xf2f4f8)
    static let cardHeaderActive = Tone(0x262d40, 0xeff4fc, darkHC: 0x1f283d, lightHC: 0xe6eefc)
    static let elevated = Tone(0x1f2330, 0xffffff, darkHC: 0x191c27, lightHC: 0xffffff)
    static let elevatedSide = Tone(0x181b26, 0xf4f5f8, darkHC: 0x12141c, lightHC: 0xeceef2)
    static let field = Tone(0x262b3a, 0xf2f4f8, darkHC: 0x222634, lightHC: 0xeaecef)
    static let banner = Tone(0x232838, 0xeef3fb, darkHC: 0x1e2434, lightHC: 0xe4ecfa)
    static let iconTile = Tone(
      0xffffff, 0x0f172a, darkAlpha: 0.055, lightAlpha: 0.045,
      darkHC: 0x252a38, lightHC: 0xeceff4, darkHCAlpha: 1, lightHCAlpha: 1)
    static let signalBase = Tone(0x1c2030, 0xe8edf7, darkHC: 0x151926, lightHC: 0xdce4f4)
  }

  /// Interactive surface states.
  enum Fill {
    static let rowHover = Tone(
      0xffffff, 0x0f172a, darkAlpha: 0.05, lightAlpha: 0.045,
      darkHCAlpha: 0.11, lightHCAlpha: 0.09)
    static let rowPressed = Tone(
      0xffffff, 0x0f172a, darkAlpha: 0.095, lightAlpha: 0.085,
      darkHCAlpha: 0.17, lightHCAlpha: 0.15)
    static let rowSelected = Tone(0x2a364f, 0xebf2fe, darkHC: 0x243554, lightHC: 0xdce8fc)
    static let chip = Tone(
      0xffffff, 0x0f172a, darkAlpha: 0.065, lightAlpha: 0.055,
      darkHCAlpha: 0.13, lightHCAlpha: 0.11)
  }

  /// Hairline borders and gutter tree connectors.
  enum Stroke {
    static let hairline = Tone(
      0xffffff, 0x0f172a, darkAlpha: 0.085, lightAlpha: 0.095,
      darkHC: 0x838fa8, lightHC: 0x596275, darkHCAlpha: 1, lightHCAlpha: 1)
    static let subtle = Tone(
      0xffffff, 0x0f172a, darkAlpha: 0.06, lightAlpha: 0.065,
      darkHCAlpha: 0.28, lightHCAlpha: 0.26)
    static let activeCard = Tone(
      0x6ca6ff, 0x2563eb, darkAlpha: 0.28, lightAlpha: 0.26,
      darkHC: 0x85b8ff, lightHC: 0x1648b8, darkHCAlpha: 1, lightHCAlpha: 1)
    static let selectedRim = Tone(
      0x86b4ff, 0x2563eb, darkAlpha: 0.26, lightAlpha: 0.24,
      darkHC: 0x85b8ff, lightHC: 0x1648b8, darkHCAlpha: 1, lightHCAlpha: 1)
    static let control = Tone(
      0xffffff, 0x0f172a, darkAlpha: 0.24, lightAlpha: 0.28,
      darkHC: 0x8e9ab3, lightHC: 0x464e60, darkHCAlpha: 1, lightHCAlpha: 1)
    static let tree = Tone(
      0xa6b6d4, 0x0f172a, darkAlpha: 0.28, lightAlpha: 0.18,
      darkHC: 0x838fa8, lightHC: 0x596275, darkHCAlpha: 1, lightHCAlpha: 1)
    static let treeActive = Tone(
      0x6ca6ff, 0x2563eb, darkAlpha: 0.72, lightAlpha: 0.72,
      darkHC: 0x85b8ff, lightHC: 0x1648b8, darkHCAlpha: 1, lightHCAlpha: 1)
  }

  /// WCAG AA/AAA verified text hierarchy.
  enum Text {
    static let primary = Tone(0xeceff5, 0x14171f, darkHC: 0xffffff, lightHC: 0x0a0c10)
    static let secondary = Tone(0xaab4c9, 0x465063, darkHC: 0xc8d1e2, lightHC: 0x31394a)
    static let tertiary = Tone(0x95a0b6, 0x5d677a, darkHC: 0xaab5ca, lightHC: 0x454e60)
    static let accent = Tone(0x85b8ff, 0x1d52cc, darkHC: 0x9cc6ff, lightHC: 0x133fa3)
    static let onAccent = Tone(0x0b1020, 0xffffff, darkHC: 0x070a14, lightHC: 0xffffff)
  }

  /// Semantic accent, status, telemetry, and Agent roles.
  enum Semantic {
    static let accent = Tone(0x6ca6ff, 0x2563eb, darkHC: 0x85b8ff, lightHC: 0x1648b8)
    static let running = Tone(0x5cd6db, 0x086a73, darkHC: 0x7ae9ee, lightHC: 0x05565e)
    static let waiting = Tone(0xf2b05e, 0x934d00, darkHC: 0xffc470, lightHC: 0x7a3f00)
    static let warning = Tone(0xf2cd77, 0x875300, darkHC: 0xffdc8a, lightHC: 0x6b4100)
    static let success = Tone(0x57cf95, 0x146e44, darkHC: 0x74e6ac, lightHC: 0x0e5a36)
    static let error = Tone(0xff858d, 0xbe1e36, darkHC: 0xff9ea4, lightHC: 0xa0162b)
    static let gitBranch = Tone(0xcaa6ea, 0x6b3c94, darkHC: 0xd9b8f5, lightHC: 0x562b7d)
    static let gitAdded = Tone(0x6bd69e, 0x146e44, darkHC: 0x7ae8ae, lightHC: 0x0e5a36)
    static let gitRemoved = Tone(0xf5839b, 0xbe1e36, darkHC: 0xff99ad, lightHC: 0xa0162b)
    static let cpu = Tone(0x8ec2ff, 0x1a57a0, darkHC: 0xa8d1ff, lightHC: 0x124585)
    static let memory = Tone(0xc9a8f0, 0x6b3c94, darkHC: 0xdabff7, lightHC: 0x562b7d)
    static let testMarker = Tone(0xffca6b, 0x874700, darkHC: 0xffd78a, lightHC: 0x6b3700)
    static let trail = Tone(0x6edbdd, 0x007e87, darkHC: 0x8ef2f5, lightHC: 0x005d66)
    static let tip = Tone(0xdff9f8, 0x005b63, darkHC: 0xffffff, lightHC: 0x004148)
    static let claude = Tone(0xf59a73, 0xb3481e)
    static let codex = Tone(0x7cc0ff, 0x1f5fad)
    static let agy = Tone(0x82b6ff, 0x1b56a8)
    static let pi = Tone(0xc6a8ff, 0x6d3b96)
    static let shell = Tone(0xb2bece, 0x465266)
  }

  /// Concentric corner radii: inner = outer - inset.
  enum Radius {
    static let card: CGFloat = 14
    static let settingsCard: CGFloat = 12
    static let strip: CGFloat = 10
    static let row: CGFloat = 8
    static let control: CGFloat = 7
    static let compact: CGFloat = 6
    static let chip: CGFloat = 5
    static let micro: CGFloat = 4
  }

  /// Precision gutter-tree coordinates inside each Project Card.
  /// The session list sits inset by `sessionInset` (6pt) so the hit area matches
  /// `[6 .. W-6]`, while the tree spine owns `[0 .. 16]` inside that list
  /// (`x = 14pt` from the card edge, aligned with header chevron & git icon)
  /// and the visual selection pill owns `[16 .. W-12]` (`x = 22 .. W-6` from card edge).
  enum SidebarGeometry {
    static let cardHeaderHeight: CGFloat = 34
    static let gitRowHeight: CGFloat = 26
    static let sessionInset: CGFloat = 6
    static let sessionVerticalPad: CGFloat = 2
    static let sessionPillHeight: CGFloat = 48
    static let sessionSlotHeight: CGFloat = 52
    static let pillLeadingInList: CGFloat = 16
    static let trunkInList: CGFloat = 8
    static let elbowWidth: CGFloat = 8
    static let elbowRadius: CGFloat = 6
    static let selectionBarWidth: CGFloat = 2.5
    static let selectionBarHeight: CGFloat = 18
    static let iconSize: CGFloat = 24
    static let iconLeadingInPill: CGFloat = 8
    static let subcallIconSize: CGFloat = 16
    static let subcallTrunkInList: CGFloat = pillLeadingInList + iconLeadingInPill + iconSize / 2
    static let subcallElbowWidth: CGFloat = 9
    static let subcallRowHeight: CGFloat = 28
    static let subcallDepthIndent: CGFloat = 22
  }
}
