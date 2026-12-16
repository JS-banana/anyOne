import SwiftUI

struct WorkspaceWelcome: View {
  struct Project: Equatable {
    let id: Int64
    let name: String
  }

  var state = WelcomeState()
  var project: Project?
  var start: (Int64?, WorkspaceShortcut.Action) -> Void = { _, _ in }
  var registerPresetButton: (NSView) -> Void = { _ in }
  var canAdd = false
  @State private var showsTools = false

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
        VStack(spacing: 6) {
          launchButton(project.id, .newTerminal, "新建终端", "terminal", "⌘T")
          launchButton(project.id, .choosePreset, "用预设新建会话", "rectangle.stack.badge.plus", "⇧⌘N")
            .background(
              WorkspaceControlAnchor(register: registerPresetButton).allowsHitTesting(false))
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
    _ id: Int64?, _ action: WorkspaceShortcut.Action, _ title: String, _ symbol: String,
    _ shortcut: String
  ) -> some View {
    Button {
      start(id, action)
    } label: {
      HStack(spacing: 11) {
        Image(systemName: symbol)
          .frame(width: 18)
          .foregroundStyle(id.map(SidebarAppearance.accent) ?? Theme.link.color)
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
      .background(
        action == .newTerminal ? Theme.link.color.opacity(0.14) : Color.primary.opacity(0.045),
        in: RoundedRectangle(cornerRadius: 9)
      )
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
      Text("anyOne")
        .font(.system(size: 23, weight: .semibold, design: .rounded))
        .accessibilityAddTraits(.isHeader)
      if canAdd {
        VStack(spacing: 6) {
          launchButton(nil, .newTerminal, "打开终端…", "terminal", "⌘T")
          launchButton(nil, .addProject, "添加项目…", "folder.badge.plus", "⇧⌘O")
        }
        .frame(maxWidth: 298)
        .padding(.top, 22)
      }
      Button {
        showsTools.toggle()
      } label: {
        Label("本机工具", systemImage: showsTools ? "chevron.down" : "chevron.right")
          .font(.system(size: 12, weight: .medium))
          .foregroundStyle(.secondary)
          .padding(6)
      }
      .buttonStyle(.plain)
      .accessibilityValue(showsTools ? "已展开" : "已收起")
      .help(state.phase.text)
      .padding(.top, 12)
      if showsTools {
        VStack(spacing: 0) {
          let rows = state.rows
          ForEach(WelcomeState.kinds.indices, id: \.self) { index in
            if index > 0 { Divider().opacity(0.55) }
            tool(WelcomeState.kinds[index], summary: rows[index])
          }
          Text(state.phase.text).font(.system(size: 11)).foregroundStyle(.secondary)
            .padding(.vertical, 6)
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 3)
        .background(.primary.opacity(0.035), in: RoundedRectangle(cornerRadius: 12))
        .overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(.primary.opacity(0.09)))
      }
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
