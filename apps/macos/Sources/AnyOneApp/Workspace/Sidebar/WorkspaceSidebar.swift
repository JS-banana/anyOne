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
  var companionMotion = true
  var showsCompanion = true
  var animateFlow = false
  var allowCompanionTransitions = false
  var pointing = false
  var notice: CompanionNotice?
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
    var badgeSize: CGFloat { compact ? 28 : 34 }
    var badgeInset: CGFloat { 4 }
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
  @Environment(\.colorScheme) private var colorScheme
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
    let inset = SidebarAppearance.inset(for: width)
    let projects = state.content.groups.count
    let sessions = state.content.groups.reduce(0) { $0 + $1.sessions.count }
    let hasArchDots = state.content.bridge.count > 1

    return VStack(spacing: 0) {
      if state.showsCompanion {
        let allowCompanionMotion =
          state.allowCompanionTransitions && state.companionMotion && !state.lowPower
          && !reduceMotion && !state.pointing
        ZStack(alignment: .top) {
          badge(state.notice?.pose ?? mood, size: stage.badgeSize)
            .padding(.top, stage.badgeInset)
          if hasArchDots {
            SidebarSignal(
              points: state.content.bridge, selected: state.content.selectedProjectID,
              visit: visitBridge
            )
            .disabled(!state.canManage)
          } else {
            SidebarHorizon()
              .frame(height: stage.badgeInset + stage.badgeSize + 24)
              .opacity(0.65)
          }
          if let notice = state.notice {
            let start = (width + stage.badgeSize) / 2 + 7
            let room = max(0, width - start - 8)
            CompanionBubble(notice: notice, open: openNotice)
              .frame(width: room, height: stage.badgeSize, alignment: .leading)
              .position(x: start + room / 2, y: stage.badgeInset + stage.badgeSize / 2)
              .transition(
                !allowCompanionMotion
                  ? .identity
                  : .asymmetric(
                    insertion: .opacity.combined(with: .scale(scale: 0.94, anchor: .leading))
                      .combined(with: .offset(x: -4)),
                    removal: .opacity))
          }
        }
        .frame(
          height: hasArchDots ? stage.height : stage.badgeInset + stage.badgeSize + 18,
          alignment: .top
        )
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
          .buttonStyle(SidebarRowStyle(radius: innerRadius, pressScale: 0.992))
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
            .buttonStyle(SidebarRowStyle(radius: innerRadius, pressScale: 0.99))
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
    .buttonStyle(SidebarRowStyle(radius: DesignTokens.Radius.compact, pressScale: 0.982))
    .focusable(interactions: .activate)
    .focused($addProjectFocused)
    .accessibilityLabel("添加项目")
    .help("添加项目（⇧⌘O）")
    .disabled(!state.canManage)
  }

  private func badge(_ mood: CompanionArtwork.Pose, size: CGFloat) -> some View {
    let title = "查看此刻"
    let allowsMotion =
      state.allowCompanionTransitions && state.companionMotion && !state.lowPower && !reduceMotion
      && !state.pointing
    return Button(action: showCompanion) {
      CompanionBadge(mood: mood, allowsMotion: allowsMotion) { state.companion = $0 }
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
            VStack(spacing: 9) {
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
    .buttonStyle(SidebarRowStyle(radius: DesignTokens.Radius.compact, pressScale: 0.98))
    .help("\(title)（\(shortcut)）")
    .accessibilityLabel(title)
    .accessibilityHint(shortcut)
    .disabled(!state.canManage)
  }

  private static func estimatedHeaderNameWidth(_ name: String) -> CGFloat {
    name.unicodeScalars.reduce(0) { sum, scalar in
      sum + (scalar.isASCII ? 7.5 : 13.5)
    }
  }

  private func projectGroup(_ group: WorkspaceSidebarContent.Group, width: CGFloat) -> some View {
    let folderAccent = SidebarAppearance.folderColor(group.id)
    let active = state.content.selectedProjectID == group.id
    let branch = group.git.isReady ? group.git.branch : nil
    let cardWidth = width - SidebarAppearance.inset(for: width) * 2
    let availableForBranch = cardWidth - 158 - Self.estimatedHeaderNameWidth(group.name)
    let inline =
      width >= 278 && branch != nil && availableForBranch >= 68
      && (width >= 320 || (branch?.count ?? 0) <= 16)
    let point = group.collapsed ? BridgePoint(group) : nil
    let showsGitRow = group.git.isReady || group.git.failed || group.git.refreshing
    let hasPicked =
      state.content.selected != nil
      && state.pickedDirectory.map {
        $0.project == group.id && $0.root.utf8.elementsEqual(group.root.utf8)
      } == true
    let hasCollapsedActivity = point.map { $0.status != .quiet } ?? false
    let hasBody =
      hasPicked || hasCollapsedActivity || showsGitRow
      || (!group.collapsed && !group.sessions.isEmpty)

    return VStack(spacing: 0) {
      VStack(spacing: 0) {
        ProjectHeaderView(
          group: group,
          folderAccent: folderAccent,
          copiedRoot: state.confirmsRootCopy(for: group),
          active: active,
          branch: inline ? branch : nil,
          fullBranch: branch,
          hasBody: hasBody,
          canManage: state.canManage,
          contrast: contrast,
          pointDetail: point?.detail,
          toggle: {
            withAnimation(MotionTokens.animation(.disclosure, reduceMotion: reduceMotion)) {
              toggleProject(group.id)
            }
          },
          newTerminal: { newTerminal(group.id) },
          newSession: { newSession(group.id) },
          menu: { projectMenu(group) })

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
            branch: inline ? nil : branch,
            showsShortcut: group.sessions.contains { $0.id == state.content.selected },
            hasSessionsBelow: !group.collapsed && !group.sessions.isEmpty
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
        let selected = state.content.selected
        let beforeSelection = group.sessions.prefix { $0.id != selected }.last?.id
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
            .overlay(alignment: .bottom) {
              // Selection only surrounds the parent, not its subcalls. Keep a
              // boundary under the whole group unless the next row is selected.
              if session.id != group.sessions.last?.id, session.id != beforeSelection,
                hasSubcalls || session.id != selected
              {
                Rectangle()
                  .fill(DesignTokens.Stroke.hairline.color)
                  .frame(height: contrast == .increased ? 1 : 0.5)
                  .padding(
                    .leading,
                    hasSubcalls
                      ? SidebarAppearance.sessionIconInset
                      : DesignTokens.SidebarGeometry.titleLeading
                  )
                  .padding(.trailing, 8)
                  .allowsHitTesting(false)
                  .accessibilityHidden(true)
              }
            }
          }
        }
        .flowRail(project: group.id)
        .padding(.horizontal, SidebarAppearance.sessionInset)
        .padding(.bottom, 4)
        .clipped()
        .transition(
          reduceMotion
            ? .opacity
            : .asymmetric(
              insertion: .opacity.combined(with: .offset(y: -4)),
              removal: .opacity))
      }
    }
    .clipShape(SidebarAppearance.projectCard)
    .background {
      SidebarAppearance.projectCard.fill(DesignTokens.Surface.card.color)
        .shadow(
          color: colorScheme == .light && contrast != .increased
            ? Color.black.opacity(0.05) : .clear,
          radius: 2, y: 1)
    }
    .overlay {
      SidebarAppearance.projectCard.strokeBorder(
        active ? DesignTokens.Stroke.activeCard.color : DesignTokens.Stroke.hairline.color,
        lineWidth: contrast == .increased ? (active ? 1.25 : 1) : 0.5)
    }
    .animation(MotionTokens.animation(.disclosure, reduceMotion: reduceMotion), value: showsGitRow)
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
    let status =
      row.displaced
      ? "已在别处打开" : row.status.unreadResult ? "本轮结束 · 未读" : row.errorDetail ?? row.status.text
    // A fixed timestamp needs no recurring refresh while the sidebar is idle.
    let timestamp = row.lastActive.formatted(date: .abbreviated, time: .shortened)
    return Button {
      selectSession(row.id)
    } label: {
      HStack(spacing: 8) {
        SidebarAgentMark(agent: row.agent)
        VStack(alignment: .leading, spacing: 3) {
          HStack(spacing: 5) {
            HStack(spacing: 4) {
              Text(row.title)
                .truncationMode(row.agent == "shell" ? .middle : .tail)
                .font(.system(size: 13, weight: row.unread || selected ? .semibold : .medium))
                .foregroundStyle(
                  row.hasExited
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
                .font(.system(size: 10.5))
                .foregroundStyle(
                  selected ? DesignTokens.Text.secondary.color : DesignTokens.Text.tertiary.color
                )
                .fixedSize()
                .opacity(showingAction ? 0 : 1)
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
                    ? DesignTokens.Semantic.running.color
                    : row.status.needsInput || row.status.unreadResult || row.status.failed
                      ? row.status.tone.color : DesignTokens.Text.secondary.color
                )
                .fontWeight(.medium)
                .fixedSize()
            }
            if let label, hint != nil || !(row.agent == "shell" && row.directory?.isRoot == true) {
              Text(verbatim: "· \(label)").lineLimit(1).truncationMode(.middle)
            } else if let model = row.model, !model.isEmpty {
              ViewThatFits(in: .horizontal) {
                Text(verbatim: "· \(model)").lineLimit(1).truncationMode(.middle)
                  .frame(minWidth: 44, alignment: .leading)
                Color.clear.frame(width: 0, height: 0)
              }
            }
            if !replaceTime, let low {
              Spacer(minLength: 0)
              lowBalance(low)
            }
          }
          .font(.system(size: 11))
          .foregroundStyle(DesignTokens.Text.secondary.color)
        }
      }
      .padding(.leading, SidebarAppearance.sessionIconInset)
      .padding(.trailing, 8)
      .frame(height: DesignTokens.SidebarGeometry.sessionPillHeight)
      .background {
        if selected {
          SidebarAppearance.row
            .fill(DesignTokens.Fill.rowSelected.color)
            .overlay {
              SidebarAppearance.row.strokeBorder(
                DesignTokens.Stroke.selectedRim.color,
                lineWidth: contrast == .increased ? 1.25 : 0.5)
            }
            .overlay(alignment: .leading) {
              Capsule()
                .fill(DesignTokens.Semantic.accent.color)
                .frame(
                  width: DesignTokens.SidebarGeometry.selectionBarWidth,
                  height: DesignTokens.SidebarGeometry.selectionBarHeight
                )
                .padding(.leading, 2)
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
    .buttonStyle(SidebarRowStyle(radius: DesignTokens.Radius.row, pressScale: 0.994))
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
        systemName: status.unreadResult ? "checkmark.circle.fill" : "exclamationmark.circle.fill"
      )
      .font(.system(size: 10, weight: .semibold)).foregroundStyle(color)
      .accessibilityHidden(true)
    } else if status.running {
      // Only the single visible route animates. A running row remains
      // identifiable without another clock or scroll observer per session.
      Circle()
        .fill(DesignTokens.Semantic.running.color)
        .frame(width: 6.5, height: 6.5)
        .frame(width: 10, height: 10)
        .background(DesignTokens.Semantic.running.color.opacity(0.12), in: Circle())
        .accessibilityHidden(true)
    } else {
      let color = status.ready ? DesignTokens.Text.secondary.color : status.tone.color
      Circle()
        .fill(status.hollow || status.ready ? .clear : color)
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
    .buttonStyle(SidebarRowStyle(radius: DesignTokens.Radius.compact, pressScale: 0.985))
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

/// Self-contained project card header with quiet-at-rest actions that reveal smoothly
/// on hover or keyboard focus without shifting the project title or branch pill.
private struct ProjectHeaderView<MenuContent: View>: View {
  enum ActionFocus { case terminal, newSession }
  let group: WorkspaceSidebarContent.Group
  let folderAccent: Color
  let copiedRoot: Bool
  let active: Bool
  let branch: String?
  let fullBranch: String?
  let hasBody: Bool
  let canManage: Bool
  let contrast: ColorSchemeContrast
  let pointDetail: String?
  let toggle: () -> Void
  let newTerminal: () -> Void
  let newSession: () -> Void
  @ViewBuilder let menu: () -> MenuContent

  @State private var hoveringHeader = false
  @State private var hoveringMenu = false
  @FocusState private var focusedAction: ActionFocus?
  @Environment(\.accessibilityReduceMotion) private var reduceMotion

  var body: some View {
    let revealed = hoveringHeader || hoveringMenu || focusedAction != nil || contrast == .increased
    let secondaryAlpha = revealed ? 1 : SidebarAppearance.actionOpacity(active: active)
    let launchAlpha: Double = revealed ? 1 : (active ? 0.92 : 0.80)
    let launchTint = active ? DesignTokens.Text.accent.color : DesignTokens.Text.secondary.color

    HStack(spacing: 2) {
      Button(action: toggle) {
        HStack(spacing: 6) {
          Image(systemName: "chevron.right")
            .font(.system(size: 9.5, weight: .semibold))
            .rotationEffect(.degrees(group.collapsed ? 0 : 90))
            .animation(
              MotionTokens.animation(.disclosure, reduceMotion: reduceMotion),
              value: group.collapsed
            )
            .frame(width: 12)
            .foregroundStyle(DesignTokens.Text.tertiary.color)
            .opacity(group.sessions.isEmpty && !hasBody ? 0.3 : 1)
          Image(systemName: copiedRoot ? "checkmark.circle.fill" : "folder")
            .font(.system(size: 12.5, weight: .medium))
            .foregroundStyle(copiedRoot ? DesignTokens.Semantic.success.color : folderAccent)
            .frame(width: 14)
          Text(group.name)
            .font(.system(size: 13, weight: .semibold))
            .foregroundStyle(DesignTokens.Text.primary.color)
            .lineLimit(1)
            .truncationMode(.middle)
            .layoutPriority(2)
          if let branch {
            HStack(spacing: 4) {
              GitBranchIcon(size: 10)
                .foregroundStyle(DesignTokens.Semantic.gitBranch.color)
              Text(branch)
                .font(.system(size: 11, weight: .medium, design: .monospaced))
                .foregroundStyle(DesignTokens.Text.secondary.color)
                .lineLimit(1)
                .truncationMode(.middle)
            }
            .padding(.horizontal, 5)
            .frame(height: 19)
            .background(
              DesignTokens.Fill.chip.color,
              in: RoundedRectangle(cornerRadius: DesignTokens.Radius.chip, style: .continuous)
            )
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
      .buttonStyle(SidebarRowStyle(radius: DesignTokens.Radius.compact, pressScale: 0.995))
      .accessibilityLabel(group.name)
      .accessibilityValue(
        [
          group.collapsed ? "已折叠" : "已展开", group.git.scope(in: group.root),
          fullBranch.map { "分支 \($0)" },
          pointDetail, copiedRoot ? "已拷贝项目根路径" : WorkspaceDirectory.display(group.root),
        ]
        .compactMap { $0 }.joined(separator: "，")
      )
      .help(
        copiedRoot
          ? "已拷贝项目根路径"
          : [group.name, fullBranch, WorkspaceDirectory.display(group.root)].compactMap { $0 }
            .joined(separator: "\n"))

      HStack(spacing: 3) {
        Button(action: newTerminal) {
          ShellActionIcon(size: 12)
            .frame(width: 24, height: 24)
            .contentShape(Rectangle())
        }
        .buttonStyle(SidebarRowStyle(radius: DesignTokens.Radius.chip, pressScale: 0.98))
        .focusable(interactions: .activate)
        .focused($focusedAction, equals: .terminal)
        .foregroundStyle(launchTint)
        .opacity(launchAlpha)
        .accessibilityLabel("在\(group.name)新建终端")
        .help(active ? "在\(group.name)打开登录 Shell（⌘T）" : "在\(group.name)打开登录 Shell")

        Button(action: newSession) {
          Image(systemName: "plus")
            .font(.system(size: 12, weight: .medium))
            .frame(width: 24, height: 24)
            .contentShape(Rectangle())
        }
        .buttonStyle(SidebarRowStyle(radius: DesignTokens.Radius.chip, pressScale: 0.98))
        .focusable(interactions: .activate)
        .focused($focusedAction, equals: .newSession)
        .foregroundStyle(launchTint)
        .opacity(launchAlpha)
        .accessibilityLabel("在\(group.name)新建会话")
        .help("选择 Agent 或终端（按住 ⌥ 选择工作目录）")

        Menu {
          menu()
        } label: {
          Image(systemName: "ellipsis")
            .font(.system(size: 12, weight: .medium))
            .foregroundStyle(DesignTokens.Text.secondary.color)
            .frame(width: 24, height: 24)
            .background(
              hoveringMenu ? DesignTokens.Fill.rowHover.color : .clear,
              in: RoundedRectangle(cornerRadius: DesignTokens.Radius.chip, style: .continuous)
            )
            .contentShape(Rectangle())
        }
        .menuStyle(.borderlessButton)
        .menuIndicator(.hidden)
        .frame(width: 24, height: 24)
        .opacity(secondaryAlpha)
        .onHover { hoveringMenu = $0 }
        .accessibilityLabel("管理项目 \(group.name)")
        .help("管理项目 \(group.name)")
      }
      .animation(MotionTokens.animation(.hover, reduceMotion: reduceMotion), value: revealed)
    }
    .padding(.leading, 8)
    .padding(.trailing, 5)
    .background(
      active
        ? DesignTokens.Surface.cardHeaderActive.color
        : DesignTokens.Surface.cardHeader.color
    )
    .overlay(alignment: .bottom) {
      if hasBody {
        Rectangle()
          .fill(DesignTokens.Stroke.subtle.color)
          .frame(height: 0.5)
          .accessibilityHidden(true)
      }
    }
    .onHover { hoveringHeader = $0 }
    .contextMenu { menu() }
    .disabled(!canManage)
  }
}
