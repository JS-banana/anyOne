import Observation
import SwiftUI

@Observable @MainActor
final class SidebarState {
  var content = WorkspaceSidebarContent() {
    didSet {
      if oldValue.selected != content.selected { revealSelection() }
    }
  }
  var subcallNow = Date()
  var currentProjectID: Int64?
  var canManage = false
  var companionMotion = true
  var showsCompanion = true
  var animateBridge = false
  var noticePose: CompanionArtwork.Pose?
  var lowPower = ProcessInfo.processInfo.isLowPowerModeEnabled
  private var tracksVisible = false
  var daemonRestartRequested = false
  var focusRequest = 0
  private(set) var revealRequest = 0

  // An explicit jump may target a selected row the user scrolled away from.
  func revealSelection() {
    if content.selected != nil { revealRequest &+= 1 }
  }

  var expandedSubcalls: Set<UUID> = []
  var viewedSubcallID: UInt64?
  @ObservationIgnored var onSubcallTick: ((Date) -> Void)?
  @ObservationIgnored weak var companion: CompanionView?
  @ObservationIgnored let sessionAnchors = NSMapTable<NSUUID, NSView>.strongToWeakObjects()
  @ObservationIgnored let projectAnchors = NSMapTable<NSNumber, NSView>.strongToWeakObjects()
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
    if windowVisible, runningDrawer || (sidebarVisible && content.hasVisibleRunningSubcalls) {
      if subcallTimeRefresh == nil {
        refreshSubcallTime()
        subcallTimeRefresh = subcallTimer()
      }
    } else {
      subcallTimeRefresh?.invalidate()
      subcallTimeRefresh = nil
    }
  }

  func showsFlow(reduceMotion: Bool) -> Bool { tracksVisible && !reduceMotion && !lowPower }

  func stopTimeRefresh() {
    updateTimeRefresh(windowVisible: false, sidebarVisible: false, runningDrawer: false)
  }

  private func refreshSubcallTime() {
    let now = Date()
    subcallNow = now
    onSubcallTick?(now)
  }

  private func subcallTimer() -> Timer {
    let timer = Timer(timeInterval: 1, repeats: true) { [weak self] timer in
      guard let self else {
        timer.invalidate()
        return
      }
      MainActor.assumeIsolated { self.refreshSubcallTime() }
    }
    timer.tolerance = 0.1
    RunLoop.main.add(timer, forMode: .common)
    return timer
  }
}

struct WorkspaceSidebar: View {
  static let headerHeight: CGFloat = 112
  static let badgeSize: CGFloat = 48
  static let badgeInset: CGFloat = 7
  let state: SidebarState
  var addProject: () -> Void = {}
  var dropProject: (URL) -> Void = { _ in }
  @State private var targetingFolder = false
  var toggleProject: (Int64) -> Void = { _ in }
  var newSession: (Int64) -> Void = { _ in }
  var newTerminal: (Int64) -> Void = { _ in }
  var removeProject: (Int64) -> Void = { _ in }
  var archiveFinished: (WorkspaceSidebarContent.Group) -> Void = { _ in }
  var selectSession: (UUID) -> Void = { _ in }
  var jumpToActivity: (WorkspaceSidebarContent.Activity.Kind) -> Void = { _ in }
  var visitBridge: (BridgePoint) -> Void = { _ in }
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
  @Environment(\.colorSchemeContrast) private var systemContrast
  @Environment(\.accessibilityReduceMotion) private var reduceMotion
  var previewContrast: ColorSchemeContrast?
  private var contrast: ColorSchemeContrast { previewContrast ?? Theme.contrast(systemContrast) }
  @FocusState private var focusedSession: UUID?
  @FocusState private var addProjectFocused: Bool

