import Observation
import SwiftUI

@Observable @MainActor
final class SidebarState {
  var content = WorkspaceSidebarContent() {
    didSet {
      if oldValue.selected != content.selected {
        sessionSelectedAt = content.selected == nil ? nil : CACurrentMediaTime()
        revealSelection()
      }
    }
  }
  @ObservationIgnored private(set) var sessionSelectedAt: CFTimeInterval?
  // Finished calls have no clock. Their rail must observe selection directly.
  private(set) var callSelectedAt: CFTimeInterval?
  var now = Date()
  var subcallNow = Date()
  var canManage = false
  var companionMotion = true
  private var tracksVisible = false
  var daemonRestartRequested = false
  var focusRequest = 0
  private(set) var revealRequest = 0

  // An explicit jump may target a selected row the user scrolled away from.
  func revealSelection() {
    if content.selected != nil { revealRequest &+= 1 }
  }

  var expandedSubcalls: Set<UUID> = []
  var viewedSubcallID: UInt64? {
    didSet {
      if oldValue != viewedSubcallID {
        callSelectedAt = viewedSubcallID == nil ? nil : CACurrentMediaTime()
      }
    }
  }
  @ObservationIgnored var onSubcallTick: ((Date) -> Void)?
  @ObservationIgnored weak var companion: CompanionView?
  @ObservationIgnored let sessionAnchors = NSMapTable<NSUUID, NSView>.strongToWeakObjects()
  @ObservationIgnored let projectAnchors = NSMapTable<NSNumber, NSView>.strongToWeakObjects()
  @ObservationIgnored private(set) var sessionTimeRefresh: Timer?
  @ObservationIgnored private(set) var subcallTimeRefresh: Timer?
  @ObservationIgnored private var watching:
    (session: UUID, core: UInt64, since: Date, listedSince: Date?)?

  // Visibility changes between scans count too. Opening the list or returning
  // to this window starts a new interval for the current attachment.
  func watchSubcalls(
    of session: WorkspaceSnapshot.Session?, listed: Bool = true, now: Date = Date()
  ) {
    guard let session, let core = session.coreID, !session.displaced else {
      watching = nil
      return
    }
    if watching?.session != session.id || watching?.core != core {
      watching = (session.id, core, now, listed ? now : nil)
    } else if listed != (watching?.listedSince != nil) {
      watching?.listedSince = listed ? now : nil
    }
  }

