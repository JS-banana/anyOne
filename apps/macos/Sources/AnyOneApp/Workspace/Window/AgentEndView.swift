import SwiftUI

struct AgentEnd: Equatable {
  enum Action { case resume, terminal, archive }

  let run: WorkspaceSnapshot.FinishedRun
  let agent: String
  let title: String
  let reason: String
  let duration: String
  let model: String?
  let showsPage: Bool
  let recovery: WorkspaceRecoveryPlan
  let close: WorkspacePresentation.CloseAction

  init?(
    _ session: WorkspaceSnapshot.Session, calls: [WorkspaceSnapshot.Subcall],
    recovery: WorkspaceRecoveryPlan = .checking
  ) {
    guard session.agentKind != "shell", let run = session.finishedRun,
      WorkspacePresentation.isExited(session),
      let close = WorkspacePresentation.closeAction(for: session, calls: calls)
    else { return nil }
    self.run = run
    self.close = close
    agent = session.agentKind
    title = WorkspacePresentation.title(session)
    model = session.activeModel
    self.recovery = session.adopted ? .choosePreset : recovery
    showsPage = session.exitScreenEmpty && !session.remainingProcesses
    if let signal = session.exitSignal {
      reason = "信号 \(signal)"
    } else if let code = session.exitCode {
      reason = code == 0 ? "正常退出（退出码 0）" : "退出码 \(code)"
    } else {
      reason = "退出码未知"
    }
    let started = Date(timeIntervalSince1970: Double(run.startedUS) / 1_000_000)
    let seconds = max(0, Int(session.lastActiveAt.timeIntervalSince(started).rounded()))
    switch seconds {
    case 0: duration = "运行不足 1 秒"
    case 1..<60: duration = "运行 \(seconds) 秒"
    case 60..<3600: duration = "运行 \(seconds / 60) 分钟"
    default: duration = "运行 \(seconds / 3600) 小时 \(seconds / 60 % 60) 分钟"
    }
  }

  var heading: String { "\(AgentAppearance.name(agent)) 已结束" }
  var details: String { [reason, duration, model].compactMap { $0 }.joined(separator: " · ") }
  var canResume: Bool { close == .archive && recovery != .checking }
}

struct AgentEndView: View {
  let end: AgentEnd
  let perform: (AgentEnd.Action) -> Void

  var body: some View {
    if end.showsPage {
      GeometryReader { geometry in
        let compact = geometry.size.width < 480 || geometry.size.height < 440
        card(compact: compact)
          .padding(.horizontal, compact ? 12 : 26)
          .frame(width: geometry.size.width, height: geometry.size.height)
          .background(WorkspaceBackdrop(area: .welcome))
      }
    } else {
      summary
    }
  }

  private func card(compact: Bool) -> some View {
    VStack(spacing: compact ? 8 : 12) {
      AgentIcon(agent: end.agent, size: compact ? 44 : 64)
        .accessibilityHidden(true)
      Text(end.heading)
        .font(.system(size: 14, weight: .medium))
        .foregroundStyle(.secondary)
      Text(end.title)
        .font(.system(size: compact ? 19 : 24, weight: .semibold))
        .multilineTextAlignment(.center)
        .lineLimit(2)
        .truncationMode(.middle)
        .help(end.title)
        .accessibilityAddTraits(.isHeader)
      Text(end.details)
        .font(.system(size: compact ? 12 : 13))
        .foregroundStyle(.secondary)
        .multilineTextAlignment(.center)
        .lineLimit(2)
        .truncationMode(.middle)
        .help(end.details)
      VStack(spacing: 10) {
        resumeButton(inBanner: false)
        Button {
          perform(.terminal)
        } label: {
          Label("在此目录打开终端", systemImage: "terminal").frame(maxWidth: .infinity)
        }
        .buttonStyle(.bordered)
        archive
      }
      .controlSize(.large)
      .frame(maxWidth: 300)
      .padding(.top, compact ? 4 : 12)
      if end.close != .archive { childHint }
    }
    .padding(compact ? 16 : 32)
    .frame(maxWidth: 490)
    .background(.primary.opacity(0.055), in: RoundedRectangle(cornerRadius: 16))
    .overlay(RoundedRectangle(cornerRadius: 16).strokeBorder(.primary.opacity(0.12)))
  }

  private var summary: some View {
    VStack(alignment: .leading, spacing: 6) {
      HStack(spacing: 7) {
        AgentIcon(agent: end.agent, size: 17).accessibilityHidden(true)
        Text(end.heading).fontWeight(.semibold).fixedSize()
        Text(end.title).truncationMode(.middle)
      }
      .lineLimit(1)
      .help(end.title)
      Text(end.details)
        .font(.system(size: 11)).foregroundStyle(.secondary)
        .lineLimit(1).truncationMode(.middle).help(end.details)
      HStack(spacing: 8) {
        resumeButton(inBanner: true)
        Button {
          perform(.terminal)
        } label: {
          ViewThatFits(in: .horizontal) {
            Text("在此目录打开终端").fixedSize()
            Text("打开终端").fixedSize()
          }
        }
        .help("在此目录打开终端")
        .accessibilityLabel("在此目录打开终端")
        archive
      }
      .controlSize(.small)
      if end.close != .archive { childHint }
    }
    .font(.system(size: 12))
    .padding(.horizontal, 12)
    .padding(.vertical, 8)
    .frame(maxWidth: .infinity, alignment: .leading)
    .background(Theme.banner.color)
  }

  private func resumeButton(inBanner: Bool) -> some View {
    Button {
      perform(.resume)
    } label: {
      HStack(spacing: 6) {
        Text(end.recovery.action).fontWeight(.semibold)
        if !inBanner { Image(systemName: "return").accessibilityHidden(true) }
      }
      .font(.system(size: inBanner ? 11 : 14))
      .foregroundStyle(.white)
      .padding(.horizontal, 10)
      .frame(maxWidth: inBanner ? nil : .infinity)
      .frame(height: inBanner ? 23 : 36)
      .background(Color.blue.gradient, in: RoundedRectangle(cornerRadius: inBanner ? 5 : 8))
      .contentShape(Rectangle())
    }
    .buttonStyle(SidebarRowStyle(radius: inBanner ? 5 : 8))
    .focusable(interactions: .activate)
    .disabled(!end.canResume)
    .opacity(end.canResume ? 1 : 0.5)
    .help(resumeHint)
  }

  private var resumeHint: String {
    end.close == .archive ? end.recovery.detail : "后台任务结束后可继续对话"
  }

  private var childHint: some View {
    Text("后台任务仍在运行，结束后可继续对话。")
      .font(.system(size: 11)).foregroundStyle(.secondary)
  }

  private var archive: some View {
    Button {
      perform(.archive)
    } label: {
      HStack(spacing: 6) {
        Text(end.close.title)
        Text("⌘W").font(.system(size: 11)).foregroundStyle(.secondary)
      }
      .lineLimit(1)
    }
    .buttonStyle(.plain)
    .foregroundStyle(.secondary)
    .padding(.vertical, 4)
    .help(end.close == .archive ? "移入历史后，按 ⌘Y 可重新打开" : "关闭前会确认对后台任务的影响")
  }
}
