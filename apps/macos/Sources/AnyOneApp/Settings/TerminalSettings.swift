import AppKit
import SwiftUI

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
