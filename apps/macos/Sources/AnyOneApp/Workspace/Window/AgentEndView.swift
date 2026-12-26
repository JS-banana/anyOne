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
  @Environment(\.colorSchemeContrast) private var systemContrast

  private var increasedContrast: Bool { Theme.contrast(systemContrast) == .increased }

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
    let cardShape = RoundedRectangle(cornerRadius: DesignTokens.Radius.card, style: .continuous)
    let secondaryShape = RoundedRectangle(cornerRadius: DesignTokens.Radius.row, style: .continuous)
    return VStack(spacing: compact ? 8 : 11) {
      AgentIcon(agent: end.agent, size: compact ? 42 : 56)
        .accessibilityHidden(true)
      Text(end.heading)
        .font(.system(size: 13, weight: .medium))
        .foregroundStyle(DesignTokens.Text.secondary.color)
      Text(end.title)
        .font(.system(size: compact ? 18 : 22, weight: .semibold))
        .foregroundStyle(DesignTokens.Text.primary.color)
        .multilineTextAlignment(.center)
        .lineLimit(2)
        .truncationMode(.middle)
        .help(end.title)
        .accessibilityAddTraits(.isHeader)
      Text(end.details)
        .font(.system(size: compact ? 11.5 : 12.5))
        .foregroundStyle(DesignTokens.Text.secondary.color)
        .multilineTextAlignment(.center)
        .lineLimit(2)
        .truncationMode(.middle)
        .help(end.details)
      VStack(spacing: 8) {
        resumeButton(inBanner: false)
        Button {
          perform(.terminal)
        } label: {
          HStack(spacing: 7) {
            ShellActionIcon(size: 12.5)
              .foregroundStyle(DesignTokens.Text.secondary.color)
            Text("在此目录打开终端")
              .font(.system(size: 13, weight: .medium))
              .foregroundStyle(DesignTokens.Text.primary.color)
          }
          .frame(maxWidth: .infinity)
          .frame(height: 36)
          .background(DesignTokens.Surface.card.color, in: secondaryShape)
          .overlay(
            secondaryShape.strokeBorder(
              DesignTokens.Stroke.hairline.color, lineWidth: increasedContrast ? 1 : 0.5)
          )
          .contentShape(Rectangle())
        }
        .buttonStyle(SidebarRowStyle(radius: DesignTokens.Radius.row, pressScale: 0.992))
        archive
      }
      .frame(maxWidth: 296)
      .padding(.top, compact ? 6 : 12)
      if end.close != .archive { childHint }
    }
    .padding(compact ? 18 : 26)
    .frame(maxWidth: 468)
    .background(DesignTokens.Surface.elevated.color, in: cardShape)
    .overlay(
      cardShape.strokeBorder(
        DesignTokens.Stroke.hairline.color, lineWidth: increasedContrast ? 1 : 0.5))
  }

  private var summary: some View {
    VStack(alignment: .leading, spacing: 6) {
      HStack(spacing: 7) {
        AgentIcon(agent: end.agent, size: 17).accessibilityHidden(true)
        Text(end.heading)
          .fontWeight(.semibold)
          .foregroundStyle(DesignTokens.Text.primary.color)
          .fixedSize()
        Text(end.title)
          .foregroundStyle(DesignTokens.Text.secondary.color)
          .truncationMode(.middle)
      }
      .lineLimit(1)
      .help(end.title)
      Text(end.details)
        .font(.system(size: 11))
        .foregroundStyle(DesignTokens.Text.secondary.color)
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
          .font(.system(size: 11.5, weight: .medium))
          .foregroundStyle(DesignTokens.Text.primary.color)
          .padding(.horizontal, 9)
          .frame(height: 24)
          .background(
            DesignTokens.Surface.card.color,
            in: RoundedRectangle(cornerRadius: DesignTokens.Radius.compact, style: .continuous)
          )
          .overlay(
            RoundedRectangle(cornerRadius: DesignTokens.Radius.compact, style: .continuous)
              .strokeBorder(DesignTokens.Stroke.hairline.color, lineWidth: 0.5))
        }
        .buttonStyle(SidebarRowStyle(radius: DesignTokens.Radius.compact, pressScale: 0.99))
        .help("在此目录打开终端")
        .accessibilityLabel("在此目录打开终端")
        archive
      }
      if end.close != .archive { childHint }
    }
    .font(.system(size: 12))
    .padding(.horizontal, 12)
    .padding(.vertical, 8)
    .frame(maxWidth: .infinity, alignment: .leading)
    .background(DesignTokens.Surface.banner.color)
    .overlay(alignment: .bottom) {
      Rectangle()
        .fill(DesignTokens.Stroke.hairline.color)
        .frame(height: 0.5)
        .accessibilityHidden(true)
    }
  }

  private func resumeButton(inBanner: Bool) -> some View {
    let radius = inBanner ? DesignTokens.Radius.compact : DesignTokens.Radius.row
    return Button {
      perform(.resume)
    } label: {
      HStack(spacing: 6) {
        Text(end.recovery.action).fontWeight(.semibold)
        if !inBanner {
          Image(systemName: "return")
            .font(.system(size: 11, weight: .semibold))
            .accessibilityHidden(true)
        }
      }
      .font(.system(size: inBanner ? 11.5 : 13.5))
      .padding(.horizontal, inBanner ? 10 : 14)
      .frame(maxWidth: inBanner ? nil : .infinity)
      .frame(height: inBanner ? 24 : 36)
      .contentShape(Rectangle())
    }
    .buttonStyle(ProminentActionStyle(radius: radius))
    .focusable(interactions: .activate)
    .disabled(!end.canResume)
    .help(resumeHint)
  }

  private var resumeHint: String {
    end.close == .archive ? end.recovery.detail : "后台任务结束后可继续对话"
  }

  private var childHint: some View {
    Text("后台任务仍在运行，结束后可继续对话。")
      .font(.system(size: 11))
      .foregroundStyle(DesignTokens.Text.secondary.color)
  }

  private var archive: some View {
    let keycap = RoundedRectangle(cornerRadius: DesignTokens.Radius.micro, style: .continuous)
    return Button {
      perform(.archive)
    } label: {
      HStack(spacing: 6) {
        Text(end.close.title)
          .font(.system(size: 12, weight: .medium))
          .foregroundStyle(DesignTokens.Text.secondary.color)
        Text("⌘W")
          .font(.system(size: 10.5, weight: .medium, design: .rounded))
          .foregroundStyle(DesignTokens.Text.tertiary.color)
          .padding(.horizontal, 5)
          .padding(.vertical, 1.5)
          .background(DesignTokens.Fill.chip.color, in: keycap)
      }
      .padding(.horizontal, 8)
      .frame(height: 26)
      .lineLimit(1)
      .contentShape(Rectangle())
    }
    .buttonStyle(SidebarRowStyle(radius: DesignTokens.Radius.compact, pressScale: 0.99))
    .help(end.close == .archive ? "移入历史后，按 ⌘Y 可重新打开" : "关闭前会确认对后台任务的影响")
  }
}
