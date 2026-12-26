import CAnyoneCore
import SwiftUI

struct WorkspaceWelcome: View {
  struct Entry: Equatable, Identifiable {
    let row: WorkspaceSidebarContent.Row
    let lifecycle: UInt32
    var id: UUID { row.id }
    var needsAttention: Bool { row.activity == .waiting || row.activity == .completed }

    func matches(_ session: WorkspaceSnapshot.Session) -> Bool {
      WorkspaceSidebarContent.Run(session) == row.run
        && session.lifecycle == lifecycle && !session.displaced && !session.verifyingExit
    }
  }

  struct Project: Equatable {
    let id: Int64
    let name: String
    let root: String
    let attention: [Entry]
    let recent: [Entry]

    init(
      _ group: WorkspaceSidebarContent.Group, in snapshot: WorkspaceSnapshot,
      activity: WorkspaceSidebarContent.Activity, directory: String? = nil
    ) {
      id = group.id
      name = group.name
      root = directory ?? group.root
      let sessions = Dictionary(uniqueKeysWithValues: snapshot.sessions.map { ($0.id, $0) })
      let entries = group.sessions.compactMap { row -> Entry? in
        guard let session = sessions[row.id], !row.displaced, !session.verifyingExit,
          session.lifecycle != AnyoneClosing.rawValue
        else { return nil }
        return Entry(row: row, lifecycle: session.lifecycle)
      }
      let pending = Dictionary(
        uniqueKeysWithValues: entries.filter(\.needsAttention).map { ($0.id, $0) })
      attention = activity.ordered.compactMap { pending[$0] }
      recent = Array(
        entries.filter { !$0.needsAttention }
          .sorted { $0.row.lastActive > $1.row.lastActive }.prefix(3))
    }
  }

  var state = WelcomeState()
  var project: Project?
  var start: (Int64?, WorkspaceShortcut.Action) -> Void = { _, _ in }
  var openSession: (Entry) -> Void = { _ in }
  var registerPresetButton: (NSView) -> Void = { _ in }
  var canAdd = false
  @State private var showsTools = false

  var body: some View {
    content
      .frame(maxWidth: .infinity, maxHeight: .infinity)
      .background(WorkspaceBackdrop(area: .welcome))
  }

