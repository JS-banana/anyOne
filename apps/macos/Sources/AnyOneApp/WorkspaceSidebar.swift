import Observation
import SwiftUI

@Observable @MainActor
final class SidebarState {
  var content = WorkspaceSidebarContent() {
    didSet {
      if oldValue.selected != content.selected {
        sessionSelectedAt = content.selected == nil ? nil : CACurrentMediaTime()
      }
    }
  }
  @ObservationIgnored private(set) var sessionSelectedAt: CFTimeInterval?
  // Finished calls have no clock. Their rail must observe selection directly.
  private(set) var callSelectedAt: CFTimeInterval?
  var version = ""
  var now = Date()
  var subcallNow = Date()
  var canManage = false
  private var tracksVisible = false
  var daemonRestartRequested = false
  var focusRequest = 0
  var expandedSubcalls: Set<UUID> = []
  var viewedSubcallID: UInt64? {
    didSet {
      if oldValue != viewedSubcallID {
        callSelectedAt = viewedSubcallID == nil ? nil : CACurrentMediaTime()
      }
    }
  }
  @ObservationIgnored var onSubcallTick: ((Date) -> Void)?
  @ObservationIgnored let projectAnchors = NSMapTable<NSNumber, NSView>.strongToWeakObjects()
  @ObservationIgnored private(set) var sessionTimeRefresh: Timer?
  @ObservationIgnored private(set) var subcallTimeRefresh: Timer?
  @ObservationIgnored private var watching: (session: UUID, core: UInt64, since: Date)?

  // Visibility changes between scans count too. Opening the list or returning
  // to this window starts a new interval for the current attachment.
  func watchSubcalls(of session: WorkspaceSnapshot.Session?, now: Date = Date()) {
    guard let session, let core = session.coreID, !session.displaced else {
      watching = nil
      return
    }
    if watching?.session != session.id || watching?.core != core {
      watching = (session.id, core, now)
    }
  }

  func observeSubcalls(in snapshot: WorkspaceSnapshot, after previous: WorkspaceSnapshot?) {
    let retained = expandedSubcalls.filter { snapshot.subcallsBySession[$0]?.isEmpty == false }
    if retained != expandedSubcalls { expandedSubcalls = retained }
    guard let previous, let watching, snapshot.appActive, snapshot.focused == watching.session
    else { return }
    let parent = watching.session
    guard !expandedSubcalls.contains(parent),
      let calls = snapshot.subcallsBySession[parent]
    else { return }
    let prior = previous.subcallsBySession[parent] ?? []
    if calls.contains(where: { call in
      call.isRunning && call.startedAt >= watching.since && !prior.contains { $0.id == call.id }
    }) {
      expandedSubcalls.insert(parent)
    }
  }

  func updateTimeRefresh(windowVisible: Bool, sidebarVisible: Bool, runningDrawer: Bool) {
    let visible = windowVisible && sidebarVisible
    if tracksVisible != visible { tracksVisible = visible }
    if windowVisible, sidebarVisible, !content.visibleSessions.isEmpty {
      if sessionTimeRefresh == nil {
        now = Date()
        sessionTimeRefresh = timer(every: 60, tolerance: 5) { $0.now = Date() }
      }
    } else {
      sessionTimeRefresh?.invalidate()
      sessionTimeRefresh = nil
    }

    if windowVisible, runningDrawer || (sidebarVisible && content.hasVisibleRunningSubcalls) {
      if subcallTimeRefresh == nil {
        refreshSubcallTime()
        subcallTimeRefresh = timer(every: 1, tolerance: 0.1) { $0.refreshSubcallTime() }
      }
    } else {
      subcallTimeRefresh?.invalidate()
      subcallTimeRefresh = nil
    }
  }

  func showsFlow(reduceMotion: Bool) -> Bool { tracksVisible && !reduceMotion }

  func stopTimeRefresh() {
    updateTimeRefresh(windowVisible: false, sidebarVisible: false, runningDrawer: false)
  }

