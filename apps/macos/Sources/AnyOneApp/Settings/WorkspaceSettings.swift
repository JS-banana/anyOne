import AppKit
import SwiftUI

enum SettingsDestination: Equatable {
  case lastPage
  case profiles(Int64?)
}

enum SettingsPage: String, CaseIterable, Identifiable {
  case general = "通用"
  case appearance = "外观"
  case terminal = "终端"
  case profiles = "启动预设"
  case quotas = "额度与指标"
  case companion = "伙伴"
  case subcalls = "子调用"
  case shortcuts = "快捷键"
  case about = "关于"

  var id: Self { self }

  var symbol: String {
    switch self {
    case .general: "gearshape"
    case .appearance: "circle.lefthalf.filled"
    case .terminal: "terminal"
    case .profiles: "play"
    case .quotas: "gauge.medium"
    case .companion: "heart"
    case .subcalls: "arrow.branch"
    case .shortcuts: "keyboard"
    case .about: "info.circle"
    }
  }
}

@MainActor
final class SettingsState: ObservableObject {
  @Published var page: SettingsPage {
    willSet {
      if page == .profiles && newValue != page { finishEditing?() }
    }
  }
  @Published var appearance = AppearancePreferences() {
    didSet { main?.setAppearance(appearance) }
  }
  @Published var quotas = QuotaPreferences() {
    didSet { main?.setQuotaPreferences(quotas) }
  }
  @Published var autoArchive = false {
    didSet { main?.setAutoArchive(autoArchive) }
  }
  @Published var metrics = false {
    didSet { main?.setSystemMetrics(metrics) }
  }
  @Published var showsCompanion = true {
    didSet { main?.setCompanionVisible(showsCompanion) }
  }
  @Published var reminders = CompanionReminders() {
    didSet { main?.setCompanionReminders(reminders) }
  }
  @Published var companionStyle = CompanionStyle() {
    didSet { main?.setCompanionStyle(companionStyle) }
  }
  @Published var motion = true {
    didSet { main?.setCompanionMotion(motion) }
  }
  @Published var fontSize = TerminalFont.standard {
    didSet { main?.setTerminalFont(fontSize) }
  }
  @Published private(set) var subcalls = SubcallPreferences()
  /// Shown on the about page. Offscreen snapshots pin it so images do not
  /// change with every commit.
  var sourceRevision = Bundle.main.object(forInfoDictionaryKey: "AnyOneSourceRevision") as? String
  weak var main: MainWindow?
  var finishEditing: (() -> Void)?
  var onSubcallsChanged: ((SubcallPreferences) -> Void)?

  init(page: SettingsPage) { self.page = page }

  func connect(to window: MainWindow) {
    appearance = window.appearancePreferences
    quotas = window.quotaPreferences
    autoArchive = window.autoArchive
    metrics = window.showsSystemMetrics
    showsCompanion = window.showsCompanion
    motion = window.companionMotion
    companionStyle = window.companionStyle
    reminders = window.companionReminders
    fontSize = window.terminalFont
    main = window
  }

  func loadSubcalls(_ value: SubcallPreferences) { subcalls = value }

  func subcall(_ key: WritableKeyPath<SubcallPreferences, Bool>) -> Binding<Bool> {
    Binding(
      get: { self.subcalls[keyPath: key] },
      set: { value in
        guard self.subcalls[keyPath: key] != value else { return }
        self.subcalls[keyPath: key] = value
        self.onSubcallsChanged?(self.subcalls)
      })
  }
}

// Keep one native editor alive across page changes. The field editor, IME,
// completion tokens and validation errors belong to the window, not to a row.
private struct PresetEditor: NSViewRepresentable {
  let view: NSView
  func makeNSView(context: Context) -> NSView { view }
  func updateNSView(_ nsView: NSView, context: Context) {}
}

struct WorkspaceSettings: View {
  @ObservedObject var state: SettingsState
  let instance: WorkspaceInstance
  let editor: NSView
  let updates: UpdateMenu
  @FocusState private var navigationFocused: Bool

  var body: some View {
    HStack(spacing: 0) {
      navigation
      VStack(alignment: .leading, spacing: 0) {
        HStack(spacing: 8) {
          Text(state.page.rawValue)
            .font(.system(size: 17, weight: .semibold))
            .fixedSize()
            .accessibilityAddTraits(.isHeader)
          Spacer(minLength: 8)
          if state.page == .quotas { QuotaPreview(preferences: state.quotas) }
        }
        .frame(height: 56)
        .padding(.horizontal, 30)
        .padding(.bottom, 11)
        detail
      }
      .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
      .background(Theme.settingsBody.color)
    }
    .foregroundStyle(DesignTokens.Text.primary.color)
    .tint(DesignTokens.Semantic.accent.color)
  }

