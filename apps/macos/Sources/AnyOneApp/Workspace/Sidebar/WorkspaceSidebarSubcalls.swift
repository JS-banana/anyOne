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
          .buttonStyle(
            SidebarRowStyle(
              radius: DesignTokens.Radius.compact, pressScale: 0.995,
              leadingInset: SidebarAppearance.sessionIconInset)
          )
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
            branches: SubcallBranch.forest(row.subcalls),
            selected: state.viewedSubcallID,
            contrast: contrast, depth: 0
          ) { call, depth in
            subcallRow(call, now: now, depth: depth)
          }
          .clipped()
          .transition(
            reduceMotion
              ? .opacity
              : .asymmetric(
                insertion: .opacity.combined(with: .offset(y: -3)),
                removal: .opacity))
        }
      }
      .animation(MotionTokens.animation(.disclosure, reduceMotion: reduceMotion), value: expanded)
      .padding(.bottom, 2)
    }
  }

  private func header(expanded: Bool?) -> some View {
    let running = row.runningSubcalls
    let total = running + row.endedSubcalls
    let trunkX = DesignTokens.SidebarGeometry.subcallTrunkInList
    return VStack(alignment: .leading, spacing: 2) {
      HStack(spacing: 4) {
        Image(systemName: "chevron.right")
          .rotationEffect(.degrees(expanded == true ? 90 : 0))
          .animation(
            MotionTokens.animation(.disclosure, reduceMotion: reduceMotion), value: expanded
          )
          .font(.system(size: 9, weight: .semibold))
          .foregroundStyle(DesignTokens.Text.tertiary.color)
          .opacity(expanded == nil ? 0 : 1)
          .frame(width: 12)
          .accessibilityHidden(true)
        if expanded == true {
          Text("子调用 · \(total)").fixedSize()
          if running > 0 {
            Text("· \(running) 运行").foregroundStyle(DesignTokens.Semantic.running.color).fixedSize()
          }
          if let warning = row.warning {
            Text("· \(row.warningCount) 告警").foregroundStyle(warning.tone.color).fixedSize()
          }
          Rectangle()
            .fill(DesignTokens.Stroke.hairline.color)
            .frame(height: 0.5)
            .padding(.leading, 4)
        } else {
          Text("\(total) 个子调用")
          if running > 0 {
            Text("· \(running) 运行").foregroundStyle(DesignTokens.Semantic.running.color)
          } else {
            Text("· 已结束")
          }
          if let warning = row.warning {
            Text("· \(row.warningCount) 告警").foregroundStyle(warning.tone.color).fixedSize()
          }
          Spacer(minLength: 0)
        }
      }
      .lineLimit(1)
      .minimumScaleFactor(0.92)
      .frame(minHeight: 22)
      if row.extraRunningSubcalls > 0 {
        Text("其中 \(row.extraRunningSubcalls) 个未列出").padding(.leading, 16)
      }
    }
    .font(.system(size: 11, weight: .medium).monospacedDigit())
    .foregroundStyle(DesignTokens.Text.secondary.color)
    .padding(.vertical, 2)
    .padding(.leading, trunkX - 6)
    .padding(.trailing, 6)
    .overlay(alignment: .leading) {
      if expanded == true {
        GeometryReader { proxy in
          let x = trunkX + 0.5
          Path { path in
            path.move(to: CGPoint(x: x, y: 20))
            path.addLine(to: CGPoint(x: x, y: proxy.size.height))
          }
          .stroke(
            DesignTokens.Stroke.tree.color,
            lineWidth: contrast == .increased ? 1.4 : 1)
        }
        .allowsHitTesting(false)
      }
    }
    .contentShape(Rectangle())
  }

  private func toggle() {
    withAnimation(MotionTokens.animation(.disclosure, reduceMotion: reduceMotion)) {
      if state.expandedSubcalls.remove(row.id) == nil { state.expandedSubcalls.insert(row.id) }
    }
  }

  private func subcallRow(_ call: WorkspaceSnapshot.Subcall, now: Date, depth: Int) -> some View {
    let viewed = state.viewedSubcallID == call.id
    let name = WorkspacePresentation.subcallName(call)
    let repeated = row.callName(call) != call.agentKind
    let identity = repeated ? "#\(call.pid)" : AgentAppearance.name(call.agentKind)
    let duration = WorkspacePresentation.subcallDuration(call, now: now)
    let status = WorkspacePresentation.subcallStatus(call)
    let warning = WorkspacePresentation.subcallWarning(call)
    let details = row.callDetails(call, now: now)
    let shape = RoundedRectangle(cornerRadius: DesignTokens.Radius.compact, style: .continuous)

    return Button {
      openSubcall(call)
    } label: {
      HStack(spacing: 6) {
        SidebarAgentMark(agent: call.agentKind, compact: true)
        VStack(alignment: .leading, spacing: 2) {
          if depth > 2, let parent = call.parentLabel(in: row.subcalls) {
            Text(parent).font(.system(size: 11)).foregroundStyle(DesignTokens.Text.secondary.color)
              .truncationMode(.middle)
          }
          ViewThatFits(in: .horizontal) {
            Text(verbatim: (repeated ? "\(call.agentKind) \(identity)" : name) + " · " + duration)
              .fixedSize()
            Text(verbatim: "\(identity) · \(duration)").fixedSize()
            Text(verbatim: identity).truncationMode(.middle)
          }
          .font(.system(size: 11, weight: .medium))
          .foregroundStyle(
            viewed ? DesignTokens.Text.primary.color : DesignTokens.Text.secondary.color)
        }
        .frame(minWidth: 32, maxWidth: .infinity, alignment: .leading)
        if let warning {
          ViewThatFits(in: .horizontal) {
            Text("\(call.pendingWarning == 0 ? "已查看" : status) · \(warning.shortReason)")
              .fixedSize()
            Text(warning.shortReason).fixedSize()
            Image(systemName: "exclamationmark.triangle.fill")
          }
          .foregroundStyle(call.pendingWarning == 0 ? Theme.neutral.color : warning.tone.color)
          .layoutPriority(1)
        } else {
          Text(status)
            .foregroundStyle(
              call.isRunning
                ? DesignTokens.Semantic.running.color : DesignTokens.Text.secondary.color
            )
            .fixedSize()
        }
        // Keep the status column aligned when a nested detail opens.
        Image(systemName: viewed ? "eye" : "chevron.right")
          .font(.system(size: viewed ? 10 : 9, weight: .medium))
          .frame(width: 12)
          .foregroundStyle(
            viewed ? DesignTokens.Text.primary.color : DesignTokens.Text.tertiary.color
          )
          .opacity(viewed || depth == 0 ? 1 : 0)
          .accessibilityHidden(true)
      }
      .lineLimit(1)
      .font(.system(size: 11, weight: .medium))
      .padding(.horizontal, DesignTokens.SidebarGeometry.subcallPadding)
      .frame(minHeight: DesignTokens.SidebarGeometry.subcallRowHeight)
      .background {
        if let warning, call.pendingWarning != 0 {
          shape.fill(warning.tone.color.opacity(0.09))
        } else if viewed {
          shape.fill(DesignTokens.Fill.rowSelected.color.opacity(0.75))
            .overlay {
              shape.strokeBorder(
                DesignTokens.Stroke.selectedRim.color,
                lineWidth: contrast == .increased ? 1 : 0.5)
            }
        }
      }
      .overlay {
        if focusedCall == call.id {
          shape.strokeBorder(DesignTokens.Semantic.accent.color, lineWidth: 2)
        }
      }
      .contentShape(Rectangle())
    }
    .buttonStyle(SidebarRowStyle(radius: DesignTokens.Radius.compact, pressScale: 0.992))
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
    .padding(.leading, SidebarTrack.Kind.subcall.inset + SidebarTrack.Kind.subcall.width)
    .padding(.trailing, 2)
  }
}

