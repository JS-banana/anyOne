import AppKit
import Testing

@testable import AnyOneApp

@MainActor
private final class FakePanel: WorkspacePanel {
  var onDismiss: () -> Void = {}
  private(set) var closes = 0
  // An animated popover reports dismissal after `close()` returns.
  var dismissesOnClose = true
  func close() {
    closes += 1
    if dismissesOnClose { onDismiss() }
  }
}

@MainActor
struct WorkspacePanelsTests {
  @Test func terminalCompositionOwnsEscapeWhileAReadOnlyPopoverIsOpen() throws {
    _ = NSApplication.shared
    let terminal = TerminalView(argv: [])
    let main = MainWindow(size: .init(width: 900, height: 600), terminal: terminal)
    defer { main.window.close() }
    try #require(main.window.makeFirstResponder(terminal))
    let panel = WorkspaceQuotaPopover(.init(session: nil, quotas: [], now: Date()))
    main.panels.present(panel, as: .quota)
    terminal.setMarkedText(
      "zhong", selectedRange: .init(location: 5, length: 0), replacementRange: .init())
    try #require(main.isComposing)
    let escape = try key(53, "\u{1b}", windowNumber: main.window.windowNumber)
    #expect(main.window.handlePopoverKey?(escape) == false)
    terminal.unmarkText()
    #expect(main.window.handlePopoverKey?(escape) == true)
  }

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

  @Test func aPanelStillClosingIsAskedOnlyOnceUntilItsDismissalArrives() {
    let panels = WorkspacePanels()
    let quota = FakePanel()
    quota.dismissesOnClose = false
    var dismissals = 0
    panels.present(quota, as: .quota) { dismissals += 1 }
    panels.close(.quota)
    panels.closeConflicts(with: .history)
    panels.closeAll()
    #expect(quota.closes == 1 && panels.open[.quota] === quota && dismissals == 0)
    quota.onDismiss()
    #expect(panels.open[.quota] == nil && dismissals == 1)
    let next = FakePanel()
    panels.present(next, as: .quota)
    panels.close(.quota)
    #expect(next.closes == 1 && panels.open[.quota] == nil)
  }

  @Test func closeAllCanKeepOneKindAndCloseNamesOnlyTheGivenKinds() {
    let panels = WorkspacePanels()
    for kind in WorkspacePanels.Kind.allCases { panels.present(FakePanel(), as: kind) }
    panels.close(.quota, .history)
    #expect(
      Set(panels.open.keys) == Set(WorkspacePanels.Kind.allCases).subtracting([.quota, .history]))
    panels.closeAll(except: .launch)
    #expect(Array(panels.open.keys) == [.launch])
    panels.closeAll()
    #expect(panels.open.isEmpty)
  }
}