  private var navigation: some View {
    VStack(alignment: .leading, spacing: 0) {
      // Leave the title-bar controls and drag region clear.
      if let marker = instance.marker {
        Text(marker).font(.system(size: 11, weight: .semibold)).monospacedDigit()
          .foregroundStyle(DesignTokens.Semantic.testMarker.color)
          .padding(.leading, 20).frame(height: 20)
      }
      VStack(alignment: .leading, spacing: 2) {
        ForEach(SettingsPage.allCases) { page in
          if page == .general || page == .profiles || page == .shortcuts {
            Text(page == .general ? "应用" : page == .profiles ? "工作区" : "帮助")
              .font(.system(size: 11, weight: .semibold))
              .foregroundStyle(DesignTokens.Text.tertiary.color)
              .padding(.horizontal, 11).frame(height: 22)
              .padding(.top, page == .general ? 0 : 14)
              .accessibilityAddTraits(.isHeader)
          }
          navigationButton(page)
        }
      }
      .padding(.horizontal, 10)
      .focusable()
      .focused($navigationFocused)
      .onMoveCommand { direction in
        guard direction == .up || direction == .down,
          let index = SettingsPage.allCases.firstIndex(of: state.page)
        else { return }
        let next = index + (direction == .up ? -1 : 1)
        guard SettingsPage.allCases.indices.contains(next) else { return }
        state.page = SettingsPage.allCases[next]
      }
      .accessibilityElement(children: .contain)
      .accessibilityLabel("设置分类")
      .accessibilityValue(state.page.rawValue)
      .onAppear { navigationFocused = state.page != .profiles }
    }
    .padding(.top, instance.marker == nil ? 67 : 47)
    .frame(width: 184)
    .frame(maxHeight: .infinity, alignment: .topLeading)
    .background(DesignTokens.Surface.chrome.color)
    .overlay(alignment: .trailing) {
      Rectangle().fill(DesignTokens.Stroke.hairline.color).frame(width: 1)
    }
  }

  private func navigationButton(_ page: SettingsPage) -> some View {
    let selected = state.page == page
    return Button {
      state.page = page
      navigationFocused = true
    } label: {
      HStack(spacing: 9) {
        Image(systemName: page.symbol).font(.system(size: 13.5, weight: .medium))
          .frame(width: 17)
          .foregroundStyle(
            selected ? DesignTokens.Text.accent.color : DesignTokens.Text.secondary.color
          )
          .accessibilityHidden(true)
        Text(page.rawValue)
          .font(.system(size: 13, weight: selected ? .semibold : .medium))
          .foregroundStyle(
            selected ? DesignTokens.Text.selected.color : DesignTokens.Text.primary.color
          )
          .fixedSize()
        Spacer(minLength: 0)
      }
      .padding(.horizontal, 10).frame(height: 34)
      .background {
        if selected {
          RoundedRectangle(cornerRadius: 7, style: .continuous)
            .fill(DesignTokens.Fill.currentSession.color)
        }
      }
      .contentShape(Rectangle())
    }
    .buttonStyle(SidebarRowStyle(radius: 7))
    .focusable(false)
    .accessibilityAddTraits(selected ? .isSelected : [])
  }

  @ViewBuilder private var detail: some View {
    switch state.page {
    case .profiles:
      PresetEditor(view: editor)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .padding(.horizontal, 30).padding(.bottom, 16)
    case .appearance: AppearanceSettings(state: state)
    case .terminal: TerminalSettings(state: state)
    case .quotas: QuotaSettings(state: state)
    case .shortcuts:
      ScrollView {
        WorkspaceShortcutGuide(inSettings: true)
          .frame(maxWidth: .infinity)
      }
    default:
      SettingsPageContent { rows }.id(state.page)
    }
  }

