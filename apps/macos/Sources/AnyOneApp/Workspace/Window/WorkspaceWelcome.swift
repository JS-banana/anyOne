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
  @Environment(\.colorSchemeContrast) private var systemContrast
  @Environment(\.accessibilityReduceMotion) private var reduceMotion

  private var increasedContrast: Bool { Theme.contrast(systemContrast) == .increased }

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
              Text(verbatim: project.name)
                .font(.system(size: 19, weight: .semibold))
                .foregroundStyle(DesignTokens.Text.primary.color)
                .accessibilityAddTraits(.isHeader)
              Text(verbatim: WorkspaceDirectory.display(project.root))
                .font(.system(size: 12))
                .foregroundStyle(DesignTokens.Text.secondary.color)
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
            .font(.system(size: 21, weight: .semibold))
            .foregroundStyle(DesignTokens.Text.primary.color)
            .lineLimit(1)
            .truncationMode(.middle)
            .accessibilityAddTraits(.isHeader)
            .help(WorkspaceDirectory.display(project.root))
            .padding(.top, 10)
          Text(verbatim: WorkspaceDirectory.display(project.root))
            .font(.system(size: 12))
            .foregroundStyle(DesignTokens.Text.secondary.color)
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
          Text(title)
            .font(.system(size: 11.5, weight: .semibold))
            .fixedSize()
            .foregroundStyle(DesignTokens.Text.secondary.color)
            .accessibilityAddTraits(.isHeader)
          Rectangle().fill(DesignTokens.Stroke.subtle.color).frame(height: 0.5)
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
                  .foregroundStyle(DesignTokens.Text.primary.color)
                HStack(spacing: 4) {
                  Text(status).layoutPriority(1)
                    .foregroundStyle(
                      row.activityTarget().subcall != nil
                        ? DesignTokens.Semantic.waiting.color
                        : row.status.running
                          ? DesignTokens.Semantic.running.color
                          : row.status.ready || row.status.hollow
                            ? DesignTokens.Text.secondary.color : row.status.tone.color)
                  if let directory = row.directoryLabel {
                    Text(verbatim: "· \(directory)").truncationMode(.middle)
                  }
                }
                .font(.system(size: 11))
                .foregroundStyle(DesignTokens.Text.secondary.color)
              }
              Spacer(minLength: 0)
              Text(WorkspacePresentation.localTime(row.lastActive))
                .font(.system(size: 11).monospacedDigit())
                .foregroundStyle(DesignTokens.Text.tertiary.color)
                .fixedSize()
              Image(systemName: "chevron.right").font(.system(size: 10, weight: .medium))
                .foregroundStyle(DesignTokens.Text.tertiary.color).accessibilityHidden(true)
            }
            .lineLimit(1)
            .padding(.horizontal, 8).frame(height: 44)
            .contentShape(Rectangle())
          }
          .buttonStyle(SidebarRowStyle(radius: DesignTokens.Radius.row, pressScale: 0.992))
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
    let primary = action == .newTerminal
    let shape = RoundedRectangle(cornerRadius: DesignTokens.Radius.row, style: .continuous)
    let keycap = RoundedRectangle(cornerRadius: DesignTokens.Radius.chip, style: .continuous)
    let tint = id.map(SidebarAppearance.folderColor) ?? DesignTokens.Semantic.accent.color
    return Button {
      start(id, action)
    } label: {
      HStack(spacing: 9) {
        Group {
          if primary {
            ShellActionIcon(size: 13)
          } else {
            Image(systemName: symbol).font(.system(size: 13.5, weight: .medium))
          }
        }
        .frame(width: 18)
        .foregroundStyle(primary ? tint : DesignTokens.Text.secondary.color)
        .accessibilityHidden(true)
        Text(title)
          .fontWeight(.medium)
          .foregroundStyle(DesignTokens.Text.primary.color)
          .fixedSize()
        Spacer(minLength: 3)
        ViewThatFits(in: .horizontal) {
          Text(shortcut)
            .font(.system(size: 11, weight: .medium, design: .rounded))
            .tracking(0.5)
            .foregroundStyle(DesignTokens.Text.secondary.color)
            .padding(.horizontal, 6).padding(.vertical, 2.5)
            .background(DesignTokens.Surface.field.color, in: keycap)
            .overlay(keycap.strokeBorder(DesignTokens.Stroke.hairline.color, lineWidth: 0.5))
            .fixedSize()
          Color.clear.frame(width: 0, height: 0)
        }
        .accessibilityHidden(true)
      }
      .font(.system(size: 13))
      .padding(.horizontal, 12)
      .frame(height: 45)
      .background(
        primary
          ? DesignTokens.Semantic.accent.color.opacity(0.12) : DesignTokens.Surface.card.color,
        in: shape
      )
      .overlay(
        shape.strokeBorder(
          primary
            ? DesignTokens.Semantic.accent.color.opacity(increasedContrast ? 0.6 : 0.28)
            : DesignTokens.Stroke.hairline.color,
          lineWidth: increasedContrast ? 1 : 0.5)
      )
      .contentShape(Rectangle())
    }
    .buttonStyle(SidebarRowStyle(radius: DesignTokens.Radius.row, pressScale: 0.992))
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
    let toolsShape = RoundedRectangle(
      cornerRadius: DesignTokens.Radius.settingsCard, style: .continuous)
    return VStack(spacing: 0) {
      Image("AnyOneMark", bundle: .module)
        .resizable().frame(width: 56, height: 56)
        .accessibilityHidden(true)
      Text("anyOne")
        .font(.system(size: 20, weight: .semibold, design: .rounded))
        .foregroundStyle(DesignTokens.Text.primary.color)
        .padding(.top, 8)
        .accessibilityAddTraits(.isHeader)
      Text("Any Agent, One Window.")
        .font(.system(size: 12))
        .foregroundStyle(DesignTokens.Text.secondary.color)
        .padding(.top, 3)
      if canAdd {
        VStack(spacing: 7) {
          launchButton(nil, .newTerminal, "打开终端…", "terminal", "⌘T")
          launchButton(nil, .choosePreset, "选择 Agent…", "rectangle.stack.badge.plus", "⇧⌘N")
          launchButton(nil, .addProject, "添加项目…", "folder.badge.plus", "⇧⌘O")
        }
        .frame(maxWidth: 298)
        .padding(.top, 20)
      }
      Button {
        withAnimation(MotionTokens.animation(.disclosure, reduceMotion: reduceMotion)) {
          showsTools.toggle()
        }
      } label: {
        HStack(spacing: 5) {
          Image(systemName: "chevron.right")
            .font(.system(size: 10, weight: .semibold))
            .rotationEffect(.degrees(showsTools ? 90 : 0))
            .animation(
              MotionTokens.animation(.disclosure, reduceMotion: reduceMotion), value: showsTools)
          Text("本机工具")
        }
        .font(.system(size: 12, weight: .medium))
        .foregroundStyle(DesignTokens.Text.secondary.color)
        .padding(.horizontal, 10)
        .frame(height: 28)
        .contentShape(Rectangle())
      }
      .buttonStyle(SidebarRowStyle(radius: DesignTokens.Radius.compact, pressScale: 0.99))
      .accessibilityValue(showsTools ? "已展开" : "已收起")
      .help(state.phase.text)
      .padding(.top, 12)
      if showsTools {
        VStack(spacing: 0) {
          let rows = state.rows
          ForEach(WelcomeState.kinds.indices, id: \.self) { index in
            if index > 0 {
              Rectangle()
                .fill(DesignTokens.Stroke.subtle.color)
                .frame(height: 0.5)
                .accessibilityHidden(true)
            }
            tool(WelcomeState.kinds[index], summary: rows[index])
          }
          Text(state.phase.text)
            .font(.system(size: 11))
            .foregroundStyle(DesignTokens.Text.tertiary.color)
            .padding(.vertical, 6)
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 4)
        .background(DesignTokens.Surface.card.color, in: toolsShape)
        .overlay(
          toolsShape.strokeBorder(
            DesignTokens.Stroke.hairline.color, lineWidth: increasedContrast ? 1 : 0.5)
        )
        .padding(.top, 6)
        .clipped()
        .transition(.opacity)
      }
    }
    .frame(maxWidth: 474)
    .padding(.horizontal, 22)
    .padding(.vertical, 12)
  }

  private func tool(_ kind: String, summary: String) -> some View {
    let cli = state.detection?.agents.first { $0.kind == kind }
    return HStack(spacing: 9) {
      AgentIcon(agent: kind, size: 20).accessibilityHidden(true)
      Text(AgentAppearance.name(kind))
        .font(.system(size: 12, weight: .semibold))
        .foregroundStyle(DesignTokens.Text.primary.color)
        .fixedSize()
      Spacer(minLength: 2)
      if let cli {
        if let path = cli.path {
          Text(verbatim: path)
            .font(.system(size: 11, design: .monospaced))
            .foregroundStyle(DesignTokens.Text.secondary.color)
            .lineLimit(1)
            .truncationMode(.middle)
          if kind == "codex" {
            Text(cli.nodeOK ? "Node" : "未找到 Node")
              .font(.system(size: 10, weight: .medium))
              .foregroundStyle(DesignTokens.Text.secondary.color)
              .padding(.horizontal, 5)
              .padding(.vertical, 2)
              .background(
                DesignTokens.Fill.chip.color,
                in: RoundedRectangle(cornerRadius: DesignTokens.Radius.micro, style: .continuous)
              )
              .fixedSize()
          }
        } else {
          Text("未找到").font(.system(size: 11)).foregroundStyle(DesignTokens.Text.tertiary.color)
        }
        if !cli.found {
          Image(systemName: "minus.circle").foregroundStyle(DesignTokens.Text.tertiary.color)
        } else if kind == "codex" && !cli.nodeOK {
          Image(systemName: "exclamationmark.circle")
            .foregroundStyle(DesignTokens.Semantic.waiting.color)
        } else {
          Image(systemName: "checkmark.circle.fill")
            .foregroundStyle(DesignTokens.Semantic.success.color)
        }
      } else {
        Text(summary).font(.system(size: 11)).foregroundStyle(DesignTokens.Text.secondary.color)
      }
    }
    .frame(height: 34)
    .help(summary)
    .accessibilityElement(children: .ignore)
    .accessibilityLabel("\(AgentAppearance.name(kind))，\(summary)")
  }
}
