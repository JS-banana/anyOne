import SwiftUI

struct WorkspaceSidebarSubcalls: View {
  let state: SidebarState
  let row: WorkspaceSidebarContent.Row
  let openSubcall: (WorkspaceSnapshot.Subcall) -> Void
  let contrast: ColorSchemeContrast
  @Environment(\.accessibilityReduceMotion) private var reduceMotion
  @FocusState private var focusedCall: UInt64?

  var body: some View {
    // The one-second clock invalidates the call list, never the session rows.
    let now = row.subcalls.contains(where: \.isRunning) ? state.subcallNow : .distantPast
    if let summary = WorkspacePresentation.subcallSummary(
      row.subcalls, extraRunning: row.extraRunningSubcalls, now: now)
    {
      let expanded = summary.canExpand && state.expandedSubcalls.contains(row.id)
      VStack(spacing: 0) {
        if summary.canExpand {
          Button(action: toggle) {
            header(expanded: expanded)
          }
          .buttonStyle(.plain)
          .focusable(interactions: .activate)
          .onKeyPress(.return) {
            toggle()
            return .handled
          }
          .accessibilityLabel(summary.statusText)
          .accessibilityValue(
            ([expanded ? "已展开" : "已折叠", summary.accessibilityWarning].compactMap { $0 }
              + row.alerts).joined(separator: "，")
          )
          .accessibilityHint(expanded ? "收起子调用" : "展开子调用")
          .help(([summary.text] + row.alerts).joined(separator: "\n"))
        } else {
          header(expanded: nil)
            .accessibilityLabel(summary.text)
        }
        if expanded {
          VStack(spacing: 0) {
            ForEach(row.subcalls) { call in
              let selected = state.viewedSubcallID == call.id
              subcallRow(call, now: now)
                .flowDestination(running: call.isRunning, selected: selected)
                .overlay(alignment: .leading) {
                  SidebarTrack(
                    kind: .subcall, last: call.id == row.subcalls.last?.id,
                    selected: selected, running: call.isRunning, contrast: contrast)
                }
            }
          }
          .transition(.opacity)
          .flowRail(
            .subcall, visible: state.showsFlow(reduceMotion: reduceMotion),
            selectedAt: state.callSelectedAt)
        }
      }
      .padding(.bottom, 4)
    }
  }

  private func header(expanded: Bool?) -> some View {
    let running = row.runningSubcalls
    let ended = row.endedSubcalls
    return VStack(alignment: .leading, spacing: 3) {
      HStack(spacing: 5) {
        Image(systemName: "chevron.right")
          .rotationEffect(.degrees(expanded == true ? 90 : 0))
          .font(.system(size: 8, weight: .semibold))
          .opacity(expanded == nil ? 0 : 1)
          .frame(width: 10)
          .accessibilityHidden(true)
        Text("子调用")
        if running > 0 {
          Text("\(running) 运行中").foregroundStyle(SidebarAppearance.color(0x95c5fa))
        }
        if running > 0 && ended > 0 { Text("·").accessibilityHidden(true) }
        if ended > 0 { Text("\(ended) 已结束") }
        Spacer(minLength: 0)
      }
      if expanded != true, let warning = row.warning {
        let alerts = row.alerts
        let label = alerts.count == 1 ? alerts[0] : "\(alerts.count) 个子调用有告警"
        Label(label, systemImage: "exclamationmark.triangle.fill")
          .foregroundStyle(SidebarAppearance.color(warning.rgb))
          .padding(.leading, 15)
      }
      if row.extraRunningSubcalls > 0 {
        Text("其中 \(row.extraRunningSubcalls) 个未列出")
          .padding(.leading, 15)
      }
    }
    .font(.system(size: 10, weight: .medium))
    .foregroundStyle(.secondary)
    .padding(.vertical, 5)
    .padding(.leading, 37)
    .padding(.trailing, 6)
    .overlay(alignment: .leading) {
      if let expanded {
        GeometryReader { proxy in
          let center: CGFloat = 11
          let x = SidebarTrack.Kind.subcall.inset + 0.5
          Path { path in
            path.move(to: CGPoint(x: x, y: -14))
            path.addLine(to: CGPoint(x: x, y: center - 6))
            if expanded {
              path.move(to: CGPoint(x: x, y: center + 6))
              path.addLine(to: CGPoint(x: x, y: proxy.size.height))
            }
          }
          .stroke(SidebarAppearance.connector.opacity(contrast == .increased ? 1 : 0.64))
        }
        .allowsHitTesting(false)
      }
    }
    .contentShape(Rectangle())
  }