  @ViewBuilder private var rows: some View {
    switch state.page {
    case .general:
      SettingsGroup {
        SettingRow("新建会话", "⌘N 使用默认预设，⇧⌘N 临时选择。", divided: true) {
          Button("管理预设") { state.page = .profiles }
        }
        SettingRow("Agent 退出后") {
          SettingSegments(
            "Agent 退出后", [(false, "显示结束页"), (true, "自动移入历史")], selection: $state.autoArchive)
        }
      }
      Text(
        state.autoArchive
          ? "后台任务结束后移入历史。按 ⌘Y 可重新打开。"
          : "主屏有内容时保留最后画面。按 ⌘W 移入历史。"
      )
      .font(.system(size: 12)).foregroundStyle(DesignTokens.Text.secondary.color)
    case .companion:
      SettingsGroup {
        SettingRow("显示伙伴", "隐藏后暂停伙伴提醒和完成计数。", divided: true) {
          Toggle("显示伙伴", isOn: $state.showsCompanion).labelsHidden().toggleStyle(.switch)
        }
        CompanionStyleEditor(style: $state.companionStyle)
          .padding(.vertical, 8).disabled(!state.showsCompanion)
        SettingRow("伙伴动效", "右键可漫游。输入、滚动、低电量或减少动态时静止。") {
          Toggle("伙伴动效", isOn: $state.motion).labelsHidden().toggleStyle(.switch)
        }.disabled(!state.showsCompanion)
      }
      SettingsGroup("可选提醒") {
        SettingRow("作息提醒", "窗口连续在前台 3 小时后，下次工作区更新时提醒。", divided: true) {
          Toggle("作息提醒", isOn: $state.reminders.breaks).labelsHidden().toggleStyle(.switch)
        }
        SettingRow("昨日回顾", "昨天有完成记录时，今天首次打开工作区显示完成轮数。") {
          Toggle("昨日回顾", isOn: $state.reminders.recap).labelsHidden().toggleStyle(.switch)
        }
      }.disabled(!state.showsCompanion)
    case .subcalls:
      SettingsGroup {
        SettingRow("自动显示详情", "前台会话出现新调用时显示时间线或日志。输入、选取文本或回看时不打断。", divided: true) {
          Toggle("子调用自动显示详情", isOn: state.subcall(\.autoOpen)).labelsHidden().toggleStyle(.switch)
        }
        SettingRow("后台告警通知", "仅在应用位于后台时提醒，不包含任务或日志正文。") {
          Toggle("子调用后台告警通知", isOn: state.subcall(\.alerts)).labelsHidden().toggleStyle(.switch)
        }
      }
    case .about:
      SettingsGroup {
        HStack(spacing: 16) {
          Image("AnyOneMark", bundle: .module).resizable().scaledToFit()
            .frame(width: 64, height: 64).accessibilityHidden(true)
          VStack(alignment: .leading, spacing: 5) {
            Text("anyOne").font(.title2.weight(.semibold))
            Text("Any Agent, One Window.").foregroundStyle(DesignTokens.Text.secondary.color)
          }
        }.padding(.vertical, 16)
        let info = Bundle.main.infoDictionary
        if let version = info?["CFBundleShortVersionString"] as? String {
          SettingRow("版本", divided: true) {
            #if ANYONE_DISTRIBUTION
              let build = (info?["CFBundleVersion"] as? String).map { "（构建 \($0)）" } ?? ""
              Text(verbatim: version + build)
            #else
              Text(verbatim: version)
            #endif
          }
        }
        if let revision = state.sourceRevision {
          SettingRow("构建提交") { Text(revision).monospaced().textSelection(.enabled) }
        }
      }
      SettingsGroup("软件更新") {
        if instance != .standard {
          Text("测试实例不检查更新。").foregroundStyle(.secondary).padding(.vertical, 14)
        } else {
          #if ANYONE_DISTRIBUTION
            UpdateControls(updates: updates)
          #else
            Text("开发版不支持应用内更新。请从 GitHub 下载正式版。")
              .foregroundStyle(.secondary).padding(.vertical, 14)
          #endif
        }
        SettingRow("版本记录") { Button("在 GitHub 查看…", action: updates.showReleases) }
      }
    default: EmptyView()
    }
  }
}

#if ANYONE_DISTRIBUTION
  private struct UpdateControls: View {
    @ObservedObject var updates: UpdateMenu

    var body: some View {
      SettingRow(
        "上次检查", updates.lastCheck?.formatted(date: .abbreviated, time: .shortened) ?? "尚未检查",
        divided: true
      ) {
        Button("检查更新…", action: updates.check).disabled(!updates.canCheck)
      }
      SettingRow("自动检查更新", "定期检查新版本。安装和重启前会请你确认。", divided: true) {
        Toggle("自动检查更新", isOn: Binding(get: { updates.automatic }, set: updates.setAutomatic))
          .labelsHidden().toggleStyle(.switch)
      }
    }
  }
#endif
