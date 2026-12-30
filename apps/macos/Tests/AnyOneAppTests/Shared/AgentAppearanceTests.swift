import AppKit
import Testing

@testable import AnyOneApp

@MainActor
struct AgentAppearanceTests {
  @Test func sidebarBalancesSolidMarksAndKeepsParentsLargerThanSubcalls() {
    for kind in AgentAppearance.kinds {
      let solid = kind == "codex" || kind == "pi"
      let parent = AgentAppearance.glyphSize(kind, in: DesignTokens.SidebarGeometry.iconSize)
      let child = AgentAppearance.glyphSize(
        kind, in: DesignTokens.SidebarGeometry.subcallIconSize)
      #expect(parent == (solid ? 16 : 17))
      #expect(child == (solid ? 12 : 13))
      #expect(parent > child)
    }
  }

  @Test func compactModelNamesRetainTheVersionAndLeaveCustomIDsAlone() {
    #expect(AgentAppearance.modelName("gpt-6.2-sol", agent: "codex") == "GPT-6.2 Sol")
    #expect(AgentAppearance.modelName("gemini-4-neon-high", agent: "agy") == "Gemini 4 Neon")
    #expect(AgentAppearance.modelName("custom-high", agent: "agy") == "custom-high")
    #expect(AgentAppearance.modelName("team/compact", agent: "pi") == "team/compact")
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
    let branch = try #require(Bundle.module.image(forResource: "GitBranchMark"))
    #expect(branch.isValid)
  }
}
