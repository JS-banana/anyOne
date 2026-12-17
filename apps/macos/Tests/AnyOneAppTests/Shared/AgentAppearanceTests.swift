import AppKit
import Testing

@testable import AnyOneApp

@MainActor
struct AgentAppearanceTests {
  @Test func sidebarBalancesSolidMarksWithinTheirHierarchy() {
    for kind in AgentAppearance.kinds {
      let solid = kind == "codex" || kind == "pi"
      #expect(AgentAppearance.sidebarSize(kind, compact: false) == (solid ? 18 : 20))
      #expect(AgentAppearance.sidebarSize(kind, compact: true) == (solid ? 13 : 14))
    }
  }

  @Test func bundledArtworkIsDistinctAndMenuSizingLeavesTheCatalogUntouched() throws {
    _ = NSApplication.shared
    let names = AgentAppearance.kinds.map(AgentAppearance.asset)
    #expect(Set(names).count == AgentAppearance.kinds.count)
    for kind in AgentAppearance.kinds {
      let item = try #require(AgentAppearance.menuImage(kind))
      #expect(item.isValid && !item.isTemplate)
      #expect(item.size == NSSize(width: 16, height: 16))
      let icon = try #require(Bundle.module.image(forResource: AgentAppearance.asset(kind)))
      #expect(icon.size == NSSize(width: 24, height: 24))
    }
    let brand = try #require(Bundle.module.image(forResource: "AnyOneMark"))
    #expect(brand.isValid && brand.size == NSSize(width: 64, height: 64))
  }
}
