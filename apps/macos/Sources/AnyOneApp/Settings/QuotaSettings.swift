import SwiftUI

struct QuotaPreview: View {
  let preferences: QuotaPreferences

  static func sample(
    _ window: WorkspaceTitleBarContent.QuotaWindow, _ preferences: QuotaPreferences
  ) -> WorkspaceTitleBarContent.Quota {
    let now = Date(timeIntervalSince1970: 1_800_000_000)
    return .init(
      window: window,
      quota: .init(
        agentKind: "codex", accountID: 1, window: window.rawValue,
        usedPercent: window == .fiveHours ? 82 : 20, resetsAt: nil, observedAt: now,
        validUntil: .distantFuture
      ), now: now, display: preferences)
  }

  var body: some View {
    let limits = preferences.selectedLimits([
      Self.sample(.fiveHours, preferences), Self.sample(.sevenDays, preferences),
    ])
    HStack(spacing: 10) {
      ViewThatFits(in: .horizontal) {
        Text("示例预览")
          .font(.system(size: 11.5, weight: .medium))
          .foregroundStyle(DesignTokens.Text.secondary.color)
          .fixedSize()
        Color.clear.frame(width: 0, height: 0)
      }
      HStack(spacing: 9) {
        AgentIcon(agent: "codex", size: 15)
        Text(preferences.value.rawValue)
          .font(.system(size: 10.5, weight: .medium))
          .foregroundStyle(DesignTokens.Text.tertiary.color)
        ForEach(limits, id: \.window) { limit in
          if limit.window != limits.first?.window {
            Rectangle()
              .fill(DesignTokens.Stroke.subtle.color)
              .frame(width: 0.5, height: 12)
              .accessibilityHidden(true)
          }
          QuotaReading(limit: limit, style: preferences.style)
        }
      }
      .font(.system(size: 12, weight: .medium).monospacedDigit()).fixedSize()
      .padding(.horizontal, 11)
      .frame(height: 26)
      .background(DesignTokens.Surface.field.color, in: Capsule())
      .overlay(Capsule().strokeBorder(DesignTokens.Stroke.hairline.color, lineWidth: 0.5))
    }
    .help("使用示例额度预览顶栏样式，不会查询账号。")
  }
}

struct QuotaSettings: View {
  @ObservedObject var state: SettingsState

  var body: some View {
    SettingsPageContent {
      SettingsGroup("顶栏额度") {
        SettingRow("显示窗口", "自动显示剩余比例最低的一项。", divided: true) {
          SettingSegments(
            "显示窗口", QuotaPreferences.Window.allCases.map { ($0, $0.rawValue) },
            selection: $state.quotas.window)
        }
        SettingRow("数值", divided: true) {
          SettingSegments(
            "数值", QuotaPreferences.Value.allCases.map { ($0, $0.rawValue) },
            selection: $state.quotas.value)
        }
        SettingRow("样式", divided: true) {
          HStack(spacing: 9) {
            ForEach(QuotaPreferences.Style.allCases, id: \.self) { style in styleButton(style) }
          }
        }
        SettingRow("低额度提醒", "剩余比例达到或低于阈值时着色。伙伴会提示新出现的低额度。") {
          HStack(spacing: 14) {
            Picker("低额度阈值", selection: $state.quotas.threshold) {
              ForEach(QuotaPreferences.thresholds, id: \.self) { amount in
                Text("\(amount)%").tag(amount)
              }
            }
            .labelsHidden().frame(width: 96)
            .disabled(!state.quotas.colorsLowBalance)
            Toggle("低额度提醒", isOn: $state.quotas.colorsLowBalance)
              .labelsHidden().toggleStyle(.switch)
          }
        }
      }
      SettingsGroup("指标") {
        SettingRow("显示 CPU、内存与网速", "网速统计本机 en 接口的上下行流量。窗口较窄时隐藏。", divided: true) {
          Toggle("显示 CPU、内存与网速", isOn: $state.metrics).labelsHidden().toggleStyle(.switch)
        }
        SettingRow("显示近期均速、token 与费用", "均速包含首个 token 的等待时间。悬停在顶栏额度或路径上查看本次用量。") {
          Toggle("显示近期均速、token 与费用", isOn: $state.quotas.showsUsage).labelsHidden().toggleStyle(
            .switch)
        }
      }
    }
  }

  private func styleButton(_ style: QuotaPreferences.Style) -> some View {
    let selected = state.quotas.style == style
    let shape = RoundedRectangle(cornerRadius: DesignTokens.Radius.strip, style: .continuous)
    return Button {
      state.quotas.style = style
    } label: {
      VStack(spacing: 7) {
        QuotaReading(
          limit: QuotaPreview.sample(.fiveHours, state.quotas), style: style, showWindow: false
        )
        .font(.system(size: 13.5, weight: .semibold).monospacedDigit())
        .frame(height: 21)
        Text(style.rawValue)
          .font(.system(size: 11.5, weight: selected ? .semibold : .medium))
          .foregroundStyle(
            selected ? DesignTokens.Text.primary.color : DesignTokens.Text.secondary.color)
      }
      .frame(width: 104, height: 64)
      .background(
        selected ? DesignTokens.Fill.rowSelected.color : DesignTokens.Surface.card.color,
        in: shape
      )
      .overlay(
        shape.strokeBorder(
          selected ? DesignTokens.Stroke.selectedRim.color : DesignTokens.Stroke.hairline.color,
          lineWidth: 0.5)
      )
      .overlay(alignment: .topTrailing) {
        if selected {
          Image(systemName: "checkmark.circle.fill")
            .symbolRenderingMode(.palette)
            .foregroundStyle(
              DesignTokens.Text.onAccent.color, DesignTokens.Semantic.accent.color
            )
            .font(.system(size: 13.5))
            .padding(5)
        }
      }
      .contentShape(Rectangle())
    }
    .buttonStyle(SidebarRowStyle(radius: DesignTokens.Radius.strip))
    .accessibilityLabel(style.rawValue)
    .accessibilityAddTraits(selected ? .isSelected : [])
  }
}
