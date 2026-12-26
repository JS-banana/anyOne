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

  @Test func concentricRadiiMatchInsets() {
    #expect(
      DesignTokens.Radius.card - DesignTokens.SidebarGeometry.sessionInset
        == DesignTokens.Radius.row)
    #expect(
      DesignTokens.SidebarGeometry.pillLeadingInList
        == DesignTokens.SidebarGeometry.trunkInList + DesignTokens.SidebarGeometry.elbowWidth)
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
      }
    }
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

  @Test func offscreenStatusPulseDotKeepsZeroAnimations() {
    _ = NSApplication.shared
    let dot = StatusPulseDotView(frame: NSRect(x: 0, y: 0, width: 10, height: 10))
    dot.configure(color: DesignTokens.Semantic.running.native, animated: true)
    let animations = dot.layer?.sublayers?.compactMap { $0.animationKeys() }.flatMap { $0 } ?? []
    #expect(animations.isEmpty)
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