  private func header(width: CGFloat) -> some View {
    let badges = state.content.activity.badges
    let empty = state.content.groups.isEmpty
    let mood: CompanionArtwork.Pose =
      switch badges.first?.kind {
      case .waiting: .waiting
      case .completed: .finished
      case .working: .working
      case nil:
        state.content.bridge.isEmpty
          && state.content.groups.contains(where: {
            $0.sessions.contains { $0.status.hollow }
          }) ? .sleeping : .idle
      }
    return VStack(spacing: 0) {
      if state.showsCompanion {
        ZStack(alignment: .top) {
          badge(state.noticePose ?? mood)
            .padding(.top, Self.badgeInset)
          SidebarSignal(
            members: state.content.bridge, selected: state.content.selected,
            animate: state.animateBridge && !reduceMotion, visit: visitBridge
          )
          .disabled(!state.canManage)
        }
        .frame(height: Self.headerHeight - 24)
      }
      HStack(spacing: 4) {
        if !badges.isEmpty {
          ForEach(badges, id: \.kind) { badge in
            let color = badge.kind.tint.color
            Button {
              jumpToActivity(badge.kind)
            } label: {
              Text(verbatim: badge.text)
                .font(.system(size: 11, weight: .semibold).monospacedDigit())
                .foregroundStyle(color)
                .fixedSize()
                .padding(.horizontal, width < 280 ? 3 : width < 320 ? 4 : 7)
                .frame(height: 24)
                .background(color.opacity(0.105), in: RoundedRectangle(cornerRadius: 7))
                .contentShape(Rectangle())
            }
            .buttonStyle(SidebarRowStyle(radius: 7))
            .disabled(!state.canManage)
            .accessibilityLabel(badge.label)
            .accessibilityHint("按会话顺序循环定位")
            .help("前往下一个\(badge.kind.rawValue)的会话（共 \(badge.count) 个）")
          }
        } else {
          Text(empty ? "拖入文件夹添加项目" : "暂无活动")
            .font(.system(size: 12, weight: .medium))
            .foregroundStyle(.secondary)
            .lineLimit(1)
            .accessibilityAddTraits(.isHeader)
        }
        Spacer(minLength: 0)
        projectButton(
          "folder.badge.plus", "添加项目", text: width >= 300 ? "添加项目" : nil, action: addProject
        )
        .help("添加项目（⇧⌘O）")
        .focused($addProjectFocused)
      }
      .padding(.horizontal, 10)
      .frame(height: state.showsCompanion ? 24 : 38)
    }
  }

  private func badge(_ mood: CompanionArtwork.Pose) -> some View {
    let title = "查看此刻"
    return Button(action: showCompanion) {
      CompanionBadge(mood: mood) { state.companion = $0 }
        .frame(width: Self.badgeSize, height: Self.badgeSize)
        .allowsHitTesting(false)
        .contentShape(Rectangle())
    }
    .buttonStyle(.plain)
    .disabled(!state.canManage)
    .help(title)
    .accessibilityLabel("a 精灵，" + title)
    .accessibilityValue(mood.rawValue)
    .contextMenu {
      Toggle("伙伴动效", isOn: Binding(get: { state.companionMotion }, set: setCompanionMotion))
    }
  }

