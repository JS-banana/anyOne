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
    let tile = RoundedRectangle(cornerRadius: 8, style: .continuous)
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
    .overlay(tile.strokeBorder(.primary.opacity(0.13)))
    .padding(5)
    .background(
      Theme.settingsSelection.color.opacity(selected ? 1 : 0),
      in: RoundedRectangle(cornerRadius: 11)
    )
    .overlay(alignment: .topTrailing) {
      if selected {
        Image(systemName: "checkmark.circle.fill")
          .symbolRenderingMode(.palette)
          .foregroundStyle(.white, Color.accentColor)
          .font(.system(size: 14, weight: .semibold))
      }
    }
    .contentShape(Rectangle())
  }
}

struct TerminalSettings: View {
  @ObservedObject var state: SettingsState
  @State private var families: [String] = []

  private var font: Font {
    let size = state.fontSize.value
    if let family = state.fontSize.family {
      return .custom(family, fixedSize: size)
    }
    return .system(size: size, design: .monospaced)
  }

  var body: some View {
    let appearance = state.appearance
    Form {
      Section {
        HStack {
          SettingCaption("终端字体", "列出已安装的等宽字体。")
          Spacer(minLength: 8)
          Picker(
            "终端字体",
            selection: Binding(
              get: { state.fontSize.family },
              set: { state.fontSize = TerminalFont(state.fontSize.points, family: $0) }
            )
          ) {
            Text("系统等宽字体").tag(String?.none)
            if let current = state.fontSize.family, !families.contains(current) {
              Text(current).tag(Optional(current))
            }
            ForEach(families, id: \.self) { Text($0).tag(Optional($0)) }
          }
          .labelsHidden().frame(width: 214, alignment: .trailing)
        }
        HStack {
          SettingCaption("终端字号", "适用于所有会话。按 ⌘0 恢复默认字号。")
          Spacer(minLength: 8)
          Text("\(state.fontSize.points) 磅").monospacedDigit().accessibilityHidden(true)
          Stepper(
            "终端字号",
            value: Binding(
              get: { state.fontSize.points },
              set: { state.fontSize = TerminalFont($0, family: state.fontSize.family) }
            ), in: TerminalFont.range
          )
          .labelsHidden().fixedSize()
          .accessibilityValue("\(state.fontSize.points) 磅")
        }
      }
      Section("预览") {
        let colors = appearance.style(
          dark: scheme == .dark, contrast: Theme.contrast(contrast) == .increased
        ).colors
        VStack(alignment: .leading, spacing: 6) {
          Text(verbatim: "anyOne  $  echo '你好，终端'")
          Text(verbatim: "AaBb  0123  →  ✓").foregroundStyle(
            Color(nsColor: Theme.solid(colors.ansi.2)))
        }
        .font(font).textSelection(.enabled)
        .foregroundStyle(Color(nsColor: Theme.solid(colors.foreground)))
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(16)
        .background(
          Color(nsColor: Theme.solid(colors.background)), in: RoundedRectangle(cornerRadius: 8)
        )
        .padding(.vertical, 5)
      }
    }
    .formStyle(.grouped)
    .scrollContentBackground(.hidden)
    .task {
      let installed = await onUtility { TerminalFonts.availableFamilies() }
      guard !Task.isCancelled else { return }
      families = installed
    }
  }

  @Environment(\.colorScheme) private var scheme
  @Environment(\.colorSchemeContrast) private var contrast
}