  private func refreshSubcallTime() {
    let now = Date()
    subcallNow = now
    onSubcallTick?(now)
  }

  private func timer(
    every interval: TimeInterval, tolerance: TimeInterval,
    tick: @escaping @MainActor @Sendable (SidebarState) -> Void
  ) -> Timer {
    let timer = Timer(timeInterval: interval, repeats: true) { [weak self] timer in
      guard let self else {
        timer.invalidate()
        return
      }
      MainActor.assumeIsolated { tick(self) }
    }
    timer.tolerance = tolerance
    RunLoop.main.add(timer, forMode: .common)
    return timer
  }
}

struct WorkspaceSidebar: View {
  let state: SidebarState
  var addProject: () -> Void = {}
  var toggleProject: (Int64) -> Void = { _ in }
  var newSession: (Int64) -> Void = { _ in }
  var newTerminal: (Int64) -> Void = { _ in }
  var removeProject: (Int64) -> Void = { _ in }
  var selectSession: (UUID) -> Void = { _ in }
  var renameSession: (UUID) -> Void = { _ in }
  var closeSession: (UUID) -> Void = { _ in }
  var openSubcall: (WorkspaceSnapshot.Subcall) -> Void = { _ in }
  var openChanges: (Int64) -> Void = { _ in }
  var restartDaemon: () -> Void = {}
  var openSettings: () -> Void = {}
  @Environment(\.colorSchemeContrast) private var systemContrast
  @Environment(\.accessibilityReduceMotion) private var reduceMotion
  var previewContrast: ColorSchemeContrast?
  private var contrast: ColorSchemeContrast { previewContrast ?? systemContrast }
  @FocusState private var focusedSession: UUID?
  @FocusState private var addProjectFocused: Bool

  var body: some View {
    VStack(spacing: 0) {
      SidebarMasthead(version: state.version)

      HStack(spacing: 7) {
        Text("当前项目")
          .font(.system(size: 12, weight: .semibold))
          .accessibilityAddTraits(.isHeader)
        Text("\(state.content.groups.count)")
          .font(.system(size: 10, weight: .semibold, design: .rounded))
          .monospacedDigit()
          .padding(.horizontal, 5)
          .frame(minWidth: 17, minHeight: 17)
          .background(.white.opacity(0.075), in: Capsule())
          .accessibilityLabel("\(state.content.groups.count) 个项目")
        Spacer(minLength: 4)
        Text("\(state.content.sessionCount) 会话")
          .font(.system(size: 11, weight: .medium))
          .monospacedDigit()
        plus("添加项目", action: addProject)
          .disabled(!state.canManage)
          .focusable(interactions: .activate)
          .focused($addProjectFocused)
      }
      .foregroundStyle(.secondary)
      .padding(.horizontal, 14)
      .padding(.bottom, 6)

      ScrollViewReader { scroll in
        ScrollView {
          VStack(spacing: 8) {
            ForEach(state.content.groups) { group in
              projectGroup(group)
            }
          }
          .padding(.horizontal, 9)
          .padding(.bottom, 9)
        }
        .onChange(of: focusedSession) { _, id in
          if let id { scroll.scrollTo(id) }
        }
        .onChange(of: state.content.selected) { _, id in
          if let id { scroll.scrollTo(id) }
        }
      }

      Divider()
      HStack(spacing: 7) {
        Circle()
          .fill(state.content.runningCount > 0 ? Color.blue : Color.secondary)
          .frame(width: 6, height: 6)
          .accessibilityHidden(true)
        let running = "\(state.content.runningCount) 运行中"
        let calls = state.content.runningSubcalls
        let counts = calls > 0 ? "\(running) · \(calls) 子调用" : running
        ViewThatFits(in: .horizontal) {
          Text(counts).fixedSize()
          Text(running).fixedSize()
        }
        .font(.system(size: 11))
        .foregroundStyle(.secondary)
        .accessibilityLabel(counts)
        .help(counts)
        Spacer()
        let updating = state.content.daemonUpdating || state.daemonRestartRequested
        if state.content.daemonOutdated || updating {
          Button(updating ? "正在更新…" : "守护进程待更新", action: restartDaemon)
            .buttonStyle(.bordered)
            .controlSize(.mini)
            .foregroundStyle(.secondary)
            .disabled(updating || !state.content.daemonAliveSessionsValid)
        }
        Button(action: openSettings) {
          Image(systemName: "gearshape")
            .font(.system(size: 12))
            .frame(width: 22, height: 24)
            .foregroundStyle(.secondary)
        }
        .buttonStyle(.borderless)
        .help("设置（⌘,）")
        .accessibilityLabel("设置")
        .disabled(!state.canManage)
      }
      .padding(.horizontal, 15)
      .frame(height: 32)
    }
    .background(Color(red: 0.098, green: 0.103, blue: 0.14))
    .onChange(of: state.focusRequest) {
      let visible = state.content.visibleSessions
      if let selected = state.content.selected, visible.contains(selected) {
        focusedSession = selected
      } else if let first = visible.first {
        focusedSession = first
      } else if state.canManage {
        addProjectFocused = true
      }
    }
  }

