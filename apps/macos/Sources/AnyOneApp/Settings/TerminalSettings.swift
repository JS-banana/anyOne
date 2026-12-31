import AppKit
import SwiftUI

struct TerminalSettings: View {
  @ObservedObject var state: SettingsState
  @State private var families: [String] = []
  @Environment(\.colorScheme) private var scheme
  @Environment(\.colorSchemeContrast) private var contrast

  var body: some View {
    SettingsPageContent {
      SettingsGroup {
        SettingRow("终端字体", "已安装的等宽字体", divided: true) {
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
          }.labelsHidden().lineLimit(1).frame(width: 229, alignment: .trailing)
        }
        SettingRow("终端字号", "适用于所有会话。按 ⌘0 恢复默认字号。") {
          HStack(spacing: 12) {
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
      }
      VStack(alignment: .leading, spacing: 10) {
        SettingsHeading("字体预览")
        TerminalSample(
          style: state.appearance.style(
            dark: scheme == .dark, contrast: Theme.contrast(contrast) == .increased),
          font: state.fontSize, showsGlyphs: true)
      }
    }
    .task {
      let installed = await onUtility { TerminalFonts.availableFamilies() }
      guard !Task.isCancelled else { return }
      families = installed
    }
  }
}

/// Uses only local sample text and the same palette as the terminal renderer.
struct TerminalSample: View {
  let style: TerminalStyle
  let font: TerminalFont
  var showsGlyphs = false

  private var selectedFont: Font {
    if let family = font.family { return .custom(family, fixedSize: font.value) }
    return .system(size: font.value, design: .monospaced)
  }

  var body: some View {
    let colors = style.colors
    let prompt = Color(nsColor: Theme.solid(colors.ansi.2))
    return VStack(alignment: .leading, spacing: 6) {
      HStack(spacing: 0) {
        Text("➜  ").foregroundStyle(prompt)
        Text("anyOne  ").fontWeight(.semibold).foregroundStyle(
          Color(nsColor: Theme.solid(colors.ansi.4)))
        Text("git status")
      }
      HStack(spacing: 0) {
        Text("On branch ").foregroundStyle(Color(nsColor: Theme.solid(colors.ansi.1)))
        Text("main")
      }
      Text(showsGlyphs ? "你好，终端  AaBb  0123  →  ✓" : "工作树干净。")
      HStack(spacing: 0) {
        Text("➜  ").foregroundStyle(prompt)
        Text("█").foregroundStyle(Color(nsColor: Theme.solid(colors.cursor)))
      }
    }
    .font(selectedFont).textSelection(.enabled)
    .foregroundStyle(Color(nsColor: Theme.solid(colors.foreground)))
    .padding(.horizontal, 22).padding(.vertical, 18)
    .frame(maxWidth: .infinity, minHeight: 130, alignment: .leading)
    .background(
      Color(nsColor: Theme.solid(colors.background)),
      in: RoundedRectangle(cornerRadius: DesignTokens.Radius.settingsCard))
  }
}
