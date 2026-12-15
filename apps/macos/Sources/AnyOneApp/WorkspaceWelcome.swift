import SwiftUI

struct WorkspaceWelcome: View {
  struct Project: Equatable {
    let id: Int64
    let name: String
    let hasSessions: Bool
  }

  var state = WelcomeState()
  var project: Project?
  var start: (Int64, WorkspaceShortcut.Action) -> Void = { _, _ in }
  var registerPresetButton: (NSView) -> Void = { _ in }
  var canAdd = false
  var addProject: () -> Void = {}

  var body: some View {
    ViewThatFits(in: .vertical) {
      content.fixedSize(horizontal: false, vertical: true)
      ScrollView { content }
    }
    .frame(maxWidth: .infinity, maxHeight: .infinity)
    .background(WorkspaceBackdrop(area: .welcome))
  }

  @ViewBuilder
  private var content: some View {
    if let project {
      VStack(spacing: 0) {
        Image(systemName: "folder.fill")
          .font(.system(size: 33))
          .foregroundStyle(SidebarAppearance.accent(project.id).gradient)
          .accessibilityHidden(true)
        Text(verbatim: project.name)
          .font(.system(size: 22, weight: .semibold))
          .lineLimit(1)
          .truncationMode(.middle)
          .accessibilityAddTraits(.isHeader)
          .help(project.name)
          .padding(.top, 10)
        if project.hasSessions {
          Text("从侧栏选择会话，或在这里新建。")
            .font(.system(size: 12)).foregroundStyle(.secondary)
            .padding(.top, 6)
        }
        VStack(spacing: 6) {
          launchButton(project.id, .choosePreset, "用预设新建会话", "rectangle.stack.badge.plus", "⇧⌘N")
            .background(
              WorkspaceControlAnchor(register: registerPresetButton).allowsHitTesting(false))
          launchButton(project.id, .newTerminal, "新建终端", "terminal", "⌘T")
        }
        .padding(.top, 23)
      }
      .frame(maxWidth: 338)
      .padding(20)
    } else {
      panel
    }
  }

  private func launchButton(
    _ id: Int64, _ action: WorkspaceShortcut.Action, _ title: String, _ symbol: String,
    _ shortcut: String
  ) -> some View {
    Button {
      start(id, action)
    } label: {
      HStack(spacing: 11) {
        Image(systemName: symbol)
          .frame(width: 18)
          .foregroundStyle(SidebarAppearance.accent(id))
          .accessibilityHidden(true)
        Text(title).fontWeight(.medium)
        Spacer(minLength: 3)
        Text(shortcut)
          .font(.system(size: 11, weight: .medium))
          .foregroundStyle(.secondary)
          .padding(.horizontal, 6).padding(.vertical, 3)
          .background(.primary.opacity(0.055), in: RoundedRectangle(cornerRadius: 5))
          .accessibilityHidden(true)
      }
      .font(.system(size: 13))
      .padding(.horizontal, 14)
      .frame(height: 45)
      .background(.primary.opacity(0.045), in: RoundedRectangle(cornerRadius: 9))
      .overlay(RoundedRectangle(cornerRadius: 9).strokeBorder(.primary.opacity(0.08)))
      .contentShape(Rectangle())
    }
    .buttonStyle(SidebarRowStyle(radius: 9))
    .help("\(title)（\(shortcut)）")
  }

  private var panel: some View {
    VStack(spacing: 0) {
      Image("AnyOneMark", bundle: .module)
        .resizable().frame(width: 68, height: 68)
        .accessibilityHidden(true)
      Text("欢迎使用 anyOne")
        .font(.system(size: 23, weight: .semibold, design: .rounded))
        .accessibilityAddTraits(.isHeader)
      if canAdd {
        Text("选择一个项目，开始对话或打开终端。")
          .font(.system(size: 12))
          .foregroundStyle(.secondary)
          .multilineTextAlignment(.center)
          .padding(.top, 6)
        Button(action: addProject) {
          HStack(spacing: 8) {
            Label("添加项目", systemImage: "folder.badge.plus")
              .font(.system(size: 13, weight: .medium))
            Text("⇧⌘O")
              .foregroundStyle(.primary.opacity(0.76))
              .font(.system(size: 11, weight: .medium))
              .accessibilityHidden(true)
          }
          .padding(.horizontal, 6)
        }
        .buttonStyle(.borderedProminent)
        .controlSize(.large)
        .help("添加项目（⇧⌘O）")
        .padding(.top, 16)
      }
      HStack {
        Text("本机命令行工具").fontWeight(.medium)
        Spacer(minLength: 6)
        Text(state.phase.text).lineLimit(1).truncationMode(.middle).help(state.phase.text)
      }
      .font(.system(size: 11))
      .foregroundStyle(.secondary)
      .padding(.top, 27)
      .padding(.bottom, 8)
      VStack(spacing: 0) {
        let rows = state.rows
        ForEach(WelcomeState.kinds.indices, id: \.self) { index in
          if index > 0 { Divider().opacity(0.55) }
          tool(WelcomeState.kinds[index], summary: rows[index])
        }
      }
      .padding(.horizontal, 14)
      .padding(.vertical, 3)
      .background(.primary.opacity(0.035), in: RoundedRectangle(cornerRadius: 12))
      .overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(.primary.opacity(0.09)))
    }
    .frame(maxWidth: 474)
    .padding(.horizontal, 22)
    .padding(.vertical, 12)
  }

  private func tool(_ kind: String, summary: String) -> some View {
    let cli = state.detection?.agents.first { $0.kind == kind }
    return HStack(spacing: 9) {
      AgentIcon(agent: kind, size: 18).accessibilityHidden(true)
      Text(AgentAppearance.name(kind))
        .font(.system(size: 12, weight: .semibold))
        .fixedSize()
      Spacer(minLength: 2)
      if let cli {
        if let path = cli.path {
          Text(verbatim: path)
            .font(.system(size: 11, design: .monospaced))
            .foregroundStyle(.secondary)
            .lineLimit(1)
            .truncationMode(.middle)
          if kind == "codex" {
            Text(cli.nodeOK ? "Node" : "未找到 Node")
              .font(.system(size: 10, weight: .medium))
              .padding(.horizontal, 5)
              .padding(.vertical, 2)
              .background(.primary.opacity(0.07), in: RoundedRectangle(cornerRadius: 4))
              .fixedSize()
          }
        } else {
          Text("未找到").font(.system(size: 11)).foregroundStyle(.secondary)
        }
        if !cli.found {
          Image(systemName: "minus.circle").foregroundStyle(.secondary)
        } else if kind == "codex" && !cli.nodeOK {
          Image(systemName: "exclamationmark.circle").foregroundStyle(Theme.amber.color)
        } else {
          Image(systemName: "checkmark.circle.fill")
            .foregroundStyle(Theme.success.color)
        }
      } else {
        Text(summary).font(.system(size: 11)).foregroundStyle(.secondary)
      }
    }
    .frame(height: 34)
    .help(summary)
    .accessibilityElement(children: .ignore)
    .accessibilityLabel("\(AgentAppearance.name(kind))，\(summary)")
  }
}