  private func projectGroup(_ group: WorkspaceSidebarContent.Group) -> some View {
    let accent = SidebarAppearance.accent(group.id)
    let active = group.sessions.contains { $0.id == state.content.selected }
    let shape = SidebarAppearance.card
    return VStack(spacing: 0) {
      VStack(spacing: 0) {
        HStack(spacing: 3) {
          Button {
            toggleProject(group.id)
          } label: {
            HStack(spacing: 7) {
              Image(systemName: group.collapsed ? "chevron.right" : "chevron.down")
                .font(.system(size: 8, weight: .semibold))
                .frame(width: 10)
                .foregroundStyle(.secondary)
              Image(systemName: "folder")
                .font(.system(size: 12))
                .foregroundStyle(accent)
              Text(group.name)
                .font(.system(size: 14, weight: .semibold))
                .lineLimit(1)
                .truncationMode(.middle)
                .layoutPriority(1)
                .help(group.name)
              if group.git.isReady, let branch = group.git.branch {
                Text(branch)
                  .font(.system(size: 10, weight: .medium, design: .monospaced))
                  .foregroundStyle(Color(red: 0.88, green: 0.67, blue: 0.77))
                  .lineLimit(1)
                  .truncationMode(.middle)
                  .padding(.horizontal, 5)
                  .padding(.vertical, 2)
                  .background(.white.opacity(0.07), in: RoundedRectangle(cornerRadius: 4))
                  .frame(minWidth: 36, maxWidth: 96, alignment: .leading)
                  .help(branch)
              }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .frame(height: 36)
            .contentShape(Rectangle())
          }
          .buttonStyle(.plain)
          .accessibilityLabel(group.name)
          .accessibilityValue(projectAccessibility(group))
          Button {
            newTerminal(group.id)
          } label: {
            Image(systemName: "terminal")
              .font(.system(size: 12, weight: .medium))
              .frame(width: 22, height: 22)
              .background(accent.opacity(0.07), in: RoundedRectangle(cornerRadius: 5))
              .overlay(RoundedRectangle(cornerRadius: 5).strokeBorder(accent.opacity(0.3)))
              .contentShape(Rectangle())
          }
          .buttonStyle(.plain)
          .focusable(interactions: .activate)
          .foregroundStyle(accent)
          .help("新建终端（⌘T）")
          .accessibilityLabel("在\(group.name)新建终端")
          plus("在\(group.name)新建会话") { newSession(group.id) }
            .help("新建会话（按住 ⌥ 选择工作目录）")
        }
        .padding(.horizontal, 10)
        .background(accent.opacity(active ? 0.09 : 0.04))
        .overlay(alignment: .leading) {
          Capsule().fill(accent).frame(width: 3, height: 21).accessibilityHidden(true)
        }
        .contextMenu {
          Button("移除项目") { removeProject(group.id) }
        }

        if group.collapsed, group.runningSubcalls > 0 || group.warning != nil {
          collapsedActivity(group)
        }
        if !group.collapsed, group.git.isReady {
          WorkspaceGitSummaryRow(
            summary: group.git,
            showsShortcut: active
          ) { openChanges(group.id) }
        }
      }
      .background {
        WorkspaceControlAnchor { view in
          state.projectAnchors.setObject(view, forKey: NSNumber(value: group.id))
        }
      }

      if !group.collapsed, !group.sessions.isEmpty {
        VStack(spacing: 0) {
          ForEach(group.sessions) { session in
            let selected = state.content.selected == session.id
            let running = session.status.running || session.runningSubcalls > 0
            VStack(spacing: 0) {
              sessionRow(session)
                .padding(.vertical, 2)
                .flowDestination(running: running, selected: selected)
              if !session.subcalls.isEmpty || session.extraRunningSubcalls > 0 {
                WorkspaceSidebarSubcalls(
                  state: state, row: session, openSubcall: openSubcall, contrast: contrast)
              }
            }
            .overlay(alignment: .leading) {
              SidebarTrack(
                kind: .session, last: session.id == group.sessions.last?.id,
                selected: selected, running: running, contrast: contrast)
            }
          }
        }
        .flowRail(
          .session, visible: state.showsFlow(reduceMotion: reduceMotion),
          selectedAt: state.sessionSelectedAt
        )
        .padding(.horizontal, 5)
        .padding(.bottom, 5)
      }
    }
    .background(.white.opacity(0.032))
    .clipShape(shape)
    .overlay(
      shape.strokeBorder(
        active ? accent.opacity(0.53) : .white.opacity(contrast == .increased ? 0.34 : 0.11)
      )
      .allowsHitTesting(false))
  }

  private func collapsedActivity(_ group: WorkspaceSidebarContent.Group) -> some View {
    let count = group.runningSubcalls
    let alerts = group.alerts
    let details = ([count > 0 ? "\(count) 个子调用运行中" : nil].compactMap { $0 } + alerts)
      .joined(separator: "\n")
    return HStack(spacing: 6) {
      if count > 0 {
        Text("\(count) 个子调用运行中").foregroundStyle(.secondary)
      }
      if let warning = group.warning {
        Label("\(alerts.count) 个告警", systemImage: "exclamationmark.triangle.fill")
          .foregroundStyle(SidebarAppearance.color(warning.rgb))
      }
      Spacer(minLength: 0)
    }
    .font(.system(size: 10, weight: .medium))
    .padding(.horizontal, 12)
    .padding(.vertical, 6)
    .accessibilityElement(children: .ignore)
    .accessibilityLabel(details)
    .help(details)
  }

  private func projectAccessibility(_ group: WorkspaceSidebarContent.Group) -> String {
    let expanded = group.collapsed ? "已折叠" : "已展开"
    return group.git.branch.map { "\(expanded)，分支 \($0)" } ?? expanded
  }

  private func sessionRow(_ row: WorkspaceSidebarContent.Row) -> some View {
    let selected = state.content.selected == row.id
    let relativeTime = WorkspacePresentation.relativeTime(since: row.lastActive, now: state.now)
    return Button {
      selectSession(row.id)
    } label: {
      HStack(spacing: 8) {
        SidebarAgentMark(agent: row.agent)
        VStack(alignment: .leading, spacing: 4) {
          HStack(spacing: 5) {
            Text(row.title)
              .help(row.title)
              .font(.system(size: 13, weight: row.unread ? .bold : selected ? .semibold : .regular))
              .lineLimit(1)
              .frame(maxWidth: .infinity, alignment: .leading)
            Text(relativeTime)
              .font(.system(size: 10))
              .foregroundStyle(.secondary)
              .fixedSize()
          }
          HStack(spacing: 5) {
            statusDot(row.status)
            Text(row.status.text)
              .fixedSize()
            if let model = row.model, !model.isEmpty {
              Text("·").accessibilityHidden(true)
              Text(model)
                .fontDesign(.monospaced)
                .lineLimit(1)
                .truncationMode(.middle)
                .help(model)
            } else if row.isDefault {
              Text("默认")
                .font(.system(size: 9, weight: .medium))
                .padding(.horizontal, 4)
                .padding(.vertical, 1)
                .background(.white.opacity(0.07), in: RoundedRectangle(cornerRadius: 4))
            }
          }
          .font(.system(size: 10))
          .foregroundStyle(.secondary)
        }
      }
      .padding(.leading, 29)
      .padding(.trailing, 9)
      .frame(height: SidebarAppearance.sessionHeight - 4)
      .background {
        if selected {
          SidebarAppearance.row.fill(
            LinearGradient(
              colors: [SidebarAppearance.color(0x324562), SidebarAppearance.color(0x29344b)],
              startPoint: .topLeading, endPoint: .bottomTrailing)
          )
          .shadow(color: SidebarAppearance.highlight.opacity(0.13), radius: 5)
        }
      }
      .overlay {
        if focusedSession == row.id || selected {
          SidebarAppearance.row.strokeBorder(
            focusedSession == row.id ? Color.accentColor : SidebarAppearance.color(0x7395bb),
            lineWidth: focusedSession == row.id || contrast == .increased ? 2 : 1)
        }
      }
      .contentShape(Rectangle())
    }
    .buttonStyle(SidebarRowStyle(radius: 8))
    .focusable(interactions: .activate)
    .focused($focusedSession, equals: row.id)
    .onKeyPress(.return) {
      selectSession(row.id)
      return .handled
    }
    .onKeyPress(keys: [.upArrow, .downArrow], phases: [.down, .repeat]) { press in
      focusedSession = adjacent(to: row.id, offset: press.key == .upArrow ? -1 : 1)
      return .handled
    }
    .accessibilityLabel(row.title)
    .accessibilityValue(
      [
        AgentAppearance.name(row.agent), row.status.text, row.unread ? "未读" : nil, row.model,
        row.isDefault ? "默认预设" : nil,
        relativeTime,
      ]
      .compactMap { $0 }.joined(separator: "，")
    )
    .accessibilityAddTraits(selected ? .isSelected : [])
    .contextMenu {
      Button("改名") { renameSession(row.id) }
      Button("关闭") { closeSession(row.id) }
    }
    .id(row.id)
  }

  private func adjacent(to id: UUID, offset: Int) -> UUID {
    let sessions = state.content.visibleSessions
    guard let index = sessions.firstIndex(of: id), sessions.indices.contains(index + offset)
    else { return id }
    return sessions[index + offset]
  }

  @ViewBuilder
  private func statusDot(_ status: WorkspaceSessionStatus) -> some View {
    let color = SidebarAppearance.color(status.rgb)
    if status.running {
      Image(systemName: "square.grid.2x2.fill").font(.system(size: 8))
        .foregroundStyle(color)
        .accessibilityHidden(true)
    } else {
      Circle()
        .fill(status.hollow ? .clear : color)
        .overlay(Circle().strokeBorder(color, lineWidth: 1))
        .frame(width: 7, height: 7)
        .accessibilityHidden(true)
    }
  }

  private func plus(_ label: String, action: @escaping () -> Void) -> some View {
    Button(action: action) {
      Image(systemName: "plus")
        .font(.system(size: 11, weight: .semibold))
        .frame(width: 22, height: 22)
        .background(.white.opacity(0.07), in: RoundedRectangle(cornerRadius: 5))
        .contentShape(Rectangle())
    }
    .buttonStyle(.plain)
    .accessibilityLabel(label)
    .help(label)
  }
}
