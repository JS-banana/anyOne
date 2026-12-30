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
  var copiedRoot: WorkspaceDirectory?

  func confirmsRootCopy(for group: WorkspaceSidebarContent.Group) -> Bool {
    guard let copiedRoot else { return false }
    return copiedRoot.projectID == group.id && copiedRoot.path.utf8.elementsEqual(group.root.utf8)
  }

  var content = WorkspaceSidebarContent() {
    didSet {
      if oldValue.selected != content.selected { revealSelection() }
    }
  }
  var subcallNow = Date()
  var lowBalances: [UUID: WorkspaceTitleBarContent.Quota] = [:]
  var canManage = false
  var launchProject: Int64?
  var companionMotion = true
  var companionStyle = CompanionStyle()
  var wandering = false
  var showsCompanion = true
  var animateFlow = false
  var allowCompanionTransitions = false
  var pointing = false
  private(set) var noticeID: UInt64 = 0
  var notice: CompanionNotice? {
    didSet { if oldValue != notice { noticeID &+= 1 } }
  }
  var lowPower = ProcessInfo.processInfo.isLowPowerModeEnabled
  private(set) var tracksVisible = false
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
  @ObservationIgnored let launchAnchors = NSMapTable<NSNumber, NSView>.strongToWeakObjects()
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
    var height: CGFloat { compact ? 76 : 88 }
    var sky: CGFloat { height - 28 }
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
  var stroll: () -> Void = {}
  var canInteract: () -> Bool = { false }
  var openNotice: (CompanionNotice) -> Void = { _ in }
  var companionMenu: () -> NSMenu? = { nil }
  var cancelGuide: () -> Void = {}
  var renameSession: (UUID) -> Void = { _ in }
  var closeSession: (UUID) -> Void = { _ in }
  var openSubcall: (WorkspaceSnapshot.Subcall) -> Void = { _ in }
  var openChanges: (Int64) -> Void = { _ in }
  var restartDaemon: () -> Void = {}
  var openSettings: () -> Void = {}
  var showShortcuts: () -> Void = {}
  var registerShortcuts: (NSView) -> Void = { _ in }
  @Environment(\.colorScheme) private var colorScheme
  @Environment(\.colorSchemeContrast) private var systemContrast
  @Environment(\.accessibilityReduceMotion) private var reduceMotion
  var previewContrast: ColorSchemeContrast?
  private var contrast: ColorSchemeContrast { previewContrast ?? Theme.contrast(systemContrast) }
  @FocusState private var focusedSession: UUID?
  @FocusState private var addProjectFocused: Bool

  private func header(width: CGFloat, stage: Stage) -> some View {
    let badges = state.content.activity.badges
    let lane = state.notice.map { CompanionLane($0, content: state.content, width: width) }
    let inset = SidebarAppearance.inset
    let projects = state.content.groups.count
    let sessions = state.content.groups.reduce(0) { $0 + $1.sessions.count }

    return VStack(spacing: 0) {
      if state.showsCompanion {
        let allowCompanionMotion =
          state.allowCompanionTransitions && state.companionMotion && !state.lowPower
          && !reduceMotion && !state.pointing
        ZStack(alignment: .top) {
          CompanionBadge(
            mood: state.notice?.pose ?? state.content.companionPose, lane: lane,
            contrast: contrast == .increased, style: state.companionStyle,
            open: state.canManage ? showCompanion : nil
          ) { view in
            state.companion = view
            view.canInteract = canInteract
            view.menuProvider = companionMenu
            view.wanderChanged = { [weak sidebar = state] in sidebar?.wandering = $0 }
          }
          .frame(width: width, height: stage.height)
          .help("点小卷查看「此刻」（⌥⌘J）。点空地投橡果，右键可开启自由漫游。")
          SidebarSignal(
            points: state.content.bridge, selected: state.content.selectedProjectID,
            visit: visitBridge
          )
          .disabled(!state.canManage)
          if let notice = state.notice, let lane {
            let inset = CompanionLane.inset(width)
            let room = max(0, width - inset - 8)
            CompanionBubble(notice: notice, pointsRight: lane.right) { openNotice(notice) }
              .id(state.noticeID)
              .frame(width: room, height: stage.sky, alignment: lane.right ? .trailing : .leading)
              .position(x: (lane.right ? 8 : inset) + room / 2, y: stage.sky / 2)
              .transition(
                !allowCompanionMotion
                  ? .identity
                  : .asymmetric(
                    insertion: .opacity.combined(with: .scale(scale: 0.94, anchor: .leading))
                      .combined(with: .offset(x: -4)),
                    removal: .opacity))
          }
        }
        .frame(height: stage.height, alignment: .top)
        .animation(
          allowCompanionMotion ? MotionTokens.animation(.panel, reduceMotion: false) : nil,
          value: state.notice)
      }

      if !state.content.groups.isEmpty {
        activityStrip(width: width, badges: badges)
          .padding(.horizontal, inset)
          .padding(.top, state.showsCompanion ? 2 : 8)
      }

      sectionBar(width: width, projects: projects, sessions: sessions, inset: inset, stage: stage)
    }
  }

  private func activityStrip(
    width: CGFloat, badges: [WorkspaceSidebarContent.Activity.Badge]
  ) -> some View {
    let strip = RoundedRectangle(cornerRadius: DesignTokens.Radius.strip, style: .continuous)
    let innerRadius = DesignTokens.Radius.row
    let buttonWidth: CGFloat = width < 276 ? 26 : 30
    // Keep the popover anchor on the same container when the counters
    // replace the idle label and vice versa.
    return VStack(spacing: 0) {
      if badges.isEmpty {
        let allSessions = state.content.groups.flatMap(\.sessions)
        let allReady =
          !allSessions.isEmpty && allSessions.allSatisfy { !$0.displaced && $0.status.ready }
        let statusText = allReady ? "全部就绪" : "暂无活动"
        let dotColor =
          allReady ? DesignTokens.Semantic.success.color : DesignTokens.Text.tertiary.color
        let label = HStack(spacing: 6) {
          Circle()
            .fill(dotColor)
            .frame(width: 6, height: 6)
            .accessibilityHidden(true)
          Text(statusText)
            .font(.system(size: 11.5, weight: .medium))
            .foregroundStyle(
              allReady ? DesignTokens.Text.primary.color : DesignTokens.Text.secondary.color)
          Spacer(minLength: 0)
          if state.showsCompanion {
            Text("此刻")
              .font(.system(size: 11))
              .foregroundStyle(DesignTokens.Text.secondary.color)
            Image(systemName: "chevron.right")
              .font(.system(size: 9, weight: .semibold))
              .foregroundStyle(DesignTokens.Text.tertiary.color)
              .accessibilityHidden(true)
          }
        }
        .padding(.horizontal, 10)
        .frame(maxWidth: .infinity, minHeight: 26)
        .contentShape(Rectangle())

        if state.showsCompanion {
          Button(action: showCompanion) {
            label
          }
          .buttonStyle(SidebarRowStyle(radius: innerRadius))
          .disabled(!state.canManage)
          .accessibilityLabel("\(statusText)，点按查看此刻")
          .help("\(statusText)，点按打开「此刻」")
        } else {
          label
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(statusText)
        }
      } else {
        HStack(spacing: 0) {
          ForEach(WorkspaceSidebarContent.Activity.counterOrder, id: \.self) { kind in
            let count = state.content.activity[kind].count
            let enabled = count > 0
            Button {
              openActivity(kind)
            } label: {
              HStack(alignment: .firstTextBaseline, spacing: width < 276 ? 3 : 4) {
                Text(verbatim: count > 99 ? "99+" : String(count))
                  .font(.system(size: 12, weight: .semibold).monospacedDigit())
                  .foregroundStyle(enabled ? kind.tint.color : DesignTokens.Text.tertiary.color)
                Text(kind.rawValue)
                  .font(.system(size: width < 276 ? 11 : 11.5, weight: .medium))
                  .foregroundStyle(
                    enabled ? DesignTokens.Text.primary.color : DesignTokens.Text.tertiary.color)
              }
              .lineLimit(1)
              .minimumScaleFactor(0.9)
              .frame(maxWidth: .infinity, minHeight: 26)
              .contentShape(Rectangle())
            }
            .buttonStyle(SidebarRowStyle(radius: innerRadius))
            .disabled(!state.canManage || !enabled)
            .accessibilityLabel("\(kind.rawValue)，\(count) 个会话")
            .accessibilityHint("打开\(kind.rawValue)列表")
            .help("查看\(kind.rawValue)的会话")
            Rectangle()
              .fill(DesignTokens.Stroke.subtle.color)
              .frame(width: 0.5, height: 12)
              .accessibilityHidden(true)
          }
          projectButton("list.bullet", "全部活动") { openActivity(nil) }
            .frame(width: buttonWidth)
        }
      }
    }
    .padding(2)
    .frame(height: 30)
    .background(alignment: .trailing) {
      WorkspaceControlAnchor(register: registerActivity)
        .frame(width: buttonWidth)
        .allowsHitTesting(false)
    }
    .background(DesignTokens.Surface.card.color.opacity(0.75), in: strip)
    .overlay {
      strip.strokeBorder(
        DesignTokens.Stroke.hairline.color,
        lineWidth: contrast == .increased ? 1 : 0.5)
    }
  }

  private func sectionBar(
    width: CGFloat, projects: Int, sessions: Int, inset: CGFloat, stage: Stage
  ) -> some View {
    let counts = HStack(spacing: 6) {
      Text("项目")
        .font(.system(size: 11.5, weight: .semibold))
        .foregroundStyle(DesignTokens.Text.secondary.color)
      Text(verbatim: String(projects))
        .font(.system(size: 10.5, weight: .semibold).monospacedDigit())
        .foregroundStyle(DesignTokens.Text.primary.color)
        .padding(.horizontal, 5.5)
        .padding(.vertical, 1)
        .background(
          DesignTokens.Fill.chip.color,
          in: RoundedRectangle(cornerRadius: DesignTokens.Radius.chip, style: .continuous))
      if width >= 268 {
        Text("· \(sessions) 会话")
          .font(.system(size: 11).monospacedDigit())
          .foregroundStyle(DesignTokens.Text.secondary.color)
          .lineLimit(1)
      }
    }
    .accessibilityElement(children: .ignore)
    .accessibilityLabel("\(projects) 个项目，\(sessions) 个会话")
    .accessibilityAddTraits(.isHeader)

    return HStack(spacing: 4) {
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
      addProjectPill
    }
    .padding(.leading, inset + 2)
    .padding(.trailing, inset)
    .frame(height: stage.compact ? 30 : 34)
  }

  private var addProjectPill: some View {
    let shape = RoundedRectangle(cornerRadius: DesignTokens.Radius.compact, style: .continuous)
    return Button(action: addProject) {
      HStack(spacing: 4) {
        Image(systemName: "plus")
          .font(.system(size: 10.5, weight: .semibold))
        Text("添加项目")
          .font(.system(size: 11.5, weight: .medium))
      }
      .foregroundStyle(DesignTokens.Text.primary.color)
      .padding(.horizontal, 8)
      .frame(height: 22)
      .background(DesignTokens.Fill.chip.color, in: shape)
      .overlay {
        shape.strokeBorder(
          DesignTokens.Stroke.hairline.color,
          lineWidth: contrast == .increased ? 1 : 0.5)
      }
      .contentShape(Rectangle())
    }
    .buttonStyle(SidebarRowStyle(radius: DesignTokens.Radius.compact))
    .focusable(interactions: .activate)
    .focused($addProjectFocused)
    .accessibilityLabel("添加项目")
    .help("添加项目（⇧⌘O）")
    .disabled(!state.canManage)
  }

  var body: some View {
    GeometryReader { geometry in
      VStack(spacing: 0) {
        header(width: geometry.size.width, stage: Stage(compact: geometry.size.height < 500))

        ScrollViewReader { scroll in
          ScrollView {
            VStack(spacing: 10) {
              ForEach(state.content.groups) { group in
                projectGroup(group, width: geometry.size.width)
                  .id(group.id)
              }
            }
            .padding(.horizontal, SidebarAppearance.inset)
            .padding(.trailing, 1)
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
            let curve: Animation? =
              (reduceMotion || !state.tracksVisible)
              ? nil : MotionTokens.animation(.disclosure, reduceMotion: false)
            if let project = state.projectToReveal {
              withAnimation(curve) {
                scroll.scrollTo(project, anchor: .top)
              }
            } else if let id = state.content.selected {
              withAnimation(curve) {
                scroll.scrollTo(id)
              }
            }
          }
        }

        Rectangle()
          .fill(DesignTokens.Stroke.hairline.color)
          .frame(height: 0.5)
          .accessibilityHidden(true)
        footer
      }
    }
    .background(WorkspaceBackdrop(area: .sidebar, highContrast: contrast == .increased))
    .overlay {
      if targetingFolder {
        RoundedRectangle(cornerRadius: 10, style: .continuous)
          .fill(DesignTokens.Semantic.accent.color.opacity(0.06))
          .strokeBorder(
            DesignTokens.Semantic.accent.color, style: StrokeStyle(lineWidth: 1.5, dash: [6, 4])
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
    return HStack(spacing: 4) {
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
        projectButton(
          "clock.arrow.circlepath", "历史会话", text: "历史会话",
          tint: DesignTokens.Text.secondary.color, action: openHistory
        )
        .help("历史会话（⌘Y）")
      }
    }
    .foregroundStyle(DesignTokens.Text.secondary.color)
    .padding(.horizontal, 10)
    .frame(height: 34)
    .background(DesignTokens.Surface.chrome.color)
  }

  private func footerButton(
    _ symbol: String, _ title: String, _ shortcut: String, action: @escaping () -> Void
  ) -> some View {
    Button(action: action) {
      Image(systemName: symbol)
        .font(.system(size: 13, weight: .medium))
        .frame(width: 26, height: 24)
        .contentShape(Rectangle())
    }
    .buttonStyle(SidebarRowStyle(radius: DesignTokens.Radius.compact))
    .help("\(title)（\(shortcut)）")
    .accessibilityLabel(title)
    .accessibilityHint(shortcut)
    .disabled(!state.canManage)
  }

  private func projectGroup(_ group: WorkspaceSidebarContent.Group, width: CGFloat) -> some View {
    let folderAccent = SidebarAppearance.folderColor(group.id)
    let active = state.content.selectedProjectID == group.id
    let point = group.collapsed ? BridgePoint(group) : nil
    let showsGitRow = group.git.failed || (!group.git.isReady && group.git.refreshing)
    return VStack(spacing: 0) {
      VStack(spacing: 0) {
        ProjectHeader(
          group: group, active: active, narrow: width < 278,
          launching: state.launchProject == group.id,
          copiedRoot: state.confirmsRootCopy(for: group),
          canManage: state.canManage, contrast: contrast, pointDetail: point?.detail,
          toggle: {
            withAnimation(MotionTokens.animation(.disclosure, reduceMotion: reduceMotion)) {
              toggleProject(group.id)
            }
          },
          changes: { openChanges(group.id) },
          newSession: { newSession(group.id) },
          registerLaunch: { view in
            state.launchAnchors.setObject(view, forKey: NSNumber(value: group.id))
          },
          menu: { projectMenu(group) }
        )
        .background {
          WorkspaceControlAnchor { view in
            state.projectAnchors.setObject(view, forKey: NSNumber(value: group.id))
          }
          .allowsHitTesting(false)
        }
        .padding(.horizontal, 1)
        .padding(.top, 1)

        if state.content.selected != nil, let picked = state.pickedDirectory,
          picked.project == group.id, picked.root.utf8.elementsEqual(group.root.utf8)
        {
          HStack(spacing: 6) {
            Button {
              openPickedDirectory(picked)
            } label: {
              let folder = picked.cwd.split(separator: "/").suffix(2).joined(separator: "/")
              Label("在 \(WorkspaceDirectory.display(folder)) 新建…", systemImage: "plus")
                .font(.system(size: 11.5, weight: .medium))
                .lineLimit(1).truncationMode(.middle)
                .frame(maxWidth: .infinity, alignment: .leading)
                .contentShape(Rectangle())
            }
            .foregroundStyle(DesignTokens.Text.accent.color)
            .help(WorkspaceDirectory.display(picked.cwd))
            .accessibilityLabel("在 \(WorkspaceDirectory.display(picked.cwd)) 新建会话")
            Button {
              state.pickedDirectory = nil
            } label: {
              Image(systemName: "xmark").font(.system(size: 10, weight: .semibold))
                .foregroundStyle(DesignTokens.Text.secondary.color).frame(width: 24, height: 24)
            }
            .accessibilityLabel("收起新建入口")
          }
          .buttonStyle(.plain)
          .padding(.leading, 14).padding(.trailing, 6).frame(height: 28)
          .background(DesignTokens.Semantic.accent.color.opacity(0.07))
          .overlay(alignment: .bottom) {
            Rectangle().fill(DesignTokens.Stroke.subtle.color).frame(height: 0.5)
          }
          .disabled(!state.canManage)
        }

        if let point, point.status != .quiet {
          collapsedActivity(group, point: point)
        }
        if showsGitRow {
          WorkspaceGitSummaryRow(
            summary: group.git,
            projectRoot: group.root,
            branch: nil,
            showsShortcut: group.sessions.contains { $0.id == state.content.selected },
            hasSessionsBelow: !group.collapsed && !group.sessions.isEmpty
          ) { openChanges(group.id) }
          .disabled(!state.canManage)
          .transition(.opacity)
        }
      }

      if !group.collapsed, !group.sessions.isEmpty {
        VStack(spacing: 0) {
          ForEach(group.sessions) { session in
            let track: SidebarTrack.State = session.displaced ? .idle : .init(session.status)
            let hasSubcalls = !session.subcalls.isEmpty || session.extraRunningSubcalls > 0
            VStack(spacing: 0) {
              sessionRow(session, width: width)
                .padding(.vertical, DesignTokens.SidebarGeometry.sessionVerticalPad)
                .flowDestination(running: track == .running, session: session.id)
              if hasSubcalls {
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
        .padding(.vertical, 2)
        .clipped()
        .transition(
          reduceMotion
            ? .opacity
            : .asymmetric(
              insertion: .opacity.combined(with: .offset(y: -4)),
              removal: .opacity))
      }
    }
    .padding(.bottom, 1)
    .clipShape(SidebarAppearance.projectCard)
    .background {
      SidebarAppearance.projectCard.fill(
        active ? DesignTokens.Surface.currentProject.color : DesignTokens.Surface.project.color)
    }
    .overlay {
      SidebarAppearance.projectCard.strokeBorder(
        active && contrast != .increased
          ? folderAccent.opacity(0.32)
          : active ? DesignTokens.Stroke.activeCard.color : DesignTokens.Stroke.hairline.color,
        lineWidth: contrast == .increased ? 1.5 : 1
      )
      .allowsHitTesting(false)
    }
    .animation(MotionTokens.animation(.disclosure, reduceMotion: reduceMotion), value: showsGitRow)
  }

  @ViewBuilder
  private func projectMenu(_ group: WorkspaceSidebarContent.Group) -> some View {
    let path = WorkspaceDirectory.display(group.root)
    Text("项目根  \(path.count > 52 ? "…" + path.suffix(51) : path)").help(path)
    Divider()
    Button("新建终端", systemImage: "terminal") { newTerminal(group.id) }
    if group.git.isReady {
      Button("查看改动", systemImage: "doc.on.doc") { openChanges(group.id) }
    }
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
          .foregroundStyle(DesignTokens.Semantic.waiting.color)
      } else if running > 0 {
        Text("\(running) 个子调用运行中").foregroundStyle(DesignTokens.Text.secondary.color)
      }
      Spacer(minLength: 0)
    }
    .lineLimit(1)
    .font(.system(size: 11, weight: .medium).monospacedDigit())
    .padding(.horizontal, 12)
    .padding(.vertical, 6)
    .accessibilityElement(children: .ignore)
    .accessibilityLabel(details)
    .help(details)
  }

  private func sessionRow(_ row: WorkspaceSidebarContent.Row, width: CGFloat) -> some View {
    SessionActions(action: state.canManage ? row.closeTitle : nil, title: row.title) {
      closeSession(row.id)
    } label: { showingAction in
      sessionButton(row, width: width, showingAction: showingAction)
    }
    .id(row.id)
  }

  private func sessionButton(
    _ row: WorkspaceSidebarContent.Row, width: CGFloat, showingAction: Bool
  ) -> some View {
    let selected = state.content.selected == row.id
    let hint = state.content.positionHint(for: row.id)
    let low = state.lowBalances[row.id]
    let replaceTime = width < 314 || row.directoryLabel != nil
    // A fixed timestamp needs no recurring refresh while the sidebar is idle.
    let timestamp = row.lastActive.formatted(date: .abbreviated, time: .shortened)
    return Button {
      selectSession(row.id)
    } label: {
      HStack(spacing: 10) {
        SidebarAgentMark(agent: row.agent)
          .overlay {
            if selected {
              RoundedRectangle(cornerRadius: 7, style: .continuous)
                .strokeBorder(DesignTokens.Semantic.action.color.opacity(0.38), lineWidth: 1)
            }
          }
        VStack(alignment: .leading, spacing: 2) {
          HStack(spacing: 5) {
            HStack(spacing: 4) {
              Text(row.title)
                .truncationMode(row.agent == "shell" ? .middle : .tail)
                .font(
                  .system(
                    size: selected ? 13.3 : 13, weight: selected ? .semibold : .medium
                  )
                )
                .foregroundStyle(
                  selected
                    ? DesignTokens.Text.selected.color
                    : row.hasExited
                      ? DesignTokens.Text.secondary.color : DesignTokens.Text.primary.color
                )
                .lineLimit(1)
              if let hint { SessionPositionLabel(label: hint.label) }
            }
            .frame(minWidth: row.inShell ? 44 : 0, maxWidth: .infinity, alignment: .leading)
            if row.inShell {
              ViewThatFits(in: .horizontal) {
                Text("终端内").fixedSize()
                Image(systemName: "terminal")
              }
              .font(.system(size: 10.5, weight: .medium))
              .help("终端内运行")
              .foregroundStyle(DesignTokens.Text.secondary.color)
              .padding(.horizontal, 5)
              .padding(.vertical, 1.5)
              .background(DesignTokens.Fill.chip.color, in: Capsule())
            }
            if replaceTime, let low {
              lowBalance(low)
                .opacity(showingAction ? 0 : 1)
            } else {
              Text(WorkspacePresentation.localTime(row.lastActive))
                .monospacedDigit()
                .help(timestamp)
                .font(.system(size: 11, weight: .regular))
                .frame(minWidth: 32, alignment: .trailing)
                .foregroundStyle(
                  selected
                    ? DesignTokens.Text.selectedDetail.color : DesignTokens.Text.tertiary.color
                )
                .fixedSize()
                .opacity(showingAction ? 0 : 1)
            }
          }
          .frame(height: 18)
          HStack(spacing: 5) {
            sessionDetail(row, selected: selected, width: width, repeated: hint != nil)
              .lineLimit(1)
            if !replaceTime, let low {
              Spacer(minLength: 0)
              lowBalance(low)
            }
          }
          .frame(maxWidth: .infinity, alignment: .leading)
          .frame(height: 16)
          .font(.system(size: 11.5))
          .foregroundStyle(
            selected ? DesignTokens.Text.selectedDetail.color : DesignTokens.Text.secondary.color)
        }
      }
      .padding(.leading, SidebarAppearance.sessionIconInset)
      .padding(.trailing, 10)
      .frame(height: DesignTokens.SidebarGeometry.sessionPillHeight)
      .background {
        if selected {
          SidebarAppearance.row
            .fill(DesignTokens.Fill.currentSession.color)
            .overlay {
              SidebarAppearance.row.fill(
                LinearGradient(
                  colors: [DesignTokens.Semantic.action.color.opacity(0.085), .clear],
                  startPoint: .topLeading, endPoint: .bottomTrailing))
            }
            .overlay {
              SidebarAppearance.row.strokeBorder(
                DesignTokens.Semantic.action.color.opacity(contrast == .increased ? 1 : 0.52),
                lineWidth: contrast == .increased ? 1.5 : 1)
            }
            .overlay(alignment: .leading) {
              Capsule()
                .fill(DesignTokens.Semantic.action.color)
                .frame(
                  width: DesignTokens.SidebarGeometry.selectionBarWidth,
                  height: DesignTokens.SidebarGeometry.selectionBarHeight
                )
                .padding(.leading, 3)
            }
        }
      }
      .overlay {
        if focusedSession == row.id {
          SidebarAppearance.row
            .strokeBorder(DesignTokens.Semantic.accent.color, lineWidth: 2)
        }
      }
      .contentShape(Rectangle())
    }
    .buttonStyle(SidebarRowStyle(radius: DesignTokens.Radius.row))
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
        row.title, hint?.help, row.directory?.description, row.model, low?.accessibilityLabel,
        low != nil && replaceTime ? timestamp : nil,
      ].compactMap { $0 }.joined(separator: "\n")
    )
    .accessibilityLabel(row.title)
    .accessibilityValue(
      [
        hint?.help, AgentAppearance.name(row.agent),
        row.displaced ? "已在别处打开" : row.status.unreadResult ? "本轮结束 · 未读" : row.status.text,
        row.unread && !row.status.unreadResult ? "未读" : nil, row.model,
        row.inShell ? "终端内运行" : nil, row.isDefault ? "默认预设" : nil,
        row.directory?.description, timestamp, low?.accessibilityLabel,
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
  }

  @ViewBuilder
  private func sessionDetail(
    _ row: WorkspaceSidebarContent.Row, selected: Bool, width: CGFloat, repeated: Bool
  ) -> some View {
    let status = row.status
    let important = status.needsInput || status.failed || status.unreadResult
    let shell = row.agent == "shell"
    if row.displaced {
      Text("已在别处打开")
    } else {
      if !shell || !status.ready { statusDot(status) }
      if important {
        Text(status.unreadResult ? "未读" : row.errorDetail ?? status.text)
          .foregroundStyle(selected ? DesignTokens.Text.selected.color : status.tone.color)
          .fontWeight(.medium)
          .layoutPriority(1)
      } else if status.running {
        if let model = row.shortModel, width >= 300 || row.directory?.label == nil {
          Text(verbatim: model).truncationMode(.middle)
          Text("·")
        }
        Text(status.text).layoutPriority(1)
      } else if status.ready {
        Text(verbatim: shell ? "Shell" : row.shortModel ?? AgentAppearance.name(row.agent))
          .truncationMode(.middle)
      } else {
        Text(status.text)
      }
      if row.unread && !status.unreadResult && !status.needsInput {
        Image(systemName: "envelope").accessibilityHidden(true)
      }
    }
    if let label = row.directory?.label, !important || repeated || width >= 300 {
      HStack(spacing: 3) {
        Image(systemName: "folder").font(.system(size: 10)).accessibilityHidden(true)
        Text(verbatim: label).truncationMode(.middle)
      }
      .font(.system(size: 11))
      .layoutPriority(repeated ? 1 : 0)
    }
  }

  private func lowBalance(_ limit: WorkspaceTitleBarContent.Quota) -> some View {
    Text("\(limit.window.rawValue) \(limit.display.value.rawValue) \(limit.displayText)")
      .font(.system(size: 11, weight: .medium).monospacedDigit())
      .foregroundStyle(
        limit.severity == .red
          ? DesignTokens.Semantic.error.color : DesignTokens.Semantic.waiting.color
      )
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
    if status.needsInput || status.failed || status.unreadResult {
      let color = status.tone.color
      Image(
        systemName: status.unreadResult ? "envelope" : "exclamationmark.circle"
      )
      .font(.system(size: 10, weight: .semibold)).foregroundStyle(color)
      .accessibilityHidden(true)
    } else if status.running {
      // Only the single visible route animates. A running row remains
      // identifiable without another clock or scroll observer per session.
      Circle()
        .fill(DesignTokens.Semantic.running.color)
        .frame(width: 6, height: 6)
        .accessibilityHidden(true)
    } else {
      let color = status.ready ? DesignTokens.Semantic.success.color : status.tone.color
      Circle()
        .fill(status.hollow ? .clear : color)
        .strokeBorder(color, lineWidth: 1.1)
        .frame(width: 6.5, height: 6.5)
        .accessibilityHidden(true)
    }
  }

  private func projectButton(
    _ symbol: String, _ label: String, text: String? = nil,
    tint: Color = DesignTokens.Text.secondary.color, action: @escaping () -> Void
  ) -> some View {
    Button(action: action) {
      HStack(spacing: 4) {
        Image(systemName: symbol).font(.system(size: 12, weight: .medium))
        if let text { Text(text).font(.system(size: 11.5, weight: .medium)) }
      }
      .fixedSize()
      .padding(.horizontal, text == nil ? 0 : 6)
      .frame(minWidth: 24, minHeight: 24)
      .contentShape(Rectangle())
    }
    .buttonStyle(SidebarRowStyle(radius: DesignTokens.Radius.compact))
    .focusable(interactions: .activate)
    .foregroundStyle(tint)
    .accessibilityLabel(label)
    .help(label)
    .disabled(!state.canManage)
  }
}

/// Shared by the sidebar and title bar. The hint stays legible when the
/// adjacent title truncates, without becoming part of the session name.
struct SessionPositionLabel: View {
  let label: String

  var body: some View {
    Text(verbatim: label)
      .font(.system(size: 10.5, weight: .medium, design: .rounded).monospacedDigit())
      .foregroundStyle(DesignTokens.Text.secondary.color)
      .fixedSize()
      .accessibilityHidden(true)
  }
}

/// The close action is a sibling of the selection button. Keep the timestamp
/// in layout, so pointer movement never changes title wrapping or hit areas.
private struct SessionActions<Label: View>: View {
  let action: String?
  let title: String
  let close: () -> Void
  @ViewBuilder let label: (Bool) -> Label
  @State private var hovering = false
  @Environment(\.accessibilityReduceMotion) private var reduceMotion

  var body: some View {
    let visible = hovering && action != nil
    label(visible)
      .overlay(alignment: .topTrailing) {
        if visible, let action {
          Button(action: close) {
            Image(systemName: "xmark")
              .font(.system(size: 10, weight: .semibold))
              .foregroundStyle(DesignTokens.Text.secondary.color)
              .frame(width: 24, height: 24)
              .contentShape(Rectangle())
          }
          .buttonStyle(SidebarRowStyle(radius: DesignTokens.Radius.compact))
          .focusable(false)
          .accessibilityLabel("\(action) \(title)")
          .help("\(action) \(title)")
          .padding(.top, 4)
          .padding(.trailing, 4)
          .transition(.opacity)
        }
      }
      .onHover { inside in
        withAnimation(MotionTokens.animation(.hover, reduceMotion: reduceMotion)) {
          hovering = inside
        }
      }
  }
}