  @discardableResult
  func observeSubcalls(in snapshot: WorkspaceSnapshot, after previous: WorkspaceSnapshot?)
    -> WorkspaceSnapshot.Subcall?
  {
    let retained = expandedSubcalls.filter { snapshot.subcallsBySession[$0]?.isEmpty == false }
    if retained != expandedSubcalls { expandedSubcalls = retained }
    guard let previous, let watching, snapshot.appActive, snapshot.focused == watching.session,
      let calls = snapshot.subcallsBySession[watching.session]
    else { return nil }
    let parent = watching.session
    let prior = previous.subcallsBySession[parent] ?? []
    let fresh = calls.filter { call in
      call.isRunning && call.startedAt >= watching.since && !prior.contains { $0.id == call.id }
    }
    guard !fresh.isEmpty else { return nil }
    if let since = watching.listedSince, !expandedSubcalls.contains(parent),
      fresh.contains(where: { $0.startedAt >= since })
    {
      expandedSubcalls.insert(parent)
    }
    // An automatic detail needs a continuous, foreground attachment. A
    // sidebar expansion alone never grants permission to switch readers.
    guard previous.appActive, previous.focused == parent,
      previous.sessions.contains(where: {
        $0.id == parent && $0.coreID == watching.core && !$0.displaced
      }),
      snapshot.sessions.contains(where: {
        $0.id == parent && $0.coreID == watching.core && !$0.displaced
      })
    else { return nil }
    return fresh.first(where: \.hasAutomaticDetails)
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
  var dropProject: (URL) -> Void = { _ in }
  @State private var targetingFolder = false
  var toggleProject: (Int64) -> Void = { _ in }
  var newSession: (Int64) -> Void = { _ in }
  var newTerminal: (Int64) -> Void = { _ in }
  var removeProject: (Int64) -> Void = { _ in }
  var selectSession: (UUID) -> Void = { _ in }
  var jumpToActivity: () -> Void = {}
  var showCompanion: () -> Void = {}
  var setCompanionMotion: @MainActor @Sendable (Bool) -> Void = { _ in }
  var cancelGuide: () -> Void = {}
  var renameSession: (UUID) -> Void = { _ in }
  var closeSession: (UUID) -> Void = { _ in }
  var openSubcall: (WorkspaceSnapshot.Subcall) -> Void = { _ in }
  var openChanges: (Int64) -> Void = { _ in }
  var restartDaemon: () -> Void = {}
  var openSettings: () -> Void = {}
  var showShortcuts: () -> Void = {}
  var registerShortcuts: (NSView) -> Void = { _ in }
  var toggleSidebar: () -> Void = {}
  @Environment(\.colorSchemeContrast) private var systemContrast
  @Environment(\.accessibilityReduceMotion) private var reduceMotion
  var previewContrast: ColorSchemeContrast?
  private var contrast: ColorSchemeContrast { previewContrast ?? systemContrast }
  @FocusState private var focusedSession: UUID?
  @FocusState private var addProjectFocused: Bool

  private var header: some View {
    let activity = state.content.activity
    let empty = state.content.groups.isEmpty
    let mood: CompanionMood =
      !activity.waiting.isEmpty
      ? .waiting
      : !activity.completed.isEmpty ? .finished : !activity.working.isEmpty ? .working : .resting
    let color = SidebarAppearance.color(mood.tint)
    return VStack(spacing: 0) {
      ZStack(alignment: .bottom) {
        SidebarSignal(
          working: !activity.working.isEmpty, waiting: !activity.waiting.isEmpty,
          animate: state.showsFlow(reduceMotion: reduceMotion)
        )
        .frame(height: 21)
        .accessibilityHidden(true)
        .allowsHitTesting(false)

        VStack(spacing: 0) {
          HStack(spacing: 7) {
            if !empty { badge(mood, size: 46) }
            Text("项目")
              .font(.system(size: 13, weight: .semibold))
              .accessibilityAddTraits(.isHeader)
            if !empty {
              Text("\(state.content.groups.count)")
                .font(.system(size: 12, weight: .medium).monospacedDigit())
                .accessibilityLabel("\(state.content.groups.count) 个项目")
            }
            Spacer(minLength: 1)
            if activity.next != nil {
              Button(action: jumpToActivity) {
                HStack(spacing: 4) {
                  Circle().fill(color).frame(width: 5, height: 5)
                  Text(activity.label)
                    .font(.system(size: 11, weight: .medium).monospacedDigit())
                    .foregroundStyle(color)
                    .lineLimit(1).minimumScaleFactor(0.85)
                }
                .padding(.horizontal, 6)
                .frame(height: 24)
                .background(color.opacity(0.085), in: Capsule())
                .contentShape(Rectangle())
              }
              .buttonStyle(SidebarRowStyle(radius: 10))
              .help("前往活动会话（⇧⌘J），优先处理等待输入的会话")
              .accessibilityLabel(activity.label)
              .accessibilityHint("按会话顺序切换，优先显示等待输入的会话")
            }
            plus("添加项目", action: addProject)
              .disabled(!state.canManage)
              .focusable(interactions: .activate)
              .focused($addProjectFocused)
          }
          .foregroundStyle(.secondary)
          .padding(.leading, empty ? 15 : 9)
          .padding(.trailing, 14)
          .frame(height: empty ? 45 : 58)
          if empty {
            badge(mood, size: 94)
              .padding(.top, 7)
              .padding(.bottom, 2)
          }
        }
        .padding(.bottom, empty ? 4 : 8)
      }
      if empty {
        Text("把项目文件夹拖到这里")
          .font(.system(size: 12))
          .foregroundStyle(.secondary)
          .padding(.top, 8)
      }
    }
    .padding(.bottom, 5)
    .background(
      RadialGradient(
        colors: [color.opacity(0.09), .clear], center: empty ? .center : .leading,
        startRadius: 0, endRadius: empty ? 125 : 104)
    )
  }

  private func badge(_ mood: CompanionMood, size: CGFloat) -> some View {
    let empty = state.content.groups.isEmpty
    let active = state.content.activity.next != nil
    let title =
      empty
      ? "选择项目文件夹"
      : state.content.selected != nil
        ? "指向当前会话或输入位置"
        : active ? "定位活动会话" : state.companionMotion && !reduceMotion ? "和伙伴打招呼" : "选择启动预设"
    return Button(action: empty ? addProject : showCompanion) {
      CompanionBadge(mood: mood) { state.companion = $0 }
        .frame(width: size, height: size)
        .allowsHitTesting(false)
        .contentShape(Rectangle())
    }
    .buttonStyle(.plain)
    .disabled(!state.canManage)
    .help(title)
    .accessibilityLabel(title)
    .contextMenu {
      Toggle("伙伴动效", isOn: Binding(get: { state.companionMotion }, set: setCompanionMotion))
    }
  }

  var body: some View {
    VStack(spacing: 0) {
      header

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
        .onChange(of: state.revealRequest) {
          if let id = state.content.selected {
            withAnimation(reduceMotion ? nil : SidebarAppearance.ease) { scroll.scrollTo(id) }
          }
        }
      }

      Divider()
      footer
    }
    .background(WorkspaceBackdrop(area: .sidebar, highContrast: contrast == .increased))
    .overlay {
      if targetingFolder {
        RoundedRectangle(cornerRadius: 10, style: .continuous)
          .fill(SidebarAppearance.highlight.opacity(0.06))
          .strokeBorder(
            SidebarAppearance.highlight, style: StrokeStyle(lineWidth: 1.5, dash: [6, 4])
          )
          .padding(6).allowsHitTesting(false).accessibilityHidden(true)
      }
    }
    .dropDestination(for: URL.self) { urls, _ in
      guard state.canManage, urls.count == 1, let folder = urls.first, folder.isFileURL,
        folder.host?.isEmpty != false || folder.host == "localhost"
      else { return false }
      dropProject(folder)
      return true
    } isTargeted: {
      targetingFolder = $0
    }
    .onChange(of: reduceMotion) { cancelGuide() }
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

  private var footer: some View {
    let total = state.content.sessionCount
    let running = state.content.runningCount
    let calls = state.content.runningSubcalls
    let updating = state.content.daemonUpdating || state.daemonRestartRequested
    let summary = [
      "\(total) 会话",
      running > 0 ? "\(running) 运行中" : nil,
      calls > 0 ? "\(calls) 子调用" : nil,
    ].compactMap { $0 }.joined(separator: " · ")

    return HStack(spacing: 3) {
      if state.content.daemonOutdated || updating {
        Button(updating ? "正在更新…" : "守护进程待更新", action: restartDaemon)
          .buttonStyle(.bordered)
          .controlSize(.small)
          .disabled(updating || !state.content.daemonAliveSessionsValid)
      } else if total > 0 {
        Circle()
          .fill(running + calls > 0 ? SidebarAppearance.highlight : .secondary.opacity(0.7))
          .frame(width: 5, height: 5)
          .padding(.trailing, 4)
          .accessibilityHidden(true)
        ViewThatFits(in: .horizontal) {
          Text(summary).fixedSize()
          Text(running > 0 ? "\(running) 运行中" : "\(total) 会话").fixedSize()
        }
        .font(.system(size: 11, weight: .medium).monospacedDigit())
        .accessibilityLabel(summary)
        .help(summary)
      }
      Spacer(minLength: 3)
      footerButton("command", "键盘快捷键", "⌘/", action: showShortcuts)
        .background(WorkspaceControlAnchor(register: registerShortcuts).allowsHitTesting(false))
      footerButton("sidebar.left", "收起边栏", "⌃⌘S", action: toggleSidebar)
      footerButton("gearshape", "设置", "⌘,", action: openSettings)
    }
    .foregroundStyle(.secondary)
    .padding(.leading, 15)
    .padding(.trailing, 9)
    .frame(height: 38)
    .background(.black.opacity(0.06))
  }

  private func footerButton(
    _ symbol: String, _ title: String, _ shortcut: String, action: @escaping () -> Void
  ) -> some View {
    Button(action: action) {
      Image(systemName: symbol)
        .font(.system(size: 13, weight: .medium))
        .frame(width: 27, height: 26)
        .contentShape(Rectangle())
    }
    .buttonStyle(SidebarRowStyle(radius: 6))
    .help("\(title)（\(shortcut)）")
    .accessibilityLabel(title)
    .accessibilityHint(shortcut)
    .disabled(!state.canManage)
  }

  private func projectGroup(_ group: WorkspaceSidebarContent.Group) -> some View {
    let accent = SidebarAppearance.accent(group.id)
    let active = group.sessions.contains { $0.id == state.content.selected }
    let shape = SidebarAppearance.card
    return VStack(spacing: 0) {
      VStack(spacing: 0) {
        HStack(spacing: 3) {
          Button {
            withAnimation(reduceMotion ? nil : SidebarAppearance.ease) { toggleProject(group.id) }
          } label: {
            HStack(spacing: 7) {
              Image(systemName: "chevron.right")
                .font(.system(size: 9, weight: .semibold))
                .rotationEffect(.degrees(group.collapsed ? 0 : 90))
                .frame(width: 13)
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
            .frame(height: SidebarAppearance.projectHeader)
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
        .background(accent.opacity(active ? 0.055 : 0.02))
        .contextMenu {
          Button("移除项目") { removeProject(group.id) }
        }

        if group.collapsed, group.runningSubcalls > 0 || group.warning != nil {
          collapsedActivity(group)
        }
        if !group.collapsed, group.git.showsChanges {
          WorkspaceGitSummaryRow(
            summary: group.git,
            showsShortcut: active
          ) { openChanges(group.id) }
          .transition(.opacity)
        }
      }
      .overlay(alignment: .leading) {
        if !group.collapsed, !group.sessions.isEmpty {
          Rectangle()
            .fill(SidebarAppearance.connector.opacity(contrast == .increased ? 1 : 0.64))
            .frame(width: 1)
            .padding(.leading, SidebarAppearance.trunkX)
            .padding(.top, SidebarAppearance.trunkStart)
            .allowsHitTesting(false)
            .accessibilityHidden(true)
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
        .padding(.horizontal, SidebarAppearance.sessionInset)
        .transition(.opacity)
        .padding(.bottom, 5)
      }
    }
    .flowRail(
      .session, visible: state.showsFlow(reduceMotion: reduceMotion),
      selectedAt: state.sessionSelectedAt,
      origin: CGPoint(x: SidebarAppearance.sessionInset, y: SidebarAppearance.trunkStart)
    )
    .animation(reduceMotion ? nil : SidebarAppearance.ease, value: group.git.showsChanges)
    .background(.white.opacity(0.026))
    .clipShape(shape)
    .overlay(
      shape.strokeBorder(
        active
          ? accent.opacity(contrast == .increased ? 0.8 : 0.28)
          : .white.opacity(contrast == .increased ? 0.34 : 0.085)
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
    let hint = state.content.positionHint(for: row.id)
    let relativeTime = WorkspacePresentation.relativeTime(since: row.lastActive, now: state.now)
    return Button {
      selectSession(row.id)
    } label: {
      HStack(spacing: 8) {
        SidebarAgentMark(agent: row.agent)
        VStack(alignment: .leading, spacing: 4) {
          HStack(spacing: 5) {
            Text(row.title)
              .truncationMode(row.agent == "shell" ? .middle : .tail)
              .help(row.title)
              .font(.system(size: 13, weight: row.unread ? .bold : selected ? .semibold : .regular))
              .lineLimit(1)
              .frame(maxWidth: .infinity, alignment: .leading)
            if row.inShell {
              Text("终端内运行")
                .font(.system(size: 9, weight: .medium))
                .foregroundStyle(.secondary)
                .padding(.horizontal, 5)
                .padding(.vertical, 2)
                .background(.white.opacity(0.07), in: Capsule())
                .fixedSize()
            }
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
            }
            if let hint {
              Spacer(minLength: 0)
              Text(verbatim: hint.label)
                .font(.system(size: 10, weight: .medium, design: .rounded))
                .monospacedDigit()
                .fixedSize()
                .help(hint.help)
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
            focusedSession == row.id
              ? Color.accentColor
              : SidebarAppearance.color(0x7395bb).opacity(contrast == .increased ? 1 : 0.64),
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
        row.inShell ? "终端内运行" : nil, row.isDefault ? "默认预设" : nil,
        relativeTime, hint?.help,
      ]
      .compactMap { $0 }.joined(separator: "，")
    )
    .accessibilityAddTraits(selected ? .isSelected : [])
    .contextMenu {
      Button("改名") { renameSession(row.id) }
      Divider()
      Button(row.closeTitle ?? "关闭中") { closeSession(row.id) }
        .disabled(row.closeTitle == nil)
    }
    .background {
      WorkspaceControlAnchor { view in
        state.sessionAnchors.setObject(view, forKey: row.id as NSUUID)
      }.allowsHitTesting(false)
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
