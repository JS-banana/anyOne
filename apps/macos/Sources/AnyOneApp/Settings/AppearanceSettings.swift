import AppKit
import SwiftUI

struct AppearanceSettings: View {
  @ObservedObject var state: SettingsState
  @Environment(\.colorScheme) private var scheme
  @Environment(\.colorSchemeContrast) private var contrast
  @Environment(\.controlActiveState) private var active
  @State private var sample: TerminalPalette?

  var body: some View {
    let matching = state.appearance.style(
      dark: scheme == .dark, contrast: Theme.contrast(contrast) == .increased)
    let palette = sample ?? matching.palette
    return SettingsPageContent {
      SettingsGroup {
        SettingRow("窗口外观", divided: true) {
          SettingSegments(
            "窗口外观", AppearancePreferences.Mode.allCases.map { ($0, $0.rawValue) },
            selection: $state.appearance.mode)
        }
        SettingRow("终端配色") {
          SettingSegments(
            "终端配色", AppearancePreferences.Terminal.allCases.map { ($0, $0.rawValue) },
            selection: $state.appearance.terminal)
        }
      }
      VStack(alignment: .leading, spacing: 10) {
        SettingsHeading("深色方案")
        HStack(spacing: 12) {
          ForEach(TerminalPalette.darkChoices, id: \.self) { palette in
            let selected = state.appearance.darkPalette == palette
            Button {
              sample = nil
              state.appearance.darkPalette = palette
            } label: {
              PaletteSample(palette: palette, selected: selected, previewing: sample == palette)
            }
            .buttonStyle(.plain)
            .onHover { inside in
              if inside { sample = palette } else if sample == palette { sample = nil }
            }
            .help("预览\(palette.rawValue)，点按设为深色方案")
            .accessibilityLabel(palette.rawValue)
            .accessibilityAddTraits(selected ? .isSelected : [])
          }
        }
      }
      VStack(alignment: .leading, spacing: 10) {
        HStack {
          SettingsHeading("终端预览")
          Spacer()
          Text(sample == nil ? palette.rawValue : "试色 · \(palette.rawValue)")
            .font(.system(size: 11.5, weight: .medium))
            .foregroundStyle(
              sample == nil ? DesignTokens.Text.secondary.color : DesignTokens.Text.accent.color)
        }
        TerminalSample(
          style: TerminalStyle(palette: palette, increasedContrast: matching.increasedContrast),
          font: state.fontSize)
        Text("浅色使用「\(TerminalPalette.paper.rawValue)」。部分 CLI 需要在自身设置中切换配色。")
          .font(.system(size: 11.5)).foregroundStyle(DesignTokens.Text.secondary.color)
          .padding(.leading, 2)
      }
    }
    .onChange(of: active) { if active == .inactive { sample = nil } }
  }
}

private struct PaletteSample: View {
  let palette: TerminalPalette
  let selected: Bool
  let previewing: Bool

  var body: some View {
    let colors = palette.colors
    let shape = RoundedRectangle(cornerRadius: 9, style: .continuous)
    return VStack(spacing: 9) {
      HStack(spacing: 0) {
        VStack(alignment: .leading, spacing: 6) {
          lines(
            [0.54, 0.90, 1, 0.75],
            [colors.foreground, colors.foreground, colors.ansi.4, colors.foreground])
        }
        .opacity(0.55).padding(.horizontal, 6)
        .frame(maxHeight: .infinity)
        .background(Color.white.opacity(0.055))
        .frame(maxWidth: 42)
        VStack(alignment: .leading, spacing: 5) {
          lines(
            [0.56, 1, 0.77, 0.62, 0.81],
            [colors.foreground, colors.ansi.4, colors.ansi.2, colors.ansi.1, colors.ansi.8])
        }
        .padding(.horizontal, 9)
        .frame(maxWidth: .infinity)
      }
      .frame(height: 78)
      .background(Color(nsColor: Theme.solid(colors.background)))
      .clipShape(shape)
      .overlay {
        shape.inset(by: -2).strokeBorder(
          selected
            ? DesignTokens.Text.accent.color
            : previewing ? DesignTokens.Text.secondary.color : DesignTokens.Stroke.hairline.color,
          lineWidth: selected ? 2 : 1)
      }
      HStack(spacing: 4) {
        if selected {
          Image(systemName: "checkmark").font(.system(size: 10, weight: .semibold))
        }
        Text(palette.rawValue).font(.system(size: 12, weight: selected ? .semibold : .medium))
      }
      .foregroundStyle(
        selected ? DesignTokens.Text.accent.color : DesignTokens.Text.secondary.color)
    }.contentShape(Rectangle())
  }

  private func lines(_ widths: [CGFloat], _ colors: [UInt32]) -> some View {
    ForEach(widths.indices, id: \.self) { index in
      GeometryReader { proxy in
        Capsule().fill(Color(nsColor: Theme.solid(colors[index])))
          .frame(width: proxy.size.width * widths[index])
      }.frame(height: 3)
    }
  }
}
