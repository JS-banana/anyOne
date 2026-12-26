import Observation
import SwiftUI

@Observable @MainActor
final class SidebarState {
  struct PickedDirectory: Equatable {
    let project: Int64
    let root: String
    let cwd: String
  }
  var pickedDirectory: PickedDirectory?
  var content = WorkspaceSidebarContent() {
    didSet {
      if oldValue.selected != content.selected { revealSelection() }
    }
  }
  var subcallNow = Date()
  var lowBalances: [UUID: WorkspaceTitleBarContent.Quota] = [:]
  var canManage = false
  var companionMotion = true
  var showsCompanion = true
  var animateFlow = false
  var pointing = false
  var notice: CompanionNotice?
  var lowPower = ProcessInfo.processInfo.isLowPowerModeEnabled
  private var tracksVisible = false
  var daemonRestartRequested = false
  var focusRequest = 0
  private(set) var revealRequest = 0
  private(set) var projectToReveal: Int64?

  // An explicit jump may target a selected row the user scrolled away from.
  func revealSelection() {
    guard content.selected != nil else { return }
    projectToReveal = nil
    revealRequest &+= 1
  }

  func revealProject(_ id: Int64) {
    projectToReveal = id
    revealRequest &+= 1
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

  func showsFlow(reduceMotion: Bool) -> Bool {
    animateFlow && tracksVisible && !pointing && !reduceMotion && !lowPower
  }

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
  enum ProjectAction { case chooseDirectory, reveal, copy, archive, remove }
  struct Stage {
    let compact: Bool
    var badgeSize: CGFloat { compact ? 32 : 38 }
    var badgeInset: CGFloat { compact ? 4 : 6 }
    var height: CGFloat { badgeInset + badgeSize + 30 }
  }
  let state: SidebarState
  var addProject: () -> Void = {}
  var dropProject: (URL) -> Void = { _ in }
  @State private var targetingFolder = false
  var toggleProject: (Int64) -> Void = { _ in }
  var newSession: (Int64) -> Void = { _ in }
  var openPickedDirectory: (SidebarState.PickedDirectory) -> Void = { _ in }
  var newTerminal: (Int64?) -> Void = { _ in }
  var openActivity: (WorkspaceSidebarContent.Activity.Kind?) -> Void = { _ in }
  var openHistory: () -> Void = {}
  var registerActivity: (NSView) -> Void = { _ in }
  var manageProject: (WorkspaceSidebarContent.Group, ProjectAction) -> Void = { _, _ in }
  var selectSession: (UUID) -> Void = { _ in }
  var visitBridge: (BridgePoint) -> Void = { _ in }
  var showCompanion: () -> Void = {}
  var openNotice: () -> Void = {}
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

  private func header(width: CGFloat, stage: Stage) -> some View {
    let badges = state.content.activity.badges
    let mood: CompanionArtwork.Pose =
      switch badges.first?.kind {
      case .waiting: .waiting
      case .completed: .finished
      case .working: .working
      case nil:
        state.content.bridge.allSatisfy { $0.status == .quiet }
          && state.content.groups.contains(where: {
            $0.sessions.contains { $0.status.hollow }
          }) ? .sleeping : .idle
      }
    return VStack(spacing: 0) {
      if state.showsCompanion {
        ZStack(alignment: .top) {
          badge(state.notice?.pose ?? mood, size: stage.badgeSize)
            .padding(.top, stage.badgeInset)
          if state.content.bridge.count > 1 {
            SidebarSignal(
              points: state.content.bridge, selected: state.content.selectedProjectID,
              visit: visitBridge
            )
            .disabled(!state.canManage)
          }
          if let notice = state.notice {
            let start = (width + stage.badgeSize) / 2 + 7
            let room = max(0, width - start - 8)
            CompanionBubble(notice: notice, open: openNotice)
              .frame(width: room, height: stage.badgeSize, alignment: .leading)
              .position(x: start + room / 2, y: stage.badgeInset + stage.badgeSize / 2)
          }
        }
        .frame(
          height: state.content.bridge.count < 2
            ? stage.badgeInset + stage.badgeSize + 10 : stage.height,
          alignment: .top)
      }
      let inset = SidebarAppearance.inset(for: width)
      HStack(spacing: 0) {
        ForEach(WorkspaceSidebarContent.Activity.counterOrder, id: \.self) { kind in
          let count = state.content.activity[kind].count
          let enabled = count > 0
          Button {
            openActivity(kind)
          } label: {
            HStack(spacing: width < 280 ? 3 : 5) {
              Text(verbatim: count > 99 ? "99+" : String(count))
                .font(.system(size: width < 280 ? 12 : 14, weight: .semibold).monospacedDigit())
                .foregroundStyle(enabled ? kind.tint.color : Theme.neutral.color)
              Text(kind.rawValue)
                .font(.system(size: width < 280 ? 11 : 12, weight: .medium))
                .foregroundStyle(enabled ? Color.primary : Theme.neutral.color)
            }
            .lineLimit(1)
            .minimumScaleFactor(0.92)
            .frame(maxWidth: .infinity, minHeight: 32)
            .contentShape(Rectangle())
          }
          .buttonStyle(SidebarRowStyle(radius: 8))
          .disabled(!state.canManage || !enabled)
          .accessibilityLabel("\(kind.rawValue)，\(count) 个会话")
          .accessibilityHint("打开\(kind.rawValue)列表")
          .help("查看\(kind.rawValue)的会话")
          Divider().frame(height: 12)
        }
        projectButton("list.bullet", "全部活动") { openActivity(nil) }
          .background(WorkspaceControlAnchor(register: registerActivity).allowsHitTesting(false))
          .disabled(badges.isEmpty)
          .frame(width: width < 280 ? 28 : 34)
      }
      .frame(height: 33)
      .background(.primary.opacity(0.045), in: RoundedRectangle(cornerRadius: 9))
      .overlay {
        RoundedRectangle(cornerRadius: 9)
          .strokeBorder(
            Theme.separator.color.opacity(contrast == .increased ? 1 : 0.38),
            lineWidth: contrast == .increased ? 1 : 0.5)
      }
      .padding(.horizontal, inset)
      .padding(.top, state.showsCompanion ? 0 : 9)
      let projects = state.content.groups.count
      let sessions = state.content.groups.reduce(0) { $0 + $1.sessions.count }
      HStack(spacing: 4) {
        let counts = HStack(spacing: 6) {
          Text("项目 \(projects)").font(.system(size: 12, weight: .semibold).monospacedDigit())
          if width >= 288 {
            Text("·  \(sessions) 个会话")
              .font(.system(size: 12).monospacedDigit())
              .lineLimit(1)
          }
        }
        .foregroundStyle(Theme.neutral.color)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("\(projects) 个项目，\(sessions) 个会话")
        .accessibilityAddTraits(.isHeader)
        if state.content.bridge.count == 1, let point = state.content.bridge.first {
          Button {
            visitBridge(point)
          } label: {
            counts.frame(minHeight: SidebarArch.targetSize).contentShape(Rectangle())
          }
          .buttonStyle(.plain)
          .accessibilityHint("展开并定位项目，保留当前会话")
          .help("定位项目 \(point.help)")
          .disabled(!state.canManage)
        } else {
          counts.help("\(projects) 个项目，\(sessions) 个主会话")
        }
        Spacer(minLength: 0)
        projectButton(
          "plus", "添加项目", text: "添加项目", tint: Theme.link.color, action: addProject
        )
        .help("添加项目（⇧⌘O）")
        .focused($addProjectFocused)
      }
      .padding(.leading, inset + 4)
      .padding(.trailing, inset)
      .frame(height: stage.compact ? 35 : 40)
    }
  }

  private func badge(_ mood: CompanionArtwork.Pose, size: CGFloat) -> some View {
    let title = "查看此刻"
    return Button(action: showCompanion) {
      CompanionBadge(mood: mood) { state.companion = $0 }
        .frame(width: size, height: size)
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
        header(width: geometry.size.width, stage: Stage(compact: geometry.size.height < 500))

        ScrollViewReader { scroll in
          ScrollView {
            VStack(spacing: 11) {
              ForEach(state.content.groups) { group in
                projectGroup(group, width: geometry.size.width)
                  .id(group.id)
              }
            }
            .padding(.horizontal, SidebarAppearance.inset(for: geometry.size.width))
            .padding(.bottom, 12)
          }
          .sidebarFlow(
            enabled: state.content.selectedProjectID != nil
              && state.showsFlow(reduceMotion: reduceMotion),
            selected: state.content.selected, project: state.content.selectedProjectID
          )
          .onChange(of: focusedSession) { _, id in
            if let id { scroll.scrollTo(id) }
          }
          .onChange(of: state.revealRequest) {
            if let project = state.projectToReveal {
              withAnimation(reduceMotion ? nil : SidebarAppearance.ease) {
                scroll.scrollTo(project, anchor: .top)
              }
            } else if let id = state.content.selected {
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
      footerButton("command", "键盘快捷键", "⌘/", action: showShortcuts)
        .background(WorkspaceControlAnchor(register: registerShortcuts).allowsHitTesting(false))
      Spacer(minLength: 3)
      if state.content.daemonOutdated || updating {
        Button(updating ? "正在更新…" : "守护进程待更新", action: restartDaemon)
          .buttonStyle(.bordered)
          .controlSize(.small)
          .disabled(updating || !state.content.daemonAliveSessionsValid)
      } else {
        projectButton("clock.arrow.circlepath", "历史会话", text: "历史会话", action: openHistory)
          .help("历史会话（⌘Y）")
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
    let accent = SidebarAppearance.folderColor(group.id)
    let active = state.content.selectedProjectID == group.id
    let branch = group.git.isReady ? group.git.branch : nil
    // Reserve room for the action buttons and a readable branch name
    // even with a title made entirely of full-width characters.
    let inline = width >= 320 && CGFloat(group.name.count) * 14 <= width - 230
    let point = group.collapsed ? BridgePoint(group) : nil
    return VStack(spacing: 0) {
      VStack(spacing: 0) {
        HStack(spacing: 2) {
          Button {
            withAnimation(reduceMotion ? nil : SidebarAppearance.ease) { toggleProject(group.id) }
          } label: {
            HStack(spacing: width < 280 ? 5 : 7) {
              Image(systemName: "chevron.right")
                .font(.system(size: 10, weight: .semibold))
                .rotationEffect(.degrees(group.collapsed ? 0 : 90))
                .frame(width: 10)
                .foregroundStyle(Theme.neutral.color)
              Image(systemName: "folder")
                .font(.system(size: 13, weight: .medium))
                .foregroundStyle(active ? accent : Theme.neutral.color)
                .frame(width: 15)
              Text(group.name)
                .font(.system(size: 14, weight: .semibold))
                .lineLimit(1)
                .truncationMode(.middle)
                .layoutPriority(1)
              if inline, let branch {
                HStack(spacing: 5) {
                  Image(systemName: "arrow.triangle.branch").font(.system(size: 10))
                    .foregroundStyle(Theme.branch.color)
                  Text(branch)
                    .font(.system(size: 11, weight: .medium, design: .monospaced))
                    .lineLimit(1)
                    .truncationMode(.middle)
                }
                .foregroundStyle(Theme.neutral.color)
                .padding(.horizontal, 5)
                .frame(height: 21)
                .background(.primary.opacity(0.06), in: RoundedRectangle(cornerRadius: 5))
                .help(
                  [group.git.worktree.map(WorkspaceDirectory.display), branch]
                    .compactMap { $0 }.joined(separator: " · "))
              }
              Spacer(minLength: 0)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .frame(height: SidebarAppearance.projectHeader)
            .contentShape(Rectangle())
          }
          .buttonStyle(.plain)
          .accessibilityLabel(group.name)
          .accessibilityValue(
            [
              group.collapsed ? "已折叠" : "已展开", branch.map { "\(group.git.scope) 分支 \($0)" },
              point?.detail, WorkspaceDirectory.display(group.root),
            ]
            .compactMap { $0 }.joined(separator: "，")
          )
          .help(
            [group.name, branch, WorkspaceDirectory.display(group.root)].compactMap { $0 }
              .joined(separator: "\n"))
          projectButton("terminal", "在\(group.name)新建终端") { newTerminal(group.id) }
          projectButton("plus", "在\(group.name)新建会话", tint: active ? accent : Theme.neutral.color) {
            newSession(group.id)
          }
          .help("新建会话（按住 ⌥ 选择工作目录）")
          Menu {
            projectMenu(group)
          } label: {
            Image(systemName: "ellipsis")
              .font(.system(size: 13, weight: .medium))
              .frame(width: 24, height: 24)
              .contentShape(Rectangle())
          }
          .menuStyle(.borderlessButton)
          .menuIndicator(.hidden)
          .frame(width: 24, height: 24)
          .accessibilityLabel("管理项目 \(group.name)")
          .help("管理项目 \(group.name)")
        }
        .padding(.leading, 11)
        .padding(.trailing, 5)
        .background(active ? accent.opacity(0.105) : Color.primary.opacity(0.023))
        .contextMenu { projectMenu(group) }
        .disabled(!state.canManage)

        if state.content.selected != nil, let picked = state.pickedDirectory,
          picked.project == group.id, picked.root.utf8.elementsEqual(group.root.utf8)
        {
          HStack(spacing: 6) {
            Button {
              openPickedDirectory(picked)
            } label: {
              let folder = picked.cwd.split(separator: "/").suffix(2).joined(separator: "/")
              Label("在 \(WorkspaceDirectory.display(folder)) 新建…", systemImage: "plus")
                .font(.system(size: 12, weight: .medium))
                .lineLimit(1).truncationMode(.middle)
                .frame(maxWidth: .infinity, alignment: .leading)
                .contentShape(Rectangle())
            }
            .foregroundStyle(Theme.link.color)
            .help(WorkspaceDirectory.display(picked.cwd))
            .accessibilityLabel("在 \(WorkspaceDirectory.display(picked.cwd)) 新建会话")
            Button {
              state.pickedDirectory = nil
            } label: {
              Image(systemName: "xmark").font(.system(size: 10, weight: .semibold))
                .foregroundStyle(Theme.neutral.color).frame(width: 24, height: 24)
            }
            .accessibilityLabel("收起新建入口")
          }
          .buttonStyle(.plain)
          .padding(.leading, 18).padding(.trailing, 6).frame(height: 29)
          .background(Theme.link.color.opacity(0.06))
          .disabled(!state.canManage)
        }

        if let point, point.status != .quiet {
          collapsedActivity(group, point: point)
        }
        if group.git.isReady || group.git.failed || group.git.refreshing {
          WorkspaceGitSummaryRow(
            summary: group.git, branch: inline ? nil : branch,
            showsShortcut: group.sessions.contains { $0.id == state.content.selected }
          ) { openChanges(group.id) }
          .disabled(!state.canManage)
          .transition(.opacity)
        }
      }
      .background {
        WorkspaceControlAnchor { view in
          state.projectAnchors.setObject(view, forKey: NSNumber(value: group.id))
        }
        .allowsHitTesting(false)
      }

      if !group.collapsed, !group.sessions.isEmpty {
        VStack(spacing: 0) {
          ForEach(group.sessions) { session in
            let track: SidebarTrack.State = session.displaced ? .idle : .init(session.status)
            VStack(spacing: 0) {
              sessionRow(session, width: width)
                .padding(.vertical, 3)
                .flowDestination(running: track == .running, session: session.id)
              if !session.subcalls.isEmpty || session.extraRunningSubcalls > 0 {
                WorkspaceSidebarSubcalls(
                  state: state, row: session, openSubcall: openSubcall, contrast: contrast)
              }
            }
            .overlay(alignment: .leading) {
              SidebarTrack(
                kind: .session, last: session.id == group.sessions.last?.id,
                state: state.content.selected == session.id ? track : .idle, contrast: contrast)
            }
          }
        }
        .flowRail(project: group.id)
        .padding(.horizontal, SidebarAppearance.sessionInset)
        .transition(.opacity)
        .padding(.bottom, 4)
      }
    }
    .clipShape(SidebarAppearance.projectCard)
    .background {
      SidebarAppearance.projectCard.fill(Theme.projectCard.color)
        .shadow(color: .black.opacity(contrast == .increased ? 0 : 0.08), radius: 4, y: 2)
    }
    .overlay {
      SidebarAppearance.projectCard.strokeBorder(
        (active ? accent : Theme.separator.color).opacity(
          contrast == .increased ? 1 : active ? 0.32 : 0.50),
        lineWidth: contrast == .increased ? 1.25 : 0.75)
    }
    .animation(reduceMotion ? nil : SidebarAppearance.ease, value: group.git.isReady)
  }

  @ViewBuilder
  private func projectMenu(_ group: WorkspaceSidebarContent.Group) -> some View {
    let path = WorkspaceDirectory.display(group.root)
    Text("项目根  \(path.count > 52 ? "…" + path.suffix(51) : path)").help(path)
    Divider()
    Button("选择工作目录新建…", systemImage: "folder.badge.plus") {
      manageProject(group, .chooseDirectory)
    }
    Divider()
    Button("在访达中显示", systemImage: "folder") { manageProject(group, .reveal) }
    Button("拷贝目录路径", systemImage: "doc.on.doc") { manageProject(group, .copy) }
    Divider()
    Button("将已结束的会话移入历史…", systemImage: "archivebox") { manageProject(group, .archive) }
      .disabled(group.finishedRuns.isEmpty)
    Button("移除项目…", systemImage: "minus.circle", role: .destructive) {
      manageProject(group, .remove)
    }
  }

  private func collapsedActivity(_ group: WorkspaceSidebarContent.Group, point: BridgePoint)
    -> some View
  {
    let alerts = group.alerts
    let running = group.runningSubcalls
    let details =
      ([point.detail, running > 0 ? "\(running) 个子调用运行中" : nil].compactMap { $0 } + alerts)
      .joined(separator: "\n")
    return HStack(spacing: 8) {
      Text(point.detail)
        .foregroundStyle(point.status.color)
        .fixedSize()
      if !alerts.isEmpty && point.status != .alert {
        Label("\(alerts.count) 个告警", systemImage: "exclamationmark.triangle.fill")
          .foregroundStyle(Theme.amber.color)
      } else if running > 0 {
        Text("\(running) 个子调用运行中").foregroundStyle(Theme.neutral.color)
      }
      Spacer(minLength: 0)
    }
    .lineLimit(1)
    .font(.system(size: 11, weight: .medium).monospacedDigit())
    .padding(.horizontal, 12)
    .padding(.bottom, 6)
    .accessibilityElement(children: .ignore)
    .accessibilityLabel(details)
    .help(details)
  }

  private func sessionRow(_ row: WorkspaceSidebarContent.Row, width: CGFloat) -> some View {
    let selected = state.content.selected == row.id
    let hint = state.content.positionHint(for: row.id)
    let low = state.lowBalances[row.id]
    let replaceTime = width < 314 || hint != nil || row.directoryLabel != nil
    let status = row.displaced ? "已在别处打开" : row.status.unreadResult ? "本轮结束 · 未读" : row.status.text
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
              .font(.system(size: 13, weight: row.unread || selected ? .semibold : .medium))
              .foregroundStyle(row.hasExited ? Theme.neutral.color : .primary)
              .lineLimit(1)
              .frame(minWidth: row.inShell ? 44 : 0, maxWidth: .infinity, alignment: .leading)
            if row.inShell {
              ViewThatFits(in: .horizontal) {
                Text("终端内").fixedSize()
                Image(systemName: "terminal")
              }
              .font(.system(size: 11, weight: .medium))
              .help("终端内运行")
              .foregroundStyle(Theme.neutral.color)
              .padding(.horizontal, 5)
              .padding(.vertical, 2)
              .background(.primary.opacity(0.07), in: Capsule())
            }
            if replaceTime, let low {
              lowBalance(low)
            } else {
              Text(WorkspacePresentation.localTime(row.lastActive))
                .monospacedDigit()
                .help(timestamp)
                .font(.system(size: 11))
                .foregroundStyle(Theme.neutral.color)
                .fixedSize()
            }
          }
          HStack(spacing: 5) {
            let label = row.directoryLabel
            if row.displaced {
              Text(status).fixedSize()
            } else {
              statusDot(row.status)
              Text(status)
                .foregroundStyle(
                  row.status.running
                    ? Theme.highlight.color
                    : row.status.needsInput || row.status.unreadResult || row.status.failed
                      ? row.status.tone.color : Theme.neutral.color
                )
                .fontWeight(.medium)
                .fixedSize()
            }
            if let label {
              Text(verbatim: "·  \(label)").lineLimit(1).truncationMode(.middle)
            } else if let model = row.model, !model.isEmpty {
              ViewThatFits(in: .horizontal) {
                Text(verbatim: "·  \(model)").lineLimit(1).truncationMode(.middle)
                  .frame(minWidth: 48, alignment: .leading)
                Color.clear.frame(width: 0, height: 0)
              }
            }
            if !replaceTime, let low {
              Spacer(minLength: 0)
              lowBalance(low)
            } else if let hint {
              Spacer(minLength: 0)
              Text(verbatim: hint.label)
                .font(.system(size: 11, weight: .medium, design: .rounded))
                .monospacedDigit()
                .fixedSize()
                .help(hint.help)
            }
          }
          .font(.system(size: 11))
          .foregroundStyle(Theme.neutral.color)
        }
      }
      .padding(.leading, SidebarAppearance.sessionIconInset)
      .padding(.trailing, 9)
      .frame(height: SidebarAppearance.sessionHeight - 6)
      .background {
        if selected {
          SidebarAppearance.row.fill(Theme.rowSelection.color)
            .strokeBorder(Theme.link.color.opacity(contrast == .increased ? 1 : 0.45))
            .overlay(alignment: .leading) {
              Capsule().fill(Theme.link.color).frame(width: 2, height: 30).padding(.leading, 3)
            }
        }
      }
      .overlay {
        if focusedSession == row.id {
          SidebarAppearance.row.strokeBorder(Color.accentColor, lineWidth: 2)
        }
      }
      .contentShape(Rectangle())
    }
    .buttonStyle(SidebarRowStyle(radius: 9))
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
    .help(
      [
        row.title, row.directory?.description, row.model, low?.accessibilityLabel,
        low != nil && replaceTime ? timestamp : nil,
      ].compactMap { $0 }.joined(separator: "\n")
    )
    .accessibilityLabel(row.title)
    .accessibilityValue(
      [
        AgentAppearance.name(row.agent), status,
        row.unread && !row.status.unreadResult ? "未读" : nil, row.model,
        row.inShell ? "终端内运行" : nil, row.isDefault ? "默认预设" : nil,
        row.directory?.description, timestamp, hint?.help, low?.accessibilityLabel,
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

  private func lowBalance(_ limit: WorkspaceTitleBarContent.Quota) -> some View {
    Text("\(limit.window.rawValue) \(limit.display.value.rawValue) \(limit.displayText)")
      .font(.system(size: 11, weight: .medium).monospacedDigit())
      .foregroundStyle(limit.severity == .red ? Theme.error.color : Theme.amber.color)
      .fixedSize()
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
    if status.needsInput || status.failed || status.unreadResult {
      Image(
        systemName: status.unreadResult ? "checkmark.circle.fill" : "exclamationmark.circle.fill"
      )
      .font(.system(size: 10, weight: .semibold)).foregroundStyle(color)
      .accessibilityHidden(true)
    } else {
      Circle()
        .fill(status.hollow || status.ready ? .clear : color)
        .strokeBorder(status.ready ? Theme.neutral.color : color, lineWidth: 1)
        .frame(width: 7, height: 7)
        .accessibilityHidden(true)
    }
  }

  private func projectButton(
    _ symbol: String, _ label: String, text: String? = nil,
    tint: Color = Theme.neutral.color, action: @escaping () -> Void
  ) -> some View {
    Button(action: action) {
      HStack(spacing: 3) {
        Image(systemName: symbol).font(.system(size: 13, weight: .medium))
        if let text { Text(text).font(.system(size: 12, weight: .medium)) }
      }
      .fixedSize()
      .padding(.horizontal, text == nil ? 0 : 7)
      .frame(minWidth: 24, minHeight: text == nil ? 24 : 27)
      .contentShape(Rectangle())
    }
    .buttonStyle(SidebarRowStyle(radius: 5))
    .focusable(interactions: .activate)
    .foregroundStyle(tint)
    .accessibilityLabel(label)
    .help(label)
    .disabled(!state.canManage)
  }
}
