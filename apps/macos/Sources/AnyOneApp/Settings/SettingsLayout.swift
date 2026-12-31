import SwiftUI

/// One content column for the independent settings window. The scroll view
/// keeps multiline hints and validation text reachable at the minimum height.
struct SettingsPageContent<Content: View>: View {
  @ViewBuilder let content: () -> Content

  var body: some View {
    ScrollView {
      VStack(alignment: .leading, spacing: 22) { content() }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, 30)
        .padding(.bottom, 24)
    }
    .scrollBounceBehavior(.basedOnSize)
  }
}

struct SettingsGroup<Content: View>: View {
  let title: String?
  @ViewBuilder let content: () -> Content

  init(_ title: String? = nil, @ViewBuilder content: @escaping () -> Content) {
    self.title = title
    self.content = content
  }

  var body: some View {
    VStack(alignment: .leading, spacing: 10) {
      if let title { SettingsHeading(title) }
      VStack(alignment: .leading, spacing: 0) { content() }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, 15)
        .background(
          DesignTokens.Surface.settingsGroup.color,
          in: RoundedRectangle(cornerRadius: DesignTokens.Radius.settingsCard, style: .continuous))
    }
  }
}

struct SettingsHeading: View {
  let title: String
  init(_ title: String) { self.title = title }
  var body: some View {
    Text(title)
      .font(.system(size: 11.5, weight: .semibold))
      .foregroundStyle(DesignTokens.Text.secondary.color)
      .padding(.horizontal, 2)
      .accessibilityAddTraits(.isHeader)
  }
}

struct SettingRow<Control: View>: View {
  let title: String
  let hint: String?
  let divided: Bool
  @ViewBuilder let control: () -> Control

  init(
    _ title: String, _ hint: String? = nil, divided: Bool = false,
    @ViewBuilder control: @escaping () -> Control
  ) {
    self.title = title
    self.hint = hint
    self.divided = divided
    self.control = control
  }

  var body: some View {
    HStack(spacing: 12) {
      VStack(alignment: .leading, spacing: 4) {
        Text(title)
          .font(.system(size: 13))
          .foregroundStyle(DesignTokens.Text.primary.color)
        if let hint {
          Text(hint).font(.system(size: 11.5)).foregroundStyle(DesignTokens.Text.secondary.color)
        }
      }
      .fixedSize(horizontal: false, vertical: true)
      Spacer(minLength: 0)
      control()
    }
    .padding(.vertical, 8)
    .frame(minHeight: 50)
    .overlay(alignment: .bottom) {
      if divided { Rectangle().fill(DesignTokens.Stroke.hairline.color).frame(height: 1) }
    }
  }
}

/// SwiftUI's segmented Picker shrinks to its labels in a live title-bar
/// window. Distribute the native segments across the same control column.
struct SettingSegments<Value: Equatable>: NSViewRepresentable {
  let title: String
  let choices: [(Value, String)]
  @Binding var selection: Value

  init(_ title: String, _ choices: [(Value, String)], selection: Binding<Value>) {
    self.title = title
    self.choices = choices
    _selection = selection
  }

  func makeCoordinator() -> Coordinator { Coordinator(self) }

  func makeNSView(context: Context) -> NSSegmentedControl {
    let view = NSSegmentedControl(
      labels: choices.map(\.1), trackingMode: .selectOne,
      target: context.coordinator, action: #selector(Coordinator.choose(_:)))
    view.segmentDistribution = .fillEqually
    view.controlSize = .large
    view.setAccessibilityLabel(title)
    view.setContentHuggingPriority(.defaultLow, for: .horizontal)
    return view
  }

  func updateNSView(_ view: NSSegmentedControl, context: Context) {
    context.coordinator.control = self
    view.selectedSegment = choices.firstIndex { $0.0 == selection } ?? -1
  }

  func sizeThatFits(
    _ proposal: ProposedViewSize, nsView: NSSegmentedControl,
    context: Context
  ) -> CGSize? {
    CGSize(width: 229, height: 28)
  }

  @MainActor final class Coordinator: NSObject {
    var control: SettingSegments
    init(_ control: SettingSegments) { self.control = control }

    @objc func choose(_ sender: NSSegmentedControl) {
      let index = sender.selectedSegment
      guard control.choices.indices.contains(index) else { return }
      control.selection = control.choices[index].0
    }
  }
}
