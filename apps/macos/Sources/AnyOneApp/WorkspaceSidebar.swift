import Observation
import SwiftUI

@Observable @MainActor
final class SidebarState {
  var content = WorkspaceSidebarContent()
  var version = ""
  var now = Date()
  var subcallNow = Date()
  var canManage = false
  var daemonRestartRequested = false
  var focusRequest = 0
  var expandedSubcalls: Set<UUID> = []
  var viewedSubcallID: UInt64?
  @ObservationIgnored var onSubcallTick: ((Date) -> Void)?
  @ObservationIgnored let projectAnchors = NSMapTable<NSNumber, NSView>.strongToWeakObjects()
  @ObservationIgnored private(set) var sessionTimeRefresh: Timer?
  @ObservationIgnored private(set) var subcallTimeRefresh: Timer?

  func updateTimeRefresh(windowVisible: Bool, sidebarVisible: Bool, runningDrawer: Bool) {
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
  @FocusState private var focusedSession: UUID?
  @FocusState private var addProjectFocused: Bool

  var body: some View {
    VStack(spacing: 0) {
      VStack(spacing: 3) {
        HStack(spacing: 8) {
          Image(systemName: "chevron.right.2")
            .font(.system(size: 20, weight: .semibold))
            .foregroundStyle(.blue)
            .accessibilityHidden(true)
          Text("One").font(.system(size: 30, weight: .semibold))
        }
        if !state.version.isEmpty {
          Text("v\(state.version)")
            .font(.system(size: 11, design: .monospaced))
            .foregroundStyle(.secondary)
        }
      }
      .padding(.top, 21)
      .padding(.bottom, 20)

      HStack {
        Text("当前项目 \(state.content.groups.count) · \(state.content.sessionCount) 会话")
          .font(.system(size: 12, weight: .semibold))
          .foregroundStyle(.secondary)
          .accessibilityAddTraits(.isHeader)
        Spacer(minLength: 4)
        plus("添加项目", action: addProject)
          .disabled(!state.canManage)
          .focusable(interactions: .activate)
          .focused($addProjectFocused)
      }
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
        Text("\(state.content.runningCount) 运行中")
          .font(.system(size: 11))
          .foregroundStyle(.secondary)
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
    VStack(spacing: 0) {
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
                .foregroundStyle(Color(red: 0.60, green: 0.75, blue: 0.89))
              Text(group.name)
                .font(.system(size: 13, weight: .semibold))
                .lineLimit(1)
              if group.git.isReady, let branch = group.git.branch {
                Text(branch)
                  .font(.system(size: 10, weight: .medium, design: .monospaced))
                  .foregroundStyle(Color(red: 0.88, green: 0.67, blue: 0.77))
                  .lineLimit(1)
                  .truncationMode(.middle)
                  .padding(.horizontal, 5)
                  .padding(.vertical, 2)
                  .background(.white.opacity(0.07), in: RoundedRectangle(cornerRadius: 4))
                  .frame(maxWidth: 100, alignment: .leading)
                  .help(branch)
              }
              Spacer(minLength: 0)
            }
            .contentShape(Rectangle())
            .frame(height: 32)
          }
          .buttonStyle(.plain)
          .accessibilityLabel(group.name)
          .accessibilityValue(projectAccessibility(group))
          Button {
            newTerminal(group.id)
          } label: {
            Image(systemName: "terminal")
              .font(.system(size: 12, weight: .medium))
              .frame(width: 24, height: 24)
              .contentShape(Rectangle())
          }
          .buttonStyle(.plain)
          .focusable(interactions: .activate)
          .help("新建终端（⌘T）")
          .accessibilityLabel("在\(group.name)新建终端")
          plus("在\(group.name)新建会话") { newSession(group.id) }
            .help("新建会话（按住 ⌥ 选择工作目录）")
        }
        .padding(.horizontal, 9)
        .contextMenu {
          Button("移除项目") { removeProject(group.id) }
        }

        if !group.collapsed, group.git.isReady {
          WorkspaceGitSummaryRow(
            summary: group.git,
            showsShortcut: group.sessions.contains { $0.id == state.content.selected }
          ) { openChanges(group.id) }
        }
      }
      .background(WorkspaceProjectAnchor(id: group.id, state: state))

      if !group.collapsed, !group.sessions.isEmpty {
        VStack(spacing: 2) {
          ForEach(group.sessions) { session in
            VStack(spacing: 1) {
              sessionRow(session)
              if !session.subcalls.isEmpty || session.extraRunningSubcalls > 0 {
                WorkspaceSidebarSubcalls(state: state, row: session, openSubcall: openSubcall)
              }
            }
          }
        }
        .padding(.horizontal, 5)
        .padding(.bottom, 5)
      }
    }
    .background(.white.opacity(0.035), in: RoundedRectangle(cornerRadius: 9))
    .overlay(RoundedRectangle(cornerRadius: 9).strokeBorder(.white.opacity(0.09)))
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
        Image(systemName: AgentAppearance.symbol(row.agent))
          .font(.system(size: 12, weight: .medium))
          .foregroundStyle(Color(red: 0.68, green: 0.79, blue: 0.92))
          .frame(width: 25, height: 25)
          .background(.white.opacity(0.05), in: RoundedRectangle(cornerRadius: 6))
          .accessibilityHidden(true)
        VStack(alignment: .leading, spacing: 4) {
          HStack(spacing: 5) {
            Text(row.title)
              .font(.system(size: 12, weight: row.unread ? .bold : selected ? .semibold : .regular))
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
              Text(model).fontDesign(.monospaced).lineLimit(1)
            }
          }
          .font(.system(size: 10))
          .foregroundStyle(.secondary)
        }
      }
      .padding(.horizontal, 7)
      .frame(height: 47)
      .background(
        selected ? Color(red: 0.17, green: 0.22, blue: 0.31) : .clear,
        in: RoundedRectangle(cornerRadius: 7)
      )
      .overlay(
        RoundedRectangle(cornerRadius: 7)
          .strokeBorder(
            focusedSession == row.id
              ? .accentColor
              : selected ? Color(red: 0.39, green: 0.51, blue: 0.69) : .clear)
      )
      .contentShape(Rectangle())
    }
    .buttonStyle(.plain)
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

  private func statusDot(_ status: WorkspaceSessionStatus) -> some View {
    let color = Color(
      red: Double((status.rgb >> 16) & 0xff) / 255,
      green: Double((status.rgb >> 8) & 0xff) / 255,
      blue: Double(status.rgb & 0xff) / 255)
    return Circle()
      .fill(status.hollow ? .clear : color)
      .overlay(Circle().strokeBorder(color, lineWidth: 1))
      .frame(width: 6, height: 6)
      .accessibilityHidden(true)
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
