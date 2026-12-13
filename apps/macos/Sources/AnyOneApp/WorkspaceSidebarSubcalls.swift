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
          SubcallLevel(
            branches: SubcallBranch.forest(row.subcalls), state: state,
            contrast: contrast, depth: 0, animate: state.showsFlow(reduceMotion: reduceMotion)
          ) { call, depth in
            subcallRow(call, now: now, depth: depth)
          }
          .transition(.opacity)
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

  private func subcallRow(_ call: WorkspaceSnapshot.Subcall, now: Date, depth: Int) -> some View {
    let viewed = state.viewedSubcallID == call.id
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
          if depth > 2, let parent = call.parentLabel(in: row.subcalls) {
            Text(parent).font(.system(size: 9)).foregroundStyle(.secondary).truncationMode(.middle)
          }
          HStack(spacing: 4) {
            ViewThatFits(in: .horizontal) {
              if identity == call.agentKind {
                Text(name).fixedSize()
                Text(WorkspacePresentation.subcallName(call, includeEffort: false)).fixedSize()
              } else {
                Text(verbatim: "\(name) · PID \(call.pid)").fixedSize()
                let shortName = WorkspacePresentation.subcallName(call, includeEffort: false)
                Text(verbatim: "\(shortName) · PID \(call.pid)").fixedSize()
                Text(verbatim: "\(call.agentKind) #\(call.pid)").fixedSize()
                Text(verbatim: "#\(call.pid)").monospacedDigit().fixedSize()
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
            if let warning {
              let indicator = HStack(spacing: 3) {
                Image(systemName: "exclamationmark.triangle.fill")
                Text(warning.shortReason)
              }.foregroundStyle(SidebarAppearance.color(warning.rgb))
              ViewThatFits(in: .horizontal) {
                HStack(spacing: 4) {
                  Text(status)
                  indicator
                }.fixedSize()
                indicator.fixedSize()
                Text(warning.shortReason).foregroundStyle(SidebarAppearance.color(warning.rgb))
              }
            } else {
              Text(status).fixedSize()
              if !directory.isEmpty { Text("· \(directory)").truncationMode(.middle) }
            }
          }
          .font(.system(size: 10))
          .foregroundStyle(.secondary)
        }
        .lineLimit(1)
        .frame(maxWidth: .infinity, alignment: .leading)
        if depth == 0 || viewed {
          Image(systemName: viewed ? "eye" : "chevron.right")
            .font(.system(size: viewed ? 10 : 8, weight: .semibold))
            .frame(width: 13)
            .foregroundStyle(viewed ? Color.primary : .secondary)
            .accessibilityHidden(true)
        }
      }
      .padding(.horizontal, 5)
      .padding(.vertical, 5)
      .background(
        viewed ? Color.primary.opacity(contrast == .increased ? 0.16 : 0.07) : .clear, in: shape
      )
      .overlay {
        if focusedCall == call.id {
          shape.strokeBorder(Color.accentColor, lineWidth: 2)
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
    .accessibilityValue(viewed ? "正在查看详情" : "")
    .accessibilityHint(viewed ? "将焦点移到调用详情" : "打开调用详情")
    .help(details.joined(separator: "\n"))
    .padding(.leading, 54)
    .padding(.trailing, 3)
  }
}

/// Keep one independent flow rail per set of siblings. The continuation
/// under a nested group belongs to the enclosing list, not its first child.
private struct SubcallLevel<Label: View>: View {
  let branches: [SubcallBranch]
  let state: SidebarState
  let contrast: ColorSchemeContrast
  let depth: Int
  let animate: Bool
  let label: (WorkspaceSnapshot.Subcall, Int) -> Label

  var body: some View {
    VStack(spacing: 0) {
      ForEach(branches) { branch in
        let selected = state.viewedSubcallID == branch.id
        let last = branch.id == branches.last?.id
        label(branch.call, depth)
          .flowDestination(running: branch.call.isRunning, selected: selected)
          .overlay(alignment: .leading) {
            SidebarTrack(
              kind: .subcall, last: last, selected: selected,
              running: branch.call.isRunning, contrast: contrast)
          }
        if !branch.children.isEmpty {
          // Align the next rail with the center of the parent icon. Beyond
          // two indents the row names the parent to keep narrow columns usable.
          let indent: CGFloat = depth < 2 ? 26.5 : 0
          Self(
            branches: branch.children, state: state, contrast: contrast, depth: depth + 1,
            animate: animate, label: label
          )
          .padding(.leading, indent)
          .overlay(alignment: .leading) {
            GeometryReader { proxy in
              let x = SidebarTrack.Kind.subcall.inset + 0.5
              Path { path in
                if !last {
                  path.move(to: CGPoint(x: x, y: 0))
                  path.addLine(to: CGPoint(x: x, y: proxy.size.height))
                }
                if indent > 0 {
                  path.move(to: CGPoint(x: x + indent, y: -10))
                  path.addLine(to: CGPoint(x: x + indent, y: 0))
                }
              }
              .stroke(SidebarAppearance.connector.opacity(contrast == .increased ? 1 : 0.58))
            }
            .allowsHitTesting(false)
            .accessibilityHidden(true)
          }
        }
      }
    }
    .flowRail(.subcall, visible: animate, selectedAt: state.callSelectedAt)
  }
}
