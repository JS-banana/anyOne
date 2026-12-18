import Testing

@testable import AnyOneApp

@MainActor
private final class FakePanel: WorkspacePanel {
  var onDismiss: () -> Void = {}
  private(set) var closes = 0
  func close() {
    closes += 1
    onDismiss()
  }
}

@MainActor
struct WorkspacePanelsTests {
  @Test(arguments: WorkspacePanels.Kind.allCases)
  func openingAPanelClosesEverythingExceptTheActivityCompanionPair(kind: WorkspacePanels.Kind) {
    let panels = WorkspacePanels()
    var dismissed: [WorkspacePanels.Kind] = []
    let open = WorkspacePanels.Kind.allCases.map { other in
      let panel = FakePanel()
      panels.present(panel, as: other) { dismissed.append(other) }
      return (other, panel)
    }
    panels.closeConflicts(with: kind)
    let partner: Set<WorkspacePanels.Kind> =
      kind == .activity ? [.companion] : kind == .companion ? [.activity] : []
    #expect(Set(panels.open.keys) == partner)
    #expect(Set(dismissed) == Set(WorkspacePanels.Kind.allCases).subtracting(partner))
    for (other, panel) in open { #expect(panel.closes == (partner.contains(other) ? 0 : 1)) }
  }

  @Test func aReplacedPanelsLateDismissalLeavesTheCurrentOneAlone() {
    let panels = WorkspacePanels()
    var dismissals = 0
    let old = FakePanel()
    let current = FakePanel()
    panels.present(old, as: .history) { dismissals += 1 }
    panels.present(current, as: .history) { dismissals += 1 }
    old.onDismiss()
    #expect(panels.open[.history] === current && dismissals == 0)
    current.onDismiss()
    #expect(panels.open[.history] == nil && dismissals == 1)
    current.onDismiss()
    #expect(dismissals == 1)
  }

  @Test func closeAllCanKeepOneKindAndCloseNamesOnlyTheGivenKinds() {
    let panels = WorkspacePanels()
    for kind in WorkspacePanels.Kind.allCases { panels.present(FakePanel(), as: kind) }
    panels.close(.quota, .history)
    #expect(panels.open[.quota] == nil && panels.open[.history] == nil && panels.open.count == 5)
    panels.closeAll(except: .launch)
    #expect(Array(panels.open.keys) == [.launch])
    panels.closeAll()
    #expect(panels.open.isEmpty)
  }
}
