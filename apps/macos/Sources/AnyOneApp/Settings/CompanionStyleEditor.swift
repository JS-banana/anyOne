import SwiftUI

/// A parked, true-size preview. Opening Settings never starts a second player.
struct CompanionStyleEditor: View {
  @Binding var style: CompanionStyle
  @Environment(\.colorScheme) private var scheme
  @Environment(\.colorSchemeContrast) private var contrast

  var body: some View {
    HStack(spacing: 20) {
      CompanionBadge(
        mood: .idle, lane: nil, contrast: Theme.contrast(contrast) == .increased,
        style: style, open: nil, register: { _ in }
      )
      .frame(minWidth: 220, maxWidth: .infinity)
      .frame(height: 88)
      .clipShape(RoundedRectangle(cornerRadius: DesignTokens.Radius.strip, style: .continuous))
      .allowsHitTesting(false)
      .accessibilityHidden(true)
      VStack(spacing: 8) {
        HStack(spacing: 4) {
          Text("毛色")
          Text(style.coat.title)
            .font(.system(size: 11)).foregroundStyle(DesignTokens.Text.secondary.color)
          Spacer(minLength: 0)
          ForEach(CompanionStyle.Coat.allCases, id: \.self) { coat in
            swatch(coat)
          }
        }
        HStack {
          Text("昼夜")
          Spacer()
          Picker("昼夜", selection: $style.light) {
            ForEach(CompanionStyle.Light.allCases, id: \.self) { light in
              Text(light.title).tag(light)
            }
          }.labelsHidden().pickerStyle(.menu)
        }
        HStack {
          Text("简景")
          Spacer()
          Toggle("简景", isOn: $style.simple)
            .labelsHidden().toggleStyle(.switch).controlSize(.small)
            .help("收起远景和天气，保留小卷与项目灯")
        }
      }.frame(width: 184)
    }.padding(.vertical, 4)
  }

  private func swatch(_ coat: CompanionStyle.Coat) -> some View {
    let palette = coat.palette(night: scheme == .dark)
    let chosen = style.coat == coat
    return Button {
      style.coat = coat
    } label: {
      Circle()
        .fill(Color(nsColor: Theme.solid(palette.body)))
        .overlay {
          if chosen {
            Image(systemName: "checkmark")
              .font(.system(size: 11, weight: .bold))
              .foregroundStyle(Color(nsColor: Theme.solid(0x201527)))
          }
        }
        .frame(width: 19, height: 19)
        .frame(width: 25, height: 25)
        .overlay {
          if chosen { Circle().strokeBorder(DesignTokens.Text.primary.color, lineWidth: 1.5) }
        }
        .contentShape(Rectangle())
    }
    .buttonStyle(.plain)
    .accessibilityLabel(coat.title)
    .accessibilityAddTraits(chosen ? .isSelected : [])
    .help(coat.title)
  }
}
