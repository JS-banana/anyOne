import AppKit
import SwiftUI
import Testing

@testable import AnyOneApp

@MainActor
struct MotionTokensTests {
  @Test func reduceMotionDisablesSpatialAnimationsAndCapsAmbientRate() {
    for role in [MotionRole.hover, .press, .disclosure, .panel] {
      #expect(MotionTokens.animation(role, reduceMotion: true) == nil)
      #expect(MotionTokens.animation(role, reduceMotion: false) != nil)
    }
    for role in [MotionRole.selection, .confirmation] {
      #expect(MotionTokens.animation(role, reduceMotion: true) != nil)
      #expect(MotionTokens.animation(role, reduceMotion: false) != nil)
    }
    #expect(MotionTokens.ambientFrameRate.maximum <= 30)
  }

  @Test func projectAndSessionGeometryLeaveRoomForTheConnector() {
    #expect(
      DesignTokens.Radius.card - 4
        == DesignTokens.Radius.row)
    typealias Layout = DesignTokens.SidebarGeometry
    // Selection should span the row while the rail still connects to the mark.
    #expect(Layout.sessionInset == 6)
    #expect(SidebarAppearance.sessionIconInset == Layout.trunkInList + Layout.elbowWidth + 3)
    #expect(
      SidebarAppearance.inset + Layout.sessionInset + SidebarAppearance.sessionIconInset == 45)
    #expect(Layout.trunkInList > Layout.selectionBarWidth + 4)
    #expect(Layout.subcallTrunkInList == SidebarAppearance.sessionIconInset + Layout.iconSize / 2)
    #expect(Layout.subcallDepthIndent <= 18)
    #expect(
      Layout.subcallDepthIndent == Layout.subcallElbowWidth + Layout.subcallPadding + Layout
        .subcallIconSize / 2)
  }

  @Test func projectActionsAndSelectedTextStayLegible() {
    func color(_ tone: DesignTokens.Tone, dark: Bool, high: Bool) -> UInt32 {
      dark ? (high ? tone.darkHC : tone.dark) : (high ? tone.lightHC : tone.light)
    }
    for dark in [true, false] {
      for high in [true, false] {
        func value(_ tone: DesignTokens.Tone) -> UInt32 { color(tone, dark: dark, high: high) }
        let icon = value(DesignTokens.Semantic.action)
        #expect(contrastRatio(value(DesignTokens.Text.onAccent), icon) >= 4.5)
        let overlay = value(DesignTokens.Surface.elevated)
        let tint = value(DesignTokens.Surface.launcherTint)
        for alpha in [0.0, 0.08] {
          let surface = blend(tint, over: overlay, alpha: alpha)
          let options = blend(tint, over: surface, alpha: 0.04)
          #expect(contrastRatio(value(DesignTokens.Text.secondary), options) >= 4.5)
          #expect(contrastRatio(icon, blend(icon, over: options, alpha: 0.09)) >= 4.5)
        }
        for base in [DesignTokens.Surface.cardHeaderActive, DesignTokens.Surface.cardHeader] {
          for opacity in [0.0, 0.07, 0.12, 0.16, 0.24, 0.27] {
            let bg = blend(icon, over: value(base), alpha: opacity)
            #expect(contrastRatio(icon, bg) >= 3)
          }
        }
        let selected = value(DesignTokens.Fill.currentSession)
        for tone in [DesignTokens.Text.selected, DesignTokens.Text.selectedDetail] {
          for opacity in [0.0, 0.05, 0.095] {
            let fg = blend(value(DesignTokens.Fill.rowPressed), over: value(tone), alpha: opacity)
            let bg = blend(value(DesignTokens.Fill.rowPressed), over: selected, alpha: opacity)
            #expect(contrastRatio(fg, bg) >= 4.5)
          }
        }
      }
    }
  }

  @Test func textTokensMeetWCAGAAContrastAcrossSurfacesAndAppearances() {
    let textTones = [
      DesignTokens.Text.primary, DesignTokens.Text.secondary, DesignTokens.Text.tertiary,
    ]
    let surfaces = [
      DesignTokens.Surface.canvas, DesignTokens.Surface.chrome, DesignTokens.Surface.card,
      DesignTokens.Surface.elevated, DesignTokens.Surface.field, DesignTokens.Fill.rowSelected,
    ]
    for dark in [true, false] {
      for highContrast in [false, true] {
        for fg in textTones {
          for bg in surfaces {
            let fgHex =
              dark ? (highContrast ? fg.darkHC : fg.dark) : (highContrast ? fg.lightHC : fg.light)
            let bgHex =
              dark ? (highContrast ? bg.darkHC : bg.dark) : (highContrast ? bg.lightHC : bg.light)
            #expect(contrastRatio(fgHex, bgHex) >= 4.5)
          }
        }
        // Interactive hover and press overlays over selected rows must preserve AA contrast.
        for overlay in [DesignTokens.Fill.rowHover, DesignTokens.Fill.rowPressed] {
          let ovHex =
            dark
            ? (highContrast ? overlay.darkHC : overlay.dark)
            : (highContrast ? overlay.lightHC : overlay.light)
          let alpha =
            dark
            ? (highContrast ? overlay.darkHCAlpha : overlay.darkAlpha)
            : (highContrast ? overlay.lightHCAlpha : overlay.lightAlpha)
          let selHex =
            dark
            ? (highContrast
              ? DesignTokens.Fill.rowSelected.darkHC : DesignTokens.Fill.rowSelected.dark)
            : (highContrast
              ? DesignTokens.Fill.rowSelected.lightHC : DesignTokens.Fill.rowSelected.light)
          let bgHover = blend(ovHex, over: selHex, alpha: alpha)
          for fg in [DesignTokens.Text.primary, DesignTokens.Text.secondary] {
            let fgHex =
              dark ? (highContrast ? fg.darkHC : fg.dark) : (highContrast ? fg.lightHC : fg.light)
            let fgHover = blend(ovHex, over: fgHex, alpha: alpha)
            #expect(contrastRatio(fgHover, bgHover) >= 4.5)
          }
        }
      }
    }
  }

  private func blend(_ top: UInt32, over bottom: UInt32, alpha: CGFloat) -> UInt32 {
    let a = Double(alpha)
    let r = UInt32(
      (Double((top >> 16) & 255) * a + Double((bottom >> 16) & 255) * (1 - a)).rounded())
    let g = UInt32((Double((top >> 8) & 255) * a + Double((bottom >> 8) & 255) * (1 - a)).rounded())
    let b = UInt32((Double(top & 255) * a + Double(bottom & 255) * (1 - a)).rounded())
    return (r << 16) | (g << 8) | b
  }

  @Test func titleBarModelDisplayPrioritizesObservedEffortOverModelSuffix() {
    var session = WorkspaceSnapshot.Session.make(agentKind: "agy", model: "gemini-4-neon-xhigh")
    session.usage.observedModel = "gemini-4-neon-xhigh"
    session.usage.observedEffort = "high"
    let content = WorkspaceTitleBarContent(project: nil, session: session)
    #expect(content.modelDisplay?.name == "gemini-4-neon-xhigh")
    #expect(content.modelDisplay?.effortBadge == "HIGH")

    let matched = WorkspaceSnapshot.Session.make(agentKind: "agy", model: "gemini-4-neon-xhigh")
    let matchedContent = WorkspaceTitleBarContent(project: nil, session: matched)
    #expect(matchedContent.modelDisplay?.name == "gemini-4-neon")
    #expect(matchedContent.modelDisplay?.effortBadge == "XHIGH")

    let customCodex = WorkspaceSnapshot.Session.make(agentKind: "codex", model: "custom-model-high")
    let customContent = WorkspaceTitleBarContent(project: nil, session: customCodex)
    #expect(customContent.modelDisplay?.name == "custom-model-high")
    #expect(customContent.modelDisplay?.effortBadge == nil)
  }

  @Test func pausingTheRouteStopsItsEnvelopeAndEveryStroke() throws {
    _ = NSApplication.shared
    let route = SidebarFlowView(frame: NSRect(x: 0, y: 0, width: 13, height: 60))
    route.update(running: 52)
    let pulse = try #require(route.layer?.sublayers?.first)
    #expect(pulse.animation(forKey: "envelope")?.duration == SidebarFlowView.period)
    #expect(pulse.sublayers?.isEmpty == false)
    route.update(running: nil)
    #expect(pulse.animationKeys()?.isEmpty != false)
    #expect(pulse.sublayers?.isEmpty != false)
  }

  private func contrastRatio(_ a: UInt32, _ b: UInt32) -> Double {
    let l1 = relativeLuminance(a)
    let l2 = relativeLuminance(b)
    return (max(l1, l2) + 0.05) / (min(l1, l2) + 0.05)
  }

  private func relativeLuminance(_ rgb: UInt32) -> Double {
    func channel(_ value: UInt32) -> Double {
      let s = Double(value & 255) / 255.0
      return s <= 0.04045 ? s / 12.92 : pow((s + 0.055) / 1.055, 2.4)
    }
    return 0.2126 * channel(rgb >> 16) + 0.7152 * channel(rgb >> 8) + 0.0722 * channel(rgb)
  }
}