/// Keep one independent flow rail per set of siblings. The continuation
/// under a nested group belongs to the enclosing list, not its first child.
private struct SubcallLevel<Label: View>: View {
  let branches: [SubcallBranch]
  let selected: UInt64?
  let contrast: ColorSchemeContrast
  let depth: Int
  let label: (WorkspaceSnapshot.Subcall, Int) -> Label

  var body: some View {
    VStack(spacing: 0) {
      ForEach(branches) { branch in
        let last = branch.id == branches.last?.id
        let waiting = WorkspacePresentation.subcallWarning(branch.call) == .waitingStdin
        let signal: SidebarTrack.State =
          waiting ? .waiting : branch.call.isRunning ? .running : .idle
        label(branch.call, depth)
          .flowDestination(running: signal == .running)
          .overlay(alignment: .leading) {
            SidebarTrack(
              kind: .subcall, last: last,
              state: branch.id == selected ? signal : .idle, contrast: contrast)
          }
        if !branch.children.isEmpty {
          // Align the next rail with the center of the parent icon. Beyond
          // two indents the row names the parent to keep narrow columns usable.
          let indent: CGFloat = depth < 2 ? DesignTokens.SidebarGeometry.subcallDepthIndent : 0
          Self(
            branches: branch.children, selected: selected, contrast: contrast, depth: depth + 1,
            label: label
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
              .stroke(
                DesignTokens.Stroke.tree.color,
                lineWidth: contrast == .increased ? 1.4 : 1)
            }
            .allowsHitTesting(false)
            .accessibilityHidden(true)
          }
        }
      }
    }
    .flowRail()
  }
}
