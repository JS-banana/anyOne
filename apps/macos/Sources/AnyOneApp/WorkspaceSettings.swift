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
    case .quotas: "gauge.with.dots.needle.67percent"
    case .companion: "face.smiling"
    case .subcalls: "point.3.connected.trianglepath.dotted"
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
  @Published var quotas = QuotaPreferences() {
    didSet { main?.setQuotaPreferences(quotas) }
  }
  @Published var metrics = false {
    didSet { main?.setSystemMetrics(metrics) }
  }
  @Published var motion = true {
    didSet { main?.setCompanionMotion(motion) }
  }
  @Published var fontSize = TerminalFontSize.standard {
    didSet { main?.setTerminalFontSize(fontSize) }
  }
  @Published private(set) var subcalls = SubcallPreferences()
  weak var main: MainWindow?
  var finishEditing: (() -> Void)?
  var onSubcallsChanged: ((SubcallPreferences) -> Void)?

  init(page: SettingsPage) { self.page = page }

  func connect(to window: MainWindow) {
    quotas = window.quotaPreferences
    metrics = window.showsSystemMetrics
    motion = window.companionMotion
    fontSize = window.terminalFontSize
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
  @FocusState private var navigationFocused: Bool

  var body: some View {
    NavigationSplitView {
      VStack(alignment: .leading, spacing: 0) {
        Text("设置").font(.system(size: 19, weight: .semibold))
          .padding(.horizontal, 21).padding(.top, 9).padding(.bottom, 18)
        if let marker = instance.marker {
          Text(marker).font(.system(size: 11, weight: .semibold)).monospacedDigit()
            .foregroundStyle(.orange).padding(.horizontal, 21).padding(.bottom, 8)
        }
        VStack(spacing: 4) {
          ForEach(SettingsPage.allCases) { page in
            let selected = state.page == page
            Button {
              state.page = page
              navigationFocused = true
            } label: {
              HStack(spacing: 11) {
                Image(systemName: page.symbol)
                  .font(.system(size: 15))
                  .frame(width: 20)
                  .foregroundStyle(
                    selected ? SidebarAppearance.color(0x9ad6ff) : Color.primary.opacity(0.86)
                  )
                  .accessibilityHidden(true)
                Text(page.rawValue).font(.system(size: 14, weight: .medium)).fixedSize()
                Spacer(minLength: 0)
              }
              .frame(height: 36).padding(.horizontal, 11)
              .background(
                selected ? SidebarAppearance.color(0x3a455f) : .clear, in: SidebarAppearance.row
              )
              .contentShape(Rectangle())
            }
            .buttonStyle(SidebarRowStyle(radius: 8))
            .focusable(false)
            .accessibilityAddTraits(selected ? .isSelected : [])
          }
        }
        .padding(.horizontal, 11)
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
      .background(SidebarAppearance.color(0x161825))
      .navigationSplitViewColumnWidth(min: 178, ideal: 184, max: 184)
      .toolbar(removing: .sidebarToggle)
    } detail: {
      VStack(alignment: .leading, spacing: 0) {
        HStack(spacing: 8) {
          Text(state.page.rawValue).font(.system(size: 21, weight: .semibold)).fixedSize()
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
      .background(SidebarAppearance.color(0x1c1e2b))
    }
    .navigationSplitViewStyle(.balanced)
    .tint(SidebarAppearance.color(0x77bbff))
  }

  @ViewBuilder private var detail: some View {
    switch state.page {
    case .profiles:
      PresetEditor(view: editor)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .padding(.horizontal, 22).padding(.bottom, 14)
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
        LabeledContent {
          Text("保留最后画面").foregroundStyle(.secondary)
        } label: {
          SettingCaption("Agent 退出后", "按 ⌘W 移入历史，按 ⌘Y 查看。")
        }
      }
      Section("工作区") {
        HStack {
          SettingCaption("键盘操作", "在主窗口按 ⌘/ 也可以查看。")
          Spacer()
          Button("查看快捷键") { state.page = .shortcuts }
        }
      }
    case .appearance:
      Section {
        LabeledContent("外观") { Label("深色", systemImage: "moon.fill") }
      }
    case .terminal:
      Section {
        HStack {
          SettingCaption("终端字号", "适用于所有会话。按 ⌘0 恢复默认字号。")
          Spacer(minLength: 8)
          Stepper(
            value: Binding(
              get: { state.fontSize.points }, set: { state.fontSize = TerminalFontSize($0) }
            ), in: TerminalFontSize.range
          ) {
            Text("\(state.fontSize.points) 磅").monospacedDigit()
          }
          .fixedSize().accessibilityLabel("终端字号")
          .accessibilityValue("\(state.fontSize.points) 磅")
        }
        Text("anyOne  $  echo '你好，终端'").font(
          .system(size: state.fontSize.value, design: .monospaced)
        )
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.vertical, 12).textSelection(.enabled)
      }
    case .companion:
      Section {
        Toggle(isOn: $state.motion) {
          SettingCaption("伙伴动效", "系统开启「减少动态效果」时，伙伴保持静止。")
        }.toggleStyle(.switch).accessibilityLabel("伙伴动效")
      }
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
          LabeledContent("版本", value: version)
        }
        if let revision = info?["AnyOneSourceRevision"] as? String {
          LabeledContent("构建提交") { Text(revision).monospaced().textSelection(.enabled) }
        }
      }
    default: EmptyView()
    }
  }
}

struct SettingCaption: View {
  let title: String
  let explanation: String

  init(_ title: String, _ explanation: String) {
    self.title = title
    self.explanation = explanation
  }

  var body: some View {
    VStack(alignment: .leading, spacing: 3) {
      Text(title).font(.system(size: 14, weight: .medium))
      Text(explanation).font(.system(size: 12)).foregroundStyle(.secondary)
        .fixedSize(horizontal: false, vertical: true)
    }
    .padding(.vertical, 5)
  }
}
