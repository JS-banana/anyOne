import SwiftUI

struct WorkspaceSidebarSubcalls: View {
  let state: SidebarState
  let row: WorkspaceSidebarContent.Row
  let openSubcall: (WorkspaceSnapshot.Subcall) -> Void

  var body: some View {
    // Only these views depend on the one-second clock.
    let now = row.subcalls.contains(where: \.isRunning) ? state.subcallNow : .distantPast
    if let summary = WorkspacePresentation.subcallSummary(
      row.subcalls, extraRunning: row.extraRunningSubcalls, now: now)
    {
      let expanded = summary.canExpand && state.expandedSubcalls.contains(row.id)
      VStack(spacing: 1) {
        if summary.canExpand {
          summaryButton(summary, expanded: expanded)
        } else {
          summaryLabel(summary, expanded: nil)
            .accessibilityLabel(summary.text)
        }
        if expanded {
          ForEach(row.subcalls) { call in
            subcallRow(call, now: now)
              .padding(.leading, 36)
              .padding(.trailing, 3)
          }
        }
      }
    }
  }

  private func summaryButton(
    _ summary: WorkspacePresentation.SubcallSummary, expanded: Bool
  ) -> some View {
    let value = [expanded ? "已展开" : "已折叠", summary.accessibilityWarning]
      .compactMap { $0 }.joined(separator: "，")
    return Button(action: toggle) {
      summaryLabel(summary, expanded: expanded)
    }
    .buttonStyle(.plain)
    .focusable(interactions: .activate)
    .onKeyPress(.return) {
      toggle()
      return .handled
    }
    .accessibilityLabel(summary.statusText)
    .accessibilityValue(value)
    .accessibilityHint(expanded ? "收起明细" : "展开查看")
    .help(summary.text)
  }

  private func summaryLabel(
    _ summary: WorkspacePresentation.SubcallSummary, expanded: Bool?
  ) -> some View {
    HStack(alignment: .firstTextBaseline, spacing: 5) {
      Text(summary.text)
        .lineLimit(2)
        .multilineTextAlignment(.leading)
        .fontWidth(.condensed)
        .minimumScaleFactor(0.9)
        .truncationMode(.tail)
        .frame(maxWidth: .infinity, alignment: .leading)
      if let expanded {
        Image(systemName: expanded ? "chevron.down" : "chevron.right")
          .font(.system(size: 8, weight: .semibold))
          .accessibilityHidden(true)
      }
    }
    .font(.system(size: 10, weight: .medium))
    .foregroundStyle(subcallColor(summary.warning))
    .padding(.vertical, 4)
    .contentShape(Rectangle())
    .padding(.leading, 40)
    .padding(.trailing, 7)
  }

  private func toggle() {
    if state.expandedSubcalls.remove(row.id) == nil { state.expandedSubcalls.insert(row.id) }
  }

  private func subcallRow(_ call: WorkspaceSnapshot.Subcall, now: Date) -> some View {
    let selected = state.viewedSubcallID == call.id
    let name = WorkspacePresentation.subcallName(call)
    let directory = (call.cwd as NSString).lastPathComponent
    let duration = WorkspacePresentation.subcallDuration(call, now: now)
    let cpu = WorkspacePresentation.subcallCPU(call)
    let status = WorkspacePresentation.subcallStatus(call)
    let warning = WorkspacePresentation.subcallWarning(call)
    let message = warning?.message(line: call.warningLine)
    let details = [name, directory, duration, cpu, status, message].compactMap { $0 }
      .filter { !$0.isEmpty }
    let path = directory.isEmpty ? "" : " · …/\(directory)"
    let metadata = Text("\(path) · \(duration) · \(cpu) · \(status)").foregroundColor(.secondary)
    let shape = RoundedRectangle(cornerRadius: 5)

    return Button {
      openSubcall(call)
    } label: {
      HStack(spacing: 3) {
        VStack(alignment: .leading, spacing: 3) {
          Text("\(Text(name).foregroundColor(.primary))\(metadata)")
            .lineLimit(1)
            .fontWidth(.condensed)
            .minimumScaleFactor(0.9)
            .truncationMode(.middle)
          if let message {
            Text(warning == .log ? "⚠ \(message)" : message)
              .foregroundStyle(subcallColor(warning))
              .lineLimit(1)
          }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        Image(systemName: "chevron.right")
          .font(.system(size: 7, weight: .semibold))
          .foregroundStyle(.secondary)
      }
      .font(.system(size: 10))
      .padding(4)
      .background(selected ? Color(red: 0.14, green: 0.18, blue: 0.25) : .clear, in: shape)
      .overlay(shape.strokeBorder(selected ? Color(red: 0.29, green: 0.38, blue: 0.53) : .clear))
      .contentShape(Rectangle())
    }
    .buttonStyle(.plain)
    .focusable(interactions: .activate)
    .onKeyPress(.return) {
      openSubcall(call)
      return .handled
    }
    .accessibilityLabel(details.joined(separator: "，"))
    .accessibilityAddTraits(selected ? .isSelected : [])
    .accessibilityHint("打开日志")
    .help(details.joined(separator: "\n"))
  }

  private func subcallColor(_ warning: WorkspacePresentation.SubcallWarning?) -> Color {
    guard let rgb = warning?.rgb else { return .secondary }
    return Color(
      red: Double((rgb >> 16) & 0xff) / 255,
      green: Double((rgb >> 8) & 0xff) / 255,
      blue: Double(rgb & 0xff) / 255)
  }
}