  @ViewBuilder
  private var content: some View {
    if let project {
      let populated = !project.attention.isEmpty || !project.recent.isEmpty
      VStack(spacing: 0) {
        if populated {
          HStack(spacing: 12) {
            Image(systemName: "folder.fill")
              .font(.system(size: 26))
              .foregroundStyle(SidebarAppearance.folderColor(project.id))
              .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 3) {
              Text(verbatim: project.name).font(.system(size: 19, weight: .semibold))
                .accessibilityAddTraits(.isHeader)
              Text(verbatim: WorkspaceDirectory.display(project.root))
                .font(.system(size: 12)).foregroundStyle(Theme.neutral.color)
            }
            .lineLimit(1).truncationMode(.middle)
            Spacer(minLength: 0)
          }
          .padding(.horizontal, 9)
          .help(WorkspaceDirectory.display(project.root))
          let sessions = VStack(spacing: 0) {
            sessionList("待处理与未读", entries: project.attention)
            sessionList("最近会话", entries: project.recent)
          }
          ViewThatFits(in: .vertical) {
            sessions.fixedSize(horizontal: false, vertical: true)
            ScrollView { sessions }
          }
          HStack(spacing: 8) {
            projectButtons(project.id)
          }
          .padding(.top, 16)
        } else {
          Image(systemName: "folder.fill")
            .font(.system(size: 33))
            .foregroundStyle(SidebarAppearance.folderColor(project.id))
            .accessibilityHidden(true)
          Text(verbatim: project.name)
            .font(.system(size: 22, weight: .semibold))
            .lineLimit(1)
            .truncationMode(.middle)
            .accessibilityAddTraits(.isHeader)
            .help(WorkspaceDirectory.display(project.root))
            .padding(.top, 10)
          Text(verbatim: WorkspaceDirectory.display(project.root))
            .font(.system(size: 12)).foregroundStyle(Theme.neutral.color)
            .lineLimit(1).truncationMode(.middle).padding(.top, 5)
            .help(WorkspaceDirectory.display(project.root))
          VStack(spacing: 6) {
            projectButtons(project.id)
          }
          .padding(.top, 23)
        }
      }
      .frame(maxWidth: populated ? 424 : 338)
      .padding(.horizontal, 18)
      .padding(.vertical, 12)
    } else {
      ViewThatFits(in: .vertical) {
        panel.fixedSize(horizontal: false, vertical: true)
        ScrollView { panel }
      }
    }
  }

  @ViewBuilder
  private func projectButtons(_ project: Int64) -> some View {
    launchButton(project, .newTerminal, "新建终端", "terminal", "⌘T")
    launchButton(project, .choosePreset, "选择 Agent…", "rectangle.stack.badge.plus", "⇧⌘N")
  }

  @ViewBuilder
  private func sessionList(_ title: String, entries: [Entry]) -> some View {
    if !entries.isEmpty {
      VStack(alignment: .leading, spacing: 1) {
        HStack(spacing: 10) {
          Text(title).font(.system(size: 12, weight: .semibold)).fixedSize()
            .foregroundStyle(Theme.neutral.color).accessibilityAddTraits(.isHeader)
          Rectangle().fill(.primary.opacity(0.13)).frame(height: 1)
        }
        .padding(.horizontal, 9).padding(.bottom, 4)
        ForEach(entries) { entry in
          let row = entry.row
          let status = row.activity.map(row.activityDetail) ?? row.status.text
          let detail = [
            AgentAppearance.name(row.agent), status, row.directory?.description,
            row.lastActive.formatted(date: .abbreviated, time: .shortened),
          ]
          .compactMap { $0 }.joined(separator: "，")
          Button {
            openSession(entry)
          } label: {
            HStack(spacing: 9) {
              SidebarAgentMark(agent: row.agent)
              VStack(alignment: .leading, spacing: 3) {
                Text(verbatim: row.title)
                  .font(.system(size: 13, weight: row.unread ? .semibold : .medium))
                HStack(spacing: 4) {
                  Text(status).layoutPriority(1)
                    .foregroundStyle(
                      row.activityTarget().subcall != nil
                        ? Theme.amber.color
                        : row.status.running
                          ? Theme.highlight.color
                          : row.status.ready || row.status.hollow
                            ? Theme.neutral.color : row.status.tone.color)
                  if let directory = row.directoryLabel {
                    Text(verbatim: "·  \(directory)").truncationMode(.middle)
                  }
                }
                .font(.system(size: 11)).foregroundStyle(Theme.neutral.color)
              }
              Spacer(minLength: 0)
              Text(WorkspacePresentation.localTime(row.lastActive))
                .font(.system(size: 11).monospacedDigit()).foregroundStyle(Theme.neutral.color)
                .fixedSize()
              Image(systemName: "chevron.right").font(.system(size: 10, weight: .medium))
                .foregroundStyle(Theme.neutral.color).accessibilityHidden(true)
            }
            .lineLimit(1)
            .padding(.horizontal, 8).frame(height: 43)
            .contentShape(Rectangle())
          }
          .buttonStyle(SidebarRowStyle(radius: 8))
          .accessibilityLabel(row.title)
          .accessibilityValue(detail)
          .accessibilityHint(row.status.hollow ? "点按后按需恢复此会话" : "查看此会话")
          .help(row.title + "\n" + detail)
        }
      }
      .padding(.top, 14)
    }
  }

  private func launchButton(
    _ id: Int64?, _ action: WorkspaceShortcut.Action, _ title: String, _ symbol: String,
    _ shortcut: String
  ) -> some View {
    Button {
      start(id, action)
    } label: {
      HStack(spacing: 8) {
        Image(systemName: symbol)
          .frame(width: 18)
          .foregroundStyle(id.map(SidebarAppearance.folderColor) ?? Theme.link.color)
          .accessibilityHidden(true)
        Text(title).fontWeight(.medium).fixedSize()
        Spacer(minLength: 3)
        ViewThatFits(in: .horizontal) {
          Text(shortcut)
            .font(.system(size: 11, weight: .medium))
            .foregroundStyle(Theme.neutral.color)
            .padding(.horizontal, 6).padding(.vertical, 3)
            .background(.primary.opacity(0.055), in: RoundedRectangle(cornerRadius: 5))
            .fixedSize()
          Color.clear.frame(width: 0, height: 0)
        }
        .accessibilityHidden(true)
      }
      .font(.system(size: 13))
      .padding(.horizontal, 10)
      .frame(height: 45)
      .background(
        action == .newTerminal ? Theme.link.color.opacity(0.14) : Color.primary.opacity(0.045),
        in: RoundedRectangle(cornerRadius: 9)
      )
      .overlay(RoundedRectangle(cornerRadius: 9).strokeBorder(.primary.opacity(0.08)))
      .contentShape(Rectangle())
    }
    .buttonStyle(SidebarRowStyle(radius: 9))
    .disabled(!canAdd)
    .accessibilityHint(shortcut)
    .help("\(title)（\(shortcut)）")
    .background {
      if action == .choosePreset {
        WorkspaceControlAnchor(register: registerPresetButton).allowsHitTesting(false)
      }
    }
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
          launchButton(nil, .choosePreset, "选择 Agent…", "rectangle.stack.badge.plus", "⇧⌘N")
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
      AgentIcon(agent: kind, size: 22).accessibilityHidden(true)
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
