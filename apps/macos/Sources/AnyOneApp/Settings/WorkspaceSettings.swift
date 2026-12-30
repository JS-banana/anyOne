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
    case .appearance: "paintpalette"
    case .terminal: "terminal"
    case .profiles: "paperplane"
    case .quotas: "gauge.medium"
    case .companion: "face.smiling"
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
    let navShape = RoundedRectangle(cornerRadius: DesignTokens.Radius.control, style: .continuous)
    return NavigationSplitView {
      VStack(alignment: .leading, spacing: 0) {
        Text("设置")
          .font(.system(size: 16, weight: .semibold))
          .foregroundStyle(DesignTokens.Text.primary.color)
          .padding(.horizontal, 19).padding(.top, 10).padding(.bottom, 14)
        if let marker = instance.marker {
          Text(marker).font(.system(size: 11, weight: .semibold)).monospacedDigit()
            .foregroundStyle(DesignTokens.Semantic.testMarker.color)
            .padding(.horizontal, 19).padding(.bottom, 8)
        }
        VStack(spacing: 2) {
          ForEach(SettingsPage.allCases) { page in
            let selected = state.page == page
            Button {
              state.page = page
              navigationFocused = true
            } label: {
              HStack(spacing: 9) {
                Image(systemName: page.symbol)
                  .font(.system(size: 13.5, weight: .medium))
                  .frame(width: 18)
                  .foregroundStyle(
                    selected ? DesignTokens.Text.accent.color : DesignTokens.Text.secondary.color
                  )
                  .accessibilityHidden(true)
                Text(page.rawValue)
                  .font(.system(size: 13, weight: selected ? .semibold : .medium))
                  .foregroundStyle(
                    selected ? DesignTokens.Text.primary.color : DesignTokens.Text.secondary.color
                  )
                  .fixedSize()
                Spacer(minLength: 0)
              }
              .frame(height: 32).padding(.leading, 11).padding(.trailing, 10)
              .background {
                if selected {
                  navShape
                    .fill(DesignTokens.Fill.rowSelected.color)
                    .overlay(
                      navShape.strokeBorder(DesignTokens.Stroke.selectedRim.color, lineWidth: 0.5)
                    )
                    .overlay(alignment: .leading) {
                      Capsule()
                        .fill(DesignTokens.Semantic.accent.color)
                        .frame(width: 2.5, height: 16)
                        .padding(.leading, 1.5)
                    }
                }
              }
              .contentShape(Rectangle())
            }
            .buttonStyle(SidebarRowStyle(radius: DesignTokens.Radius.control))
            .focusable(false)
            .accessibilityAddTraits(selected ? .isSelected : [])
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
      .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
      .background(DesignTokens.Surface.elevatedSide.color)
      .navigationSplitViewColumnWidth(min: 178, ideal: 184, max: 184)
      .toolbar(removing: .sidebarToggle)
    } detail: {
      VStack(alignment: .leading, spacing: 0) {
        HStack(spacing: 8) {
          Text(state.page.rawValue)
            .font(.system(size: 18, weight: .semibold))
            .foregroundStyle(DesignTokens.Text.primary.color)
            .fixedSize()
            .accessibilityAddTraits(.isHeader)
          Spacer(minLength: 8)
          if state.page == .quotas { QuotaPreview(preferences: state.quotas) }
        }
        .frame(height: 34)
        .padding(.horizontal, 24)
        .padding(.top, 4)
        .padding(.bottom, 6)
        detail
      }
      .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
      .background(DesignTokens.Surface.canvas.color)
    }
    .navigationSplitViewStyle(.balanced)
    .tint(DesignTokens.Semantic.accent.color)
  }

  @ViewBuilder private var detail: some View {
    switch state.page {
    case .profiles:
      PresetEditor(view: editor)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .padding(.horizontal, 22).padding(.bottom, 14)
    case .appearance:
      AppearanceSettings(state: state)
    case .terminal:
      TerminalSettings(state: state)
    case .quotas:
      QuotaSettings(state: state)
    case .shortcuts:
      ScrollView {
        WorkspaceShortcutGuide(inSettings: true)
          .frame(maxWidth: .infinity)
      }
    default:
      Form { rows }
        .formStyle(.grouped)
        .scrollContentBackground(.hidden)
        .id(state.page)
    }
  }

  @ViewBuilder private var rows: some View {
    switch state.page {
    case .general:
      Section("会话") {
        HStack {
          SettingCaption("新建会话", "⌘N 使用默认预设，⇧⌘N 可临时选择。")
          Spacer()
          Button("管理预设") { state.page = .profiles }
        }
        HStack {
          SettingCaption(
            "Agent 退出后",
            state.autoArchive
              ? "后续退出的 Agent 会在后台任务结束后移入历史。按 ⌘Y 可重新打开。"
              : "主屏有内容时保留最后画面。按 ⌘W 移入历史。")
          Spacer(minLength: 8)
          Picker("Agent 退出后", selection: $state.autoArchive) {
            Text("显示结束页").tag(false)
            Text("自动移入历史").tag(true)
          }
          .labelsHidden().pickerStyle(.segmented).frame(width: 202)
        }
      }
      Section("工作区") {
        HStack {
          SettingCaption("键盘操作", "在主窗口按 ⌘/ 也可以查看。")
          Spacer()
          Button("查看快捷键") { state.page = .shortcuts }
        }
      }
    case .companion:
      Section {
        Toggle(isOn: $state.showsCompanion) {
          SettingCaption("显示伙伴", "点小卷查看「此刻」。隐藏后暂停伙伴提醒和完成计数。")
        }.toggleStyle(.switch).accessibilityLabel("显示伙伴")
        CompanionStyleEditor(style: $state.companionStyle).disabled(!state.showsCompanion)
        Toggle(isOn: $state.motion) {
          SettingCaption("伙伴动效", "右键可开启自由漫游。输入、滚动、低电量或减少动态时静止。")
        }.toggleStyle(.switch).accessibilityLabel("伙伴动效").disabled(!state.showsCompanion)
      }
      Section("可选提醒") {
        Toggle(isOn: $state.reminders.breaks) {
          SettingCaption("作息提醒", "窗口连续在前台 3 小时后，下一次工作区更新时提醒休息。")
        }.accessibilityLabel("作息提醒")
        Toggle(isOn: $state.reminders.recap) {
          SettingCaption("昨日回顾", "昨天有完成记录时，今天首次打开工作区会看到完成轮数。")
        }.accessibilityLabel("昨日回顾")
      }.toggleStyle(.switch).disabled(!state.showsCompanion)
    case .subcalls:
      Section {
        Toggle(isOn: state.subcall(\.autoOpen)) {
          SettingCaption("自动显示详情", "前台会话出现新调用时显示时间线或日志。输入、选取文本或回看时不打断。")
        }.accessibilityLabel("子调用自动显示详情")
        Toggle(isOn: state.subcall(\.alerts)) {
          SettingCaption("后台告警通知", "仅在应用位于后台时提醒，不包含任务或日志正文。")
        }.accessibilityLabel("子调用后台告警通知")
      }.toggleStyle(.switch)
    case .about:
      Section {
        HStack(spacing: 16) {
          Image("AnyOneMark", bundle: .module).resizable().scaledToFit()
            .frame(width: 66, height: 66).accessibilityHidden(true)
          VStack(alignment: .leading, spacing: 5) {
            Text("anyOne").font(.title2.weight(.semibold))
            Text("Any Agent, One Window.").foregroundStyle(.secondary)
          }
        }.padding(.vertical, 10)
        let info = Bundle.main.infoDictionary
        if let version = info?["CFBundleShortVersionString"] as? String {
          #if ANYONE_DISTRIBUTION
            let build = (info?["CFBundleVersion"] as? String).map { "（构建 \($0)）" } ?? ""
            LabeledContent("版本", value: version + build)
          #else
            LabeledContent("版本", value: version)
          #endif
        }
        if let revision = state.sourceRevision {
          LabeledContent("构建提交") { Text(revision).monospaced().textSelection(.enabled) }
        }
      }
      Section("软件更新") {
        if instance != .standard {
          Text("测试实例不检查更新。").foregroundStyle(.secondary)
        } else {
          #if ANYONE_DISTRIBUTION
            UpdateControls(updates: updates)
          #else
            Text("开发版不支持应用内更新。请从 GitHub 下载正式版。").foregroundStyle(.secondary)
          #endif
        }
        LabeledContent("版本记录") {
          Button("在 GitHub 查看…", action: updates.showReleases)
        }
      }
    default: EmptyView()
    }
  }
}

#if ANYONE_DISTRIBUTION
  private struct UpdateControls: View {
    @ObservedObject var updates: UpdateMenu

    var body: some View {
      HStack {
        SettingCaption(
          "上次检查", updates.lastCheck?.formatted(date: .abbreviated, time: .shortened) ?? "尚未检查")
        Spacer()
        Button("检查更新…", action: updates.check).disabled(!updates.canCheck)
      }
      Toggle(isOn: Binding(get: { updates.automatic }, set: updates.setAutomatic)) {
        SettingCaption("自动检查更新", "定期检查新版本。安装和重启前会请你确认。")
      }.toggleStyle(.switch).accessibilityLabel("自动检查更新")
    }
  }
#endif

struct SettingCaption: View {
  let title: String
  let explanation: String

  init(_ title: String, _ explanation: String) {
    self.title = title
    self.explanation = explanation
  }

  var body: some View {
    VStack(alignment: .leading, spacing: 3) {
      Text(title)
        .font(.system(size: 13, weight: .medium))
        .foregroundStyle(DesignTokens.Text.primary.color)
      Text(explanation)
        .font(.system(size: 11.5))
        .foregroundStyle(DesignTokens.Text.secondary.color)
        .fixedSize(horizontal: false, vertical: true)
    }
    .padding(.vertical, 4)
  }
}