  var body: some View {
    GeometryReader { geometry in
      VStack(spacing: 0) {
        header(width: geometry.size.width)

        ScrollViewReader { scroll in
          ScrollView {
            VStack(spacing: 8) {
              ForEach(state.content.groups) { group in
                projectGroup(group, width: geometry.size.width)
              }
            }
            .padding(.top, 6)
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
    let updating = state.content.daemonUpdating || state.daemonRestartRequested
    return HStack(spacing: 5) {
      footerButton("gearshape", "设置", "⌘,", action: openSettings)
      footerButton("keyboard", "键盘快捷键", "⌘/", action: showShortcuts)
        .background(WorkspaceControlAnchor(register: registerShortcuts).allowsHitTesting(false))
      Spacer(minLength: 3)
      if state.content.daemonOutdated || updating {
        Button(updating ? "正在更新…" : "守护进程待更新", action: restartDaemon)
          .buttonStyle(.bordered)
          .controlSize(.small)
          .disabled(updating || !state.content.daemonAliveSessionsValid)
      }
    }
    .foregroundStyle(.secondary)
    .padding(.horizontal, 11)
    .frame(height: 38)
    .background(.primary.opacity(0.025))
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

  private func projectGroup(_ group: WorkspaceSidebarContent.Group, width: CGFloat) -> some View {
    let accent = SidebarAppearance.accent(group.id)
    let active = group.sessions.contains { $0.id == state.content.selected }
    let folded = group.foldedActivity
    let trunk = SidebarTrack.State.trunk(group.sessions)
    return VStack(spacing: 0) {
      VStack(spacing: 0) {
        HStack(spacing: 3) {
          Button {
            withAnimation(reduceMotion ? nil : SidebarAppearance.ease) { toggleProject(group.id) }
          } label: {
            HStack(spacing: width < 280 ? 5 : 7) {
              Text(group.name.prefix(1).uppercased())
                .font(.system(size: 13, weight: .bold))
                .foregroundStyle(Theme.projectLetter)
                .frame(width: 22, height: 22)
                .background(accent, in: RoundedRectangle(cornerRadius: 6))
                .accessibilityHidden(true)
              Text(group.name)
                .font(.system(size: 14, weight: .semibold))
                .lineLimit(1)
                .truncationMode(.middle)
                .layoutPriority(1)
                .help(group.name)
              if let folded {
                Text(verbatim: folded.text)
                  .font(.system(size: 11, weight: .medium).monospacedDigit())
                  .foregroundStyle(folded.kind.tint.color)
                  .fixedSize()
              } else if width >= 280, group.git.isReady, let branch = group.git.branch {
                Text(branch)
                  .font(.system(size: 11, weight: .medium, design: .monospaced))
                  .foregroundStyle(Theme.branch.color)
                  .lineLimit(1)
                  .truncationMode(.middle)
                  .padding(.horizontal, 5)
                  .padding(.vertical, 2)
                  .background(.primary.opacity(0.07), in: RoundedRectangle(cornerRadius: 4))
                  .frame(minWidth: 36, maxWidth: 96, alignment: .leading)
                  .help("项目根目录分支 " + branch)
              }
              Spacer(minLength: 0)
              Image(systemName: "chevron.right")
                .font(.system(size: 11, weight: .semibold))
                .rotationEffect(.degrees(group.collapsed ? 0 : 90))
                .frame(width: 13)
                .foregroundStyle(.secondary)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .frame(height: SidebarAppearance.projectHeader)
            .contentShape(Rectangle())
          }
          .buttonStyle(.plain)
          .accessibilityLabel(group.name)
          .accessibilityValue(
            [projectAccessibility(group), folded?.label].compactMap { $0 }.joined(separator: "，")
          )
          .help(
            [group.name, group.git.branch.map { "项目根目录分支 " + $0 }]
              .compactMap { $0 }.joined(separator: " · "))
          projectButton("terminal", "在\(group.name)新建终端") { newTerminal(group.id) }
            .help("新建终端（⌘T）")
          projectButton("plus", "在\(group.name)新建会话", text: width >= 360 ? "会话" : nil) {
            newSession(group.id)
          }
          .help("新建会话（按住 ⌥ 选择工作目录）")
        }
        .padding(.leading, 5)
        .padding(.trailing, 3)
        .background(
          state.currentProjectID == group.id ? accent.opacity(0.08) : .clear,
          in: SidebarAppearance.row
        )
        .contextMenu {
          Button("将已结束的会话移入历史…") { archiveFinished(group) }
            .disabled(group.finishedRuns.isEmpty)
          Divider()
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
            .fill(
              (trunk.tint ?? SidebarAppearance.connector).opacity(contrast == .increased ? 1 : 0.64)
            )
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
            let track = SidebarTrack.State(session.status)
            VStack(spacing: 0) {
              sessionRow(session)
                .padding(.vertical, 2)
                .flowDestination(running: track == .running)
              if !session.subcalls.isEmpty || session.extraRunningSubcalls > 0 {
                WorkspaceSidebarSubcalls(
                  state: state, row: session, openSubcall: openSubcall, contrast: contrast)
              }
            }
            .overlay(alignment: .leading) {
              SidebarTrack(
                kind: .session, last: session.id == group.sessions.last?.id,
                state: track, contrast: contrast)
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
      origin: CGPoint(x: SidebarAppearance.sessionInset, y: SidebarAppearance.trunkStart)
    )
    .animation(reduceMotion ? nil : SidebarAppearance.ease, value: group.git.showsChanges)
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
          .foregroundStyle(warning.tone.color)
      }
      Spacer(minLength: 0)
    }
    .font(.system(size: 11, weight: .medium))
    .padding(.horizontal, 12)
    .padding(.vertical, 6)
    .accessibilityElement(children: .ignore)
    .accessibilityLabel(details)
    .help(details)
  }

  private func projectAccessibility(_ group: WorkspaceSidebarContent.Group) -> String {
    let expanded = group.collapsed ? "已折叠" : "已展开"
    return group.git.branch.map { "\(expanded)，项目根目录分支 \($0)" } ?? expanded
  }

  private func sessionRow(_ row: WorkspaceSidebarContent.Row) -> some View {
    let selected = state.content.selected == row.id
    let hint = state.content.positionHint(for: row.id)
    // A fixed timestamp needs no recurring refresh while the sidebar is idle.
    let timestamp = row.lastActive.formatted(date: .abbreviated, time: .shortened)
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
              .font(.system(size: 13, weight: row.unread ? .bold : .regular))
              .lineLimit(1)
              .frame(minWidth: row.inShell ? 44 : 0, maxWidth: .infinity, alignment: .leading)
            if row.inShell {
              ViewThatFits(in: .horizontal) {
                Text("终端内运行").fixedSize()
                Text("终端内").fixedSize()
              }
              .font(.system(size: 11, weight: .medium))
              .help("终端内运行")
              .foregroundStyle(.secondary)
              .padding(.horizontal, 5)
              .padding(.vertical, 2)
              .background(.primary.opacity(0.07), in: Capsule())
            }
            Text(WorkspacePresentation.localTime(row.lastActive))
              .monospacedDigit()
              .help(timestamp)
              .font(.system(size: 11))
              .foregroundStyle(.secondary)
              .fixedSize()
          }
          HStack(spacing: 5) {
            statusDot(row.status)
            Text(row.status.unreadResult ? "未读" : row.status.text)
              .help(row.status.text)
              .foregroundStyle(
                row.status.running
                  ? Theme.highlight.color
                  : row.status.needsInput || row.status.unreadResult
                    ? row.status.tone.color : Color.secondary
              )
              .fixedSize()
            if let directory = row.directory, let label = directory.label {
              HStack(spacing: 4) {
                Image(systemName: "folder")
                ViewThatFits(in: .horizontal) {
                  if let model = row.model {
                    HStack(spacing: 5) {
                      Text(verbatim: label)
                      Text("·")
                      Text(model).fontDesign(.monospaced)
                    }
                    .fixedSize()
                  }
                  Text(verbatim: label).fixedSize()
                  Text(
                    verbatim: WorkspaceDirectory.display(
                      (directory.path as NSString).lastPathComponent)
                  )
                  .lineLimit(1).truncationMode(.middle)
                }
              }
              .help([directory.description, row.model].compactMap { $0 }.joined(separator: "\n"))
            } else if let model = row.model, !model.isEmpty {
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
                .font(.system(size: 11, weight: .medium, design: .rounded))
                .monospacedDigit()
                .fixedSize()
                .help(hint.help)
            }
          }
          .font(.system(size: 11))
          .foregroundStyle(.secondary)
        }
      }
      .opacity(row.hasExited ? (contrast == .increased ? 0.82 : 0.65) : 1)
      .padding(.leading, 6)
      .padding(.trailing, 9)
      .frame(height: SidebarAppearance.sessionHeight - 4)
      .background {
        if selected {
          SidebarAppearance.row.fill(Theme.rowSelection.color.opacity(0.78))
        }
      }
      .overlay {
        if focusedSession == row.id {
          SidebarAppearance.row.strokeBorder(Color.accentColor, lineWidth: 2)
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
    .padding(.leading, 24)
    .accessibilityLabel(row.title)
    .accessibilityValue(
      [
        AgentAppearance.name(row.agent), row.status.text,
        row.unread && !row.status.unreadResult ? "未读" : nil, row.model,
        row.inShell ? "终端内运行" : nil, row.isDefault ? "默认预设" : nil,
        row.directory?.description, timestamp, hint?.help,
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
    let color = status.running ? SidebarAppearance.highlight : status.tone.color
    Circle()
      .fill(status.hollow ? .clear : color)
      .overlay(Circle().strokeBorder(color, lineWidth: 1))
      .frame(width: 7, height: 7)
      .accessibilityHidden(true)
  }

  private func projectButton(
    _ symbol: String, _ label: String, text: String? = nil, action: @escaping () -> Void
  ) -> some View {
    Button(action: action) {
      HStack(spacing: 3) {
        Image(systemName: symbol).font(.system(size: 13, weight: .medium))
        if let text { Text(text).font(.system(size: 11, weight: .medium)) }
      }
      .fixedSize()
      .padding(.horizontal, text == nil ? 0 : 4)
      .frame(minWidth: 24, minHeight: 24)
      .contentShape(Rectangle())
    }
    .buttonStyle(SidebarRowStyle(radius: 5))
    .focusable(interactions: .activate)
    .foregroundStyle(symbol == "plus" ? Theme.link.color : Color.secondary)
    .accessibilityLabel(label)
    .help(label)
    .disabled(!state.canManage)
  }
}
