import SwiftUI

struct WorkspaceControlAnchor: NSViewRepresentable {
  let register: (NSView) -> Void

  func makeNSView(context: Context) -> NSView {
    let view = NSView()
    // Without clipping, AppKit can report the entire hosting view as visibleRect.
    view.clipsToBounds = true
    return view
  }

  func updateNSView(_ view: NSView, context: Context) {
    register(view)
  }
}
