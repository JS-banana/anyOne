import AppKit
import Testing

@testable import AnyOneApp

struct CompanionStyleTests {
  @Test func oldSettingsAndUnknownFieldsRetainTheirDefaults() {
    #expect(CompanionStyle(saved: nil) == CompanionStyle())
    let old = CompanionStyle(saved: ["coat": "blue", "light": 51, "simple": true])
    #expect(old.coat == .persimmon && old.light == .automatic && old.simple)
    let invalid = CompanionStyle(saved: ["coat": "mint", "light": "dawn", "simple": "yes"])
    #expect(invalid.coat == .mint && invalid.light == .automatic && !invalid.simple)
  }

  @Test(arguments: [true, false]) func everyCoatAndSkyRoundTripsWhileTheRailFollowsTheApp(
    dark: Bool
  ) {
    var style = CompanionStyle()
    var bodies = Set<UInt32>()
    for coat in CompanionStyle.Coat.allCases {
      style.coat = coat
      for light in CompanionStyle.Light.allCases {
        style.light = light
        for plain in [true, false] {
          style.simple = plain
          #expect(CompanionStyle(saved: style.saved) == style)
          let art = CompanionArtwork(
            size: CGSize(width: 300, height: 88), night: dark, style: style)
          #expect(art.night == (light == .automatic ? dark : light == .night))
          art.landscape(.harbor)
          let harbor = art.pixels
          art.landscape(.city)
          #expect((art.pixels == harbor) == plain)
          art.resting(.idle, x: art.center)
          let palette = coat.palette(night: art.night)
          #expect(art.pixels.contains(palette.body))
          #expect(art.pixels.contains(palette.tip))
          #expect(art.pixels.last == (dark ? 0x191d2a : 0xf3f4f7))
          if light == .automatic { bodies.insert(palette.body) }
        }
      }
    }
    #expect(bodies.count == 4)
  }

  @MainActor @Test func anIsolatedStyleChangeCancelsASceneWithoutReplayingThePose() throws {
    _ = NSApplication.shared
    let instance = WorkspaceInstance.isolated(getpid())
    let main = MainWindow(size: CGSize(width: 900, height: 600), instance: instance)
    defer { main.window.close() }
    main.showSnapshot(.make(), selected: nil, collapsed: [], now: Date(), preview: nil)
    main.window.contentView?.layoutSubtreeIfNeeded()
    let dock = try #require(main.sidebarState.companion)
    let settings = SettingsState(page: .companion)
    settings.connect(to: main)
    dock.play(.fish)
    settings.companionStyle.coat = .mint
    settings.companionStyle.light = .night
    settings.companionStyle.simple = true
    main.window.contentView?.layoutSubtreeIfNeeded()
    #expect(main.companionStyle == settings.companionStyle)
    #expect(!dock.isPlaying && dock.artwork?.style == settings.companionStyle)
    #expect(dock.pose == .idle && main.sidebarState.notice == nil)
    #expect(SidebarPreferences.load(for: instance).companionStyle == CompanionStyle())
    settings.motion = false
    #expect(main.showsCompanion && !main.companionMotion)
    settings.showsCompanion = false
    #expect(!main.showsCompanion)
    #expect(main.companionStyle == settings.companionStyle)
  }
}
