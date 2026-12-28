import AppKit
import SwiftUI

struct AppearanceSettings: View {
  @ObservedObject var state: SettingsState

  var body: some View {
    Form {
      Section {
        LabeledContent {
          Picker("外观", selection: $state.appearance.mode) {
            ForEach(AppearancePreferences.Mode.allCases, id: \.self) { Text($0.rawValue) }
          }.pickerStyle(.segmented).labelsHidden().frame(width: 220)
        } label: {
          SettingCaption("外观", "选择窗口的明暗模式。")
        }
        HStack {
          SettingCaption("深色主题", "终端为深色时使用。")
          Spacer(minLength: 8)
          ForEach(TerminalPalette.darkChoices, id: \.self) { palette in
            let chosen = state.appearance.darkPalette == palette
            Button {
              state.appearance.darkPalette = palette
            } label: {
              PaletteSample(palette: palette, selected: chosen)
            }
            .buttonStyle(.plain)
            .help(palette.rawValue)
            .accessibilityLabel(palette.rawValue)
            .accessibilityAddTraits(chosen ? .isSelected : [])
          }
        }
        HStack {
          SettingCaption("浅色主题", "终端为浅色时使用。")
          Spacer()
          PaletteSample(palette: .paper, selected: false)
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(TerminalPalette.paper.rawValue)
        }
      }
      Section {
        HStack {
          SettingCaption("终端配色", "会话不中断。部分 CLI 需重启或在自身设置里换色。")
          Spacer(minLength: 8)
          Picker("终端配色", selection: $state.appearance.terminal) {
            ForEach(AppearancePreferences.Terminal.allCases, id: \.self) { Text($0.rawValue) }
          }.pickerStyle(.segmented).labelsHidden().frame(width: 200)
        }
        HStack {
          SettingCaption("终端字体", "在终端页预览并调整字体和字号。")
          Spacer()
          Button("调整字体…") { state.page = .terminal }
        }
      }
    }
    .formStyle(.grouped)
    .scrollContentBackground(.hidden)
  }
}

private struct PaletteSample: View {
  let palette: TerminalPalette
  let selected: Bool

  var body: some View {
    let colors = palette.colors
    let tile = RoundedRectangle(cornerRadius: DesignTokens.Radius.row, style: .continuous)
    let outer = RoundedRectangle(
      cornerRadius: DesignTokens.Radius.settingsCard, style: .continuous)
    VStack(alignment: .leading, spacing: 6) {
      Capsule().fill(Color(nsColor: Theme.solid(colors.foreground)))
        .frame(width: 28, height: 3)
      HStack(spacing: 4) {
        ForEach(
          [colors.ansi.1, colors.ansi.3, colors.ansi.2, colors.ansi.4, colors.ansi.5], id: \.self
        ) { hue in
          Circle().fill(Color(nsColor: Theme.solid(hue))).frame(width: 6, height: 6)
        }
      }
    }
    .frame(width: 66, height: 37)
    .background(Color(nsColor: Theme.solid(colors.background)), in: tile)
    .overlay(tile.strokeBorder(DesignTokens.Stroke.hairline.color, lineWidth: 0.5))
    .padding(4)
    .background(
      DesignTokens.Fill.rowSelected.color.opacity(selected ? 1 : 0),
      in: outer
    )
    .overlay(
      outer.strokeBorder(
        selected ? DesignTokens.Stroke.selectedRim.color : .clear, lineWidth: 0.5)
    )
    .overlay(alignment: .topTrailing) {
      if selected {
        Image(systemName: "checkmark.circle.fill")
          .symbolRenderingMode(.palette)
          .foregroundStyle(
            DesignTokens.Text.onAccent.color, DesignTokens.Semantic.accent.color
          )
          .font(.system(size: 13.5, weight: .semibold))
          .padding(1)
      }
    }
    .contentShape(Rectangle())
  }
}
