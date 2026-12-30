import AppKit
import SwiftUI

extension WorkspaceShortcut {
  static let guide = Self(action: .shortcuts, title: "键盘快捷键", key: "/")

  fileprivate var navigatesSessions: Bool {
    switch action {
    case .activity, .returnFromActivity, .cycle: true
    default: false
    }
  }

  var keyLabel: String {
    var label = ""
    if modifiers.contains(.control) { label += "⌃" }
    if modifiers.contains(.option) { label += "⌥" }
    if modifiers.contains(.shift) { label += "⇧" }
    if modifiers.contains(.command) { label += "⌘" }
    let canonical = label + (action == .bottom ? "↓" : key.uppercased())
    return action == .fontSize(.larger) ? canonical + " / ⌘=" : canonical
  }
}

struct WorkspaceShortcutGuide: View {
  typealias Shortcut = WorkspaceShortcut
  var inSettings = false

  private struct Entry: Identifiable {
    let title: String
    let keys: String
    var id: String { keys }

    init(_ title: String, _ keys: String) {
      self.title = title
      self.keys = keys
    }

    init(_ shortcut: Shortcut) {
      self.init(shortcut.title.replacingOccurrences(of: "…", with: ""), shortcut.keyLabel)
    }
  }

  private var sessionRows: [Entry] {
    Shortcut.sessionMenu.filter { !$0.navigatesSessions }.map(Entry.init)
  }

  private var switchRows: [Entry] {
    [Entry("按顺序切到会话", "⌘1–9")]
      + Shortcut.sessionMenu.filter(\.navigatesSessions).map(Entry.init)
  }

  var body: some View {
    VStack(alignment: .leading, spacing: 16) {
      if !inSettings {
        HStack(spacing: 9) {
          Image(systemName: "keyboard")
            .font(.system(size: 15, weight: .medium))
            .foregroundStyle(DesignTokens.Text.accent.color)
          Text("键盘快捷键")
            .font(.system(size: 14.5, weight: .semibold))
            .foregroundStyle(DesignTokens.Text.primary.color)
            .accessibilityAddTraits(.isHeader)
          Spacer()
          keycap(Shortcut.guide.keyLabel)
        }
        Rectangle()
          .fill(DesignTokens.Stroke.subtle.color)
          .frame(height: 0.5)
          .accessibilityHidden(true)
      }
      HStack(alignment: .top, spacing: 21) {
        VStack(alignment: .leading, spacing: 18) {
          section("会话", sessionRows + [Entry(.companion)])
          section("切换", switchRows)
        }
        Rectangle()
          .fill(DesignTokens.Stroke.subtle.color)
          .frame(width: 0.5)
          .accessibilityHidden(true)
        VStack(alignment: .leading, spacing: 18) {
          section(
            "项目与窗口",
            Shortcut.projectMenu.map(Entry.init) + [Entry("设置", "⌘,")]
              + (inSettings ? [Entry(Shortcut.guide)] : []))
          section(
            "终端",
            Shortcut.viewMenu.map(Entry.init)
              + [Entry("拷贝", "⌘C"), Entry("粘贴", "⌘V"), Entry("全选", "⌘A")])
        }
      }
      .fixedSize(horizontal: false, vertical: true)
    }
    .padding(.horizontal, 20)
    .padding(.vertical, 18)
    .frame(width: 498)
    .background { if !inSettings { DesignTokens.Surface.elevated.color } }
  }

  private func section(_ name: String, _ rows: [Entry]) -> some View {
    VStack(alignment: .leading, spacing: 7) {
      Text(name)
        .font(.system(size: 11, weight: .semibold))
        .foregroundStyle(DesignTokens.Text.secondary.color)
        .accessibilityAddTraits(.isHeader)
      ForEach(rows) { item in
        HStack(spacing: 8) {
          Text(item.title)
            .font(.system(size: 12))
            .foregroundStyle(DesignTokens.Text.primary.color)
            .lineLimit(1)
          Spacer(minLength: 4)
          keycap(item.keys)
        }
        .frame(minHeight: 21)
        .accessibilityElement(children: .combine)
      }
    }
    .frame(maxWidth: .infinity, alignment: .leading)
  }

  private func keycap(_ keys: String) -> some View {
    let shape = RoundedRectangle(cornerRadius: DesignTokens.Radius.chip, style: .continuous)
    return Text(verbatim: keys)
      .font(.system(size: 11, weight: .medium, design: .rounded))
      .tracking(0.8)
      .foregroundStyle(DesignTokens.Text.primary.color)
      .padding(.horizontal, 6)
      .frame(minWidth: 35, minHeight: 20)
      .background(DesignTokens.Surface.field.color, in: shape)
      .overlay(shape.strokeBorder(DesignTokens.Stroke.hairline.color, lineWidth: 0.5))
      .fixedSize()
  }
}

@MainActor
final class WorkspaceShortcutPopover: NSObject, NSPopoverDelegate, WorkspacePanel {
  private let popover = NSPopover()
  private var lastEdge: NSRectEdge = .maxY
  var onDismiss: () -> Void = {}

  func show(from anchor: NSView, edge: NSRectEdge) {
    lastEdge = edge
    let host = NSHostingController(rootView: WorkspaceShortcutGuide())
    popover.contentViewController = host
    popover.behavior = .transient
    popover.animates = false
    popover.delegate = self
    popover.contentSize = host.view.fittingSize
    popover.show(relativeTo: anchor.bounds, of: anchor, preferredEdge: edge)
  }

  func close() { popover.close() }

  func popoverDidShow(_ notification: Notification) {
    if let view = popover.contentViewController?.view {
      MotionTokens.animatePopoverEntry(view, edge: lastEdge)
    }
  }

  func popoverDidClose(_ notification: Notification) { onDismiss() }
}
