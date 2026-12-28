import CAnyoneCore
import SwiftUI

struct WorkspaceSubcallTimeline: Sendable, Equatable {
  enum Status: Sendable {
    case waiting, reading, complete, incomplete, unavailable, conflict, replaced

    var label: String {
      switch self {
      case .waiting: "正在确认本轮记录…"
      case .reading: "本轮进展"
      case .complete: "本轮已结束"
      case .incomplete: "本轮记录不完整"
      case .unavailable: "未找到可核实的本轮记录"
      case .conflict: "无法唯一确认这次调用"
      case .replaced: "记录已更换或不可读"
      }
    }
  }

  enum Kind: Sendable {
    case task, message, command, reply, files, tool

    var label: String {
      switch self {
      case .task: "本轮任务"
      case .message: "进展"
      case .command: "执行命令"
      case .reply: "最终回复"
      case .files: "文件操作"
      case .tool: "工具调用"
      }
    }

    var symbol: String {
      switch self {
      case .task: "text.bubble"
      case .message: "ellipsis.bubble"
      case .command: "terminal"
      case .reply: "checkmark.circle.fill"
      case .files: "doc.on.doc"
      case .tool: "wrench"
      }
    }
  }

  struct Entry: Identifiable, Sendable, Equatable {
    let id: UInt64
    let kind: Kind
    let text: String
    var exitCode: Int32?
    var succeeded: Bool?

    var preview: String {
      let prefix = text.prefix(96)
      return prefix.endIndex == text.endIndex ? text : String(prefix) + "…"
    }

    var result: String? {
      if let exitCode { return exitCode == 0 ? "成功" : "退出码 \(exitCode)" }
      return succeeded.map { $0 ? "成功" : "未完成" }
    }
  }

  let id: UInt64
  let subscription: UInt64
  let status: Status
  var model: String?
  var effort: String?
  var tokens: UInt64?
  var omitted: UInt64 = 0
  var items: [Entry] = []
}

extension WorkspaceSubcallTimeline {
  init?(_ value: AnyoneSubcallTimeline) {
    let status: Status
    switch value.status {
    case AnyoneTimelineWaiting.rawValue: status = .waiting
    case AnyoneTimelineReading.rawValue: status = .reading
    case AnyoneTimelineComplete.rawValue: status = .complete
    case AnyoneTimelineIncomplete.rawValue: status = .incomplete
    case AnyoneTimelineUnavailable.rawValue: status = .unavailable
    case AnyoneTimelineConflict.rawValue: status = .conflict
    case AnyoneTimelineReplaced.rawValue: status = .replaced
    default: return nil
    }
    var entries: [Entry] = []
    guard value.item_count == 0 || value.items != nil else { return nil }
    for row in UnsafeBufferPointer(start: value.items, count: value.item_count) {
      let kind: Kind
      switch row.kind {
      case AnyoneTimelineTask.rawValue: kind = .task
      case AnyoneTimelineMessage.rawValue: kind = .message
      case AnyoneTimelineReply.rawValue: kind = .reply
      case AnyoneTimelineCommand.rawValue: kind = .command
      case AnyoneTimelineFiles.rawValue: kind = .files
      case AnyoneTimelineTool.rawValue: kind = .tool
      default: continue
      }
      guard let text = copy(row.text) else { continue }
      entries.append(
        Entry(
          id: row.sequence, kind: kind, text: text,
          exitCode: row.has_exit_code ? row.exit_code : nil,
          succeeded: row.has_result ? row.succeeded : nil))
    }
    self.init(
      id: value.id, subscription: value.subscription, status: status, model: copy(value.model),
      effort: copy(value.effort), tokens: value.has_tokens ? value.tokens : nil,
      omitted: value.omitted, items: entries)
  }
}

struct SubcallTimelineView: View {
  let timeline: WorkspaceSubcallTimeline
  let hasLog: Bool
  let processRunning: Bool

  var statusText: String {
    if timeline.status == .complete && processRunning { return "本轮已结束，进程仍在运行" }
    return timeline.status.label
  }