  private func toggle() {
    withAnimation(reduceMotion ? nil : SidebarAppearance.ease) {
      if state.expandedSubcalls.remove(row.id) == nil { state.expandedSubcalls.insert(row.id) }
    }
  }

  private func subcallRow(_ call: WorkspaceSnapshot.Subcall, now: Date) -> some View {
    let selected = state.viewedSubcallID == call.id
    let name = WorkspacePresentation.subcallName(call)
    let identity = row.callName(call)
    let directory = (call.cwd as NSString).lastPathComponent
    let duration = WorkspacePresentation.subcallDuration(call, now: now)
    let status = WorkspacePresentation.subcallStatus(call)
    let warning = WorkspacePresentation.subcallWarning(call)
    let details = row.callDetails(call, now: now)
    let shape = RoundedRectangle(cornerRadius: 6, style: .continuous)

    return Button {
      openSubcall(call)
    } label: {
      HStack(spacing: 6) {
        SidebarAgentMark(agent: call.agentKind, compact: true)
        VStack(alignment: .leading, spacing: 3) {
          HStack(spacing: 4) {
            ViewThatFits(in: .horizontal) {
              if identity == call.agentKind {
                Text(name).fixedSize()
                Text(WorkspacePresentation.subcallName(call, includeEffort: false)).fixedSize()
              } else {
                Text(verbatim: "\(name) · PID \(call.pid)").fixedSize()
                let shortName = WorkspacePresentation.subcallName(call, includeEffort: false)
                Text(verbatim: "\(shortName) · PID \(call.pid)").fixedSize()
              }
              Text(identity).monospacedDigit().truncationMode(.middle)
            }
            .font(.system(size: 11, weight: .medium))
            Spacer(minLength: 0)
            Text(duration)
              .font(.system(size: 10, design: .monospaced))
              .foregroundStyle(.secondary)
              .fixedSize()
          }
          HStack(spacing: 4) {
            Text(status).fixedSize()
            if let warning {
              HStack(spacing: 3) {
                Image(systemName: "exclamationmark.triangle.fill")
                Text(warning.shortReason)
              }
              .foregroundStyle(SidebarAppearance.color(warning.rgb))
            } else if !directory.isEmpty {
              Text("· \(directory)").truncationMode(.middle)
            }
          }
          .font(.system(size: 10))
          .foregroundStyle(.secondary)
        }
        .lineLimit(1)
        .frame(maxWidth: .infinity, alignment: .leading)
        Image(systemName: "chevron.right")
          .font(.system(size: 8, weight: .semibold))
          .foregroundStyle(.secondary)
      }
      .padding(.horizontal, 5)
      .padding(.vertical, 5)
      .background(selected ? SidebarAppearance.color(0x293950) : .clear, in: shape)
      .overlay {
        if selected || focusedCall == call.id {
          shape.strokeBorder(
            focusedCall == call.id ? Color.accentColor : SidebarAppearance.connector,
            lineWidth: focusedCall == call.id ? 2 : 1)
        }
      }
      .contentShape(Rectangle())
    }
    .buttonStyle(SidebarRowStyle(radius: 6))
    .focusable(interactions: .activate)
    .focused($focusedCall, equals: call.id)
    .onKeyPress(.return) {
      openSubcall(call)
      return .handled
    }
    .accessibilityLabel(details.joined(separator: "，"))
    .accessibilityAddTraits(selected ? .isSelected : [])
    .accessibilityHint("打开调用详情")
    .help(details.joined(separator: "\n"))
    .padding(.leading, 54)
    .padding(.trailing, 3)
  }
}
