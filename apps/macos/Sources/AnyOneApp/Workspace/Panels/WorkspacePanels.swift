import AppKit

@MainActor
protocol WorkspacePanel: AnyObject {
  var onDismiss: () -> Void { get set }
  func close()
}

/// The workspace's transient panels. Opening one closes the others, except
/// that the activity list and the companion overview may stay open together.
/// Each opener still decides its own guards and what reopening means; this
/// only owns which panel is current and ignores late dismissals of replaced ones.
@MainActor
final class WorkspacePanels {
  enum Kind: CaseIterable {
    case activity, launch, shortcuts, quota, companion, history, changes, excerpt
  }

  private struct Entry {
    let panel: any WorkspacePanel
    // A popover stays current until its close animation reports dismissal.
    var closing = false
  }
  private var entries: [Kind: Entry] = [:]
  var onChange: () -> Void = {}

  var open: [Kind: any WorkspacePanel] { entries.mapValues(\.panel) }

  func panel<P: WorkspacePanel>(_ kind: Kind) -> P? { entries[kind]?.panel as? P }

  /// Makes `panel` the current panel of `kind`. `onDismiss` runs only while it
  /// is still current, so an old panel's delayed close cannot clear its replacement.
  func present(_ panel: any WorkspacePanel, as kind: Kind, onDismiss: @escaping () -> Void = {}) {
    entries[kind] = Entry(panel: panel)
    panel.onDismiss = { [weak self, weak panel] in
      guard let self, let panel, self.entries[kind]?.panel === panel else { return }
      self.entries[kind] = nil
      onDismiss()
      self.onChange()
    }
    onChange()
  }

  /// Asks each current panel to close once; repeated requests wait for its dismissal.
  func close(_ kinds: Kind...) {
    for kind in kinds { request(kind) }
  }

  /// Closes every panel that cannot stay open alongside `kind`, including an
  /// existing panel of the same kind.
  func closeConflicts(with kind: Kind) {
    for other in Kind.allCases where !Self.coexist(kind, other) { request(other) }
  }

  func closeAll(except kept: Kind? = nil) {
    for kind in Kind.allCases where kind != kept { request(kind) }
  }

  private func request(_ kind: Kind) {
    guard let entry = entries[kind], !entry.closing else { return }
    entries[kind]?.closing = true
    entry.panel.close()
  }

  private static func coexist(_ a: Kind, _ b: Kind) -> Bool {
    Set([a, b]) == [.activity, .companion]
  }
}