  var body: some View {
    ScrollView {
      LazyVStack(alignment: .leading, spacing: 0) {
        HStack {
          Text(statusText).fixedSize(horizontal: false, vertical: true)
          Spacer()
          if let tokens = timeline.tokens {
            Text("\(tokens.formatted()) tokens").monospacedDigit()
              .help("本轮输入和输出合计，包含命中缓存的输入。")
          }
        }
        .font(.system(size: 11, weight: .medium))
        .foregroundStyle(DesignTokens.Text.secondary.color)
        .padding(.bottom, 12)

        if timeline.items.isEmpty, timeline.status != .waiting {
          Text(hasLog ? "可切到「日志」查看调用输出。" : "这次调用也没有可查看的日志文件。")
            .foregroundStyle(DesignTokens.Text.secondary.color)
        }
        if timeline.omitted > 0 {
          Text("已省略 \(timeline.omitted) 条记录")
            .foregroundStyle(DesignTokens.Text.tertiary.color)
            .padding(.bottom, 10)
        }
        ForEach(timeline.items) { item in
          TimelineRow(item: item)
        }
      }
      .font(.system(size: 12))
      .padding(14)
    }
    .id(timeline.subscription)
    .accessibilityLabel("本轮时间线")
  }
}

private struct TimelineRow: View {
  let item: WorkspaceSubcallTimeline.Entry
  @State private var expanded = false
  @Environment(\.accessibilityReduceMotion) private var reduceMotion

  var body: some View {
    let reply = item.kind == .reply
    let preview = item.kind == .task || item.kind == .message
    VStack(alignment: .leading, spacing: 6) {
      Button {
        withAnimation(MotionTokens.animation(.disclosure, reduceMotion: reduceMotion)) {
          expanded.toggle()
        }
      } label: {
        HStack(spacing: 8) {
          Image(systemName: item.kind.symbol)
            .font(.system(size: 11.5, weight: .medium))
            .frame(width: 16)
            .foregroundStyle(
              reply ? DesignTokens.Semantic.success.color : DesignTokens.Text.secondary.color
            )
            .accessibilityHidden(true)
          Text(item.kind.label)
            .fontWeight(.semibold)
            .foregroundStyle(
              reply ? DesignTokens.Semantic.success.color : DesignTokens.Text.primary.color)
          Spacer()
          if let result = item.result {
            Text(result)
              .font(.system(size: 11, weight: .medium))
              .foregroundStyle(
                item.succeeded == false
                  ? DesignTokens.Semantic.waiting.color : DesignTokens.Text.secondary.color)
          }
          Image(systemName: "chevron.right")
            .font(.system(size: 9.5, weight: .semibold))
            .foregroundStyle(DesignTokens.Text.tertiary.color)
            .rotationEffect(.degrees(expanded ? 90 : 0))
            .animation(
              MotionTokens.animation(.disclosure, reduceMotion: reduceMotion), value: expanded
            )
            .accessibilityHidden(true)
        }
        .padding(.horizontal, 6)
        .padding(.vertical, 4)
        .contentShape(Rectangle())
      }
      .buttonStyle(SidebarRowStyle(radius: DesignTokens.Radius.compact, pressScale: 0.992))
      .accessibilityValue(expanded ? "已展开" : "已收起")
      .help(expanded ? "收起" : "展开查看完整记录")
      if preview || expanded {
        Text(verbatim: expanded ? item.text : item.preview)
          .font(.system(size: 12, design: item.kind == .command ? .monospaced : .default))
          .lineLimit(expanded ? nil : 2)
          .fixedSize(horizontal: false, vertical: true)
          .textSelection(.enabled)
          .foregroundStyle(
            expanded ? DesignTokens.Text.primary.color : DesignTokens.Text.secondary.color
          )
          .padding(.leading, 30)
          .padding(.trailing, 6)
          .clipped()
          .transition(.opacity)
      }
    }
    .padding(.vertical, 8)
    .overlay(alignment: .top) {
      Rectangle()
        .fill(DesignTokens.Stroke.subtle.color)
        .frame(height: 0.5)
        .accessibilityHidden(true)
    }
  }
}
