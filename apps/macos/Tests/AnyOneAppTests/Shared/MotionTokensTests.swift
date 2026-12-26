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
}
