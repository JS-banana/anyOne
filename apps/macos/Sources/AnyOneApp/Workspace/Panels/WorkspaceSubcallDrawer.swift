import AppKit
import SwiftUI

@MainActor
final class WorkspaceSubcallDrawer: ThemePane {
  static let minimumWidth: CGFloat = 360

  struct Source: Equatable {
    let run: WorkspaceSidebarContent.Run
    let title: String

    init?(_ id: UUID, in snapshot: WorkspaceSnapshot) {
      guard let parent = snapshot.sessions.first(where: { $0.id == id }),
        WorkspacePresentation.canVisitActivity(parent)
      else { return nil }
      run = .init(parent)
      let project = snapshot.projects.first { $0.id == parent.projectID }
      title = [project?.name, WorkspacePresentation.title(parent)].compactMap { $0 }
        .joined(separator: " › ")
    }
  }

  private(set) var call: WorkspaceSnapshot.Subcall
  var submittedWarning: UInt64?
  var showsWarning: Bool {
    guard call.pendingWarning != 0, window != nil, !warning.isHiddenOrHasHiddenAncestor,
      WorkspacePresentation.subcallWarning(call) != .log || call.warningKeyword != nil,
      layer?.animation(forKey: "subcall.arrival") == nil
    else { return false }
    layoutSubtreeIfNeeded()
    return !warning.visibleRect.isEmpty && warning.visibleRect.contains(warning.bounds)
  }
  private var buffer: WorkspaceSubcallLogBuffer
  private(set) var streams: [WorkspaceSubcallStream] = []
  private var followFailed = false
  var stream: WorkspaceSubcallStream? { buffer.stream }
  var onClose: (() -> Void)?
  var onStream: ((WorkspaceSubcallStream?) -> Void)?
  var onTimeline: (() -> Void)?
  var onNewSession: ((NSButton) -> Void)?
  var onLocateParent: (() -> Void)?
  private(set) var timeline: WorkspaceSubcallTimeline?
  private var timelineView: NSHostingView<SubcallTimelineView>?

  private let heading = NSTextField(labelWithString: "")
  private let process = NSTextField(labelWithString: "")
  var source: Source? {
    didSet { if source != oldValue { updateHeading() } }
  }
  private let cwd = NSTextField(labelWithString: "")
  private let status = NSTextField(labelWithString: "")
  private var parentLabel: String?
  private let warning = NSTextField(wrappingLabelWithString: "")
  private let followNotice = NSTextField(labelWithString: "")
  private let streamPicker = NSSegmentedControl()
  private let pagePicker = NSSegmentedControl(
    labels: ["时间线", "日志"], trackingMode: .selectOne, target: nil, action: nil)
  private let newSession = NSButton(title: "在此目录新建会话", target: nil, action: nil)
  private let closeButton = HoverIconButton(
    symbol: "xmark", accessibilityDescription: "关闭调用详情", pointSize: 12, weight: .semibold)
  private let scrollView = NSScrollView()
  private let logView = NSTextView(usingTextLayoutManager: false)
  private let placeholder = NSTextField(labelWithString: "")
  private let logFont = NSFont.monospacedSystemFont(ofSize: 11, weight: .regular)

  init(
    call: WorkspaceSnapshot.Subcall, now: Date, source: Source? = nil,
    parentLabel: String? = nil
  ) {
    self.source = source
    self.call = call
    buffer = WorkspaceSubcallLogBuffer(id: call.id)
    // The terminal pane assigns the final frame in layout(). AppKit can lay
    // out the drawer's stacks before then, so start with room for the insets.
    super.init(
      DesignTokens.Surface.elevated,
      frame: NSRect(x: 0, y: 0, width: Self.minimumWidth, height: 180)
    )
    setAccessibilityRole(.group)
    setAccessibilityLabel("子调用详情")

    heading.font = .systemFont(ofSize: 14, weight: .semibold)
    heading.lineBreakMode = .byTruncatingMiddle
    heading.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
    process.lineBreakMode = .byTruncatingMiddle
    process.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
    status.lineBreakMode = .byTruncatingTail
    status.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
    cwd.lineBreakMode = .byTruncatingMiddle
    cwd.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
    closeButton.widthAnchor.constraint(equalToConstant: 24).isActive = true
    closeButton.heightAnchor.constraint(equalToConstant: 24).isActive = true
    closeButton.toolTip = "关闭调用详情（Esc）"
    closeButton.target = self
    closeButton.action = #selector(close)

    for label in [process, cwd, status, warning, followNotice, placeholder] {
      label.font = .systemFont(ofSize: 11)
      label.textColor = .secondaryLabelColor
    }
    warning.maximumNumberOfLines = 3
    warning.lineBreakMode = .byTruncatingTail
    followNotice.lineBreakMode = .byTruncatingTail
    followNotice.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
    followNotice.isHidden = true

    streamPicker.trackingMode = .selectOne
    streamPicker.segmentStyle = .rounded
    streamPicker.controlSize = .small
    streamPicker.target = self
    streamPicker.action = #selector(chooseStream)
    streamPicker.setAccessibilityLabel("日志流")

    pagePicker.controlSize = .regular
    pagePicker.segmentStyle = .rounded
    pagePicker.setAccessibilityLabel("调用详情")
    pagePicker.target = self
    pagePicker.action = #selector(choosePage)

    newSession.controlSize = .regular
    newSession.bezelStyle = .rounded
    newSession.target = self
    newSession.action = #selector(choosePreset)
    let toolbar = NSStackView()
    toolbar.addView(pagePicker, in: .leading)
    toolbar.addView(newSession, in: .trailing)
    toolbar.alignment = .centerY
    toolbar.setHuggingPriority(.required, for: .vertical)

    let icon = NSImageView()
    icon.image = AgentAppearance.menuImage(call.agentKind)
    icon.setAccessibilityElement(false)
    let header = NSStackView()
    header.addView(icon, in: .leading)
    header.addView(heading, in: .leading)
    header.addView(closeButton, in: .trailing)
    header.alignment = .centerY
    header.spacing = 7
    let details = NSStackView(views: [
      header, cwd, status, warning, toolbar, followNotice, streamPicker,
    ])
    if source != nil {
      let locate = NSButton(title: "定位父会话", target: self, action: #selector(locateParent))
      locate.controlSize = .small
      locate.toolTip = "切换到此子调用所属的终端"
      let context = NSStackView()
      context.addView(process, in: .leading)
      context.addView(locate, in: .trailing)
      context.alignment = .centerY
      context.setHuggingPriority(.required, for: .vertical)
      details.insertArrangedSubview(context, at: 1)
      context.widthAnchor.constraint(equalTo: header.widthAnchor).isActive = true
    }
    details.orientation = .vertical
    details.alignment = .leading
    details.spacing = 7
    details.edgeInsets = NSEdgeInsets(top: 11, left: 14, bottom: 10, right: 13)
    details.setHuggingPriority(.required, for: .vertical)
    header.setHuggingPriority(.required, for: .vertical)
    header.widthAnchor.constraint(equalTo: details.widthAnchor, constant: -27).isActive = true
    toolbar.widthAnchor.constraint(equalTo: header.widthAnchor).isActive = true
    cwd.widthAnchor.constraint(lessThanOrEqualTo: header.widthAnchor).isActive = true
    status.widthAnchor.constraint(lessThanOrEqualTo: header.widthAnchor).isActive = true
    warning.widthAnchor.constraint(lessThanOrEqualTo: header.widthAnchor).isActive = true
    followNotice.widthAnchor.constraint(lessThanOrEqualTo: header.widthAnchor).isActive = true

    logView.isEditable = false
    logView.isSelectable = true
    logView.isRichText = false
    logView.allowsUndo = false
    logView.font = logFont
    logView.textColor = .labelColor
    logView.drawsBackground = false
    logView.textContainerInset = NSSize(width: 9, height: 7)
    logView.isVerticallyResizable = true
    logView.isHorizontallyResizable = false
    logView.autoresizingMask = [.width]
    logView.textContainer?.widthTracksTextView = true
    logView.setAccessibilityLabel("子调用日志文本")
    scrollView.documentView = logView
    scrollView.hasVerticalScroller = true
    scrollView.drawsBackground = true
    refreshLogWell()
    placeholder.alignment = .center

    let separator = ThemePane(DesignTokens.Stroke.hairline)
    let edge = ThemePane(DesignTokens.Stroke.hairline)
    for view in [details, separator, scrollView, placeholder, edge] {
      view.translatesAutoresizingMaskIntoConstraints = false
      addSubview(view)
    }
    NSLayoutConstraint.activate([
      details.topAnchor.constraint(equalTo: topAnchor),
      details.leadingAnchor.constraint(equalTo: leadingAnchor),
      details.trailingAnchor.constraint(equalTo: trailingAnchor),
      separator.topAnchor.constraint(equalTo: details.bottomAnchor),
      separator.leadingAnchor.constraint(equalTo: leadingAnchor),
      separator.trailingAnchor.constraint(equalTo: trailingAnchor),
      separator.heightAnchor.constraint(equalToConstant: 0.5),
      scrollView.topAnchor.constraint(equalTo: separator.bottomAnchor),
      scrollView.bottomAnchor.constraint(equalTo: bottomAnchor),
      scrollView.leadingAnchor.constraint(equalTo: leadingAnchor),
      scrollView.trailingAnchor.constraint(equalTo: trailingAnchor),
      placeholder.centerXAnchor.constraint(equalTo: scrollView.centerXAnchor),
      placeholder.centerYAnchor.constraint(equalTo: scrollView.centerYAnchor),
      placeholder.widthAnchor.constraint(lessThanOrEqualTo: widthAnchor, constant: -28),
      edge.leadingAnchor.constraint(equalTo: leadingAnchor),
      edge.topAnchor.constraint(equalTo: topAnchor),
      edge.bottomAnchor.constraint(equalTo: bottomAnchor),
      edge.widthAnchor.constraint(equalToConstant: 0.5),
    ])
    update(call, now: now, parentLabel: parentLabel)
    select(nil)
  }

  required init?(coder: NSCoder) { nil }

  override func viewDidChangeEffectiveAppearance() {
    super.viewDidChangeEffectiveAppearance()
    refreshLogWell()
  }

  private func refreshLogWell() {
    effectiveAppearance.performAsCurrentDrawingAppearance {
      scrollView.backgroundColor = DesignTokens.Surface.canvas.native
    }
  }

  func update(_ call: WorkspaceSnapshot.Subcall, now: Date, parentLabel: String? = nil) {
    let changedProcessState = self.call.isRunning != call.isRunning
    self.call = call
    self.parentLabel = parentLabel
    // If attribution is revoked, clear the old payload without automatically
    // revealing raw output or allowing a queued reply to restore the old view.
    if !call.hasTimeline, let old = timeline {
      let conflict = WorkspaceSubcallTimeline(
        id: call.id, subscription: old.subscription, status: .conflict)
      timeline = conflict
      timelineView?.rootView = timelineContent(conflict)
    }
    pagePicker.isHidden = !call.hasTimeline && timeline == nil
    pagePicker.setLabel(call.agentKind == "agy" ? "本轮事件" : "时间线", forSegment: 0)
    pagePicker.toolTip = call.eventLog ? "已核对 agy 本轮输入和最终回复" : nil
    updateHeading()
    newSession.isEnabled = !call.cwd.isEmpty
    newSession.toolTip = call.cwd.isEmpty ? "无法确认工作目录" : "只沿用工作目录，不带入本次任务、回复或上下文"
    newSession.setAccessibilityHelp(newSession.toolTip)
    cwd.stringValue = call.cwd
    cwd.toolTip = call.cwd
    cwd.isHidden = call.cwd.isEmpty
    refreshTime(now)

    let available = WorkspaceSubcallStream.allCases.filter { $0.path(in: call)?.isEmpty == false }
    let changedStreams = available != streams
    if changedStreams {
      streams = available
      streamPicker.segmentCount = streams.count
      for (index, stream) in streams.enumerated() {
        streamPicker.setLabel(stream.label, forSegment: index)
      }
      streamPicker.selectedSegment = stream.flatMap { streams.firstIndex(of: $0) } ?? -1
    }
    if let timeline, changedStreams || changedProcessState {
      timelineView?.rootView = timelineContent(timeline)
    }
    streamPicker.isHidden = timeline != nil || streams.isEmpty
  }

  private func timelineContent(_ value: WorkspaceSubcallTimeline) -> SubcallTimelineView {
    SubcallTimelineView(timeline: value, hasLog: !streams.isEmpty, processRunning: call.isRunning)
  }

  private func updateHeading() {
    if let issue = WorkspacePresentation.subcallWarning(call) {
      // The short, allow-listed cause comes first even if the excerpt is
      // truncated. The agy event page must not expose arbitrary log text.
      let line = call.agentKind == "agy" && timeline != nil ? nil : call.warningLine
      let message = issue.message(line: line, keyword: call.warningKeyword)
      warning.stringValue = issue == .log || call.warningKeyword != nil ? "⚠ \(message)" : message
      warning.toolTip = message
      warning.textColor = call.pendingWarning == 0 ? Theme.neutral.native : issue.tone.native
      warning.isHidden = false
    } else {
      warning.isHidden = true
    }

    let name = WorkspacePresentation.subcallName(
      call, includeAgent: source == nil, observedModel: timeline?.model,
      observedEffort: timeline?.effort)
    let title = name.isEmpty ? "PID \(call.pid)" : "\(name) · PID \(call.pid)"
    if let source {
      heading.stringValue = "\(source.title) › \(call.agentKind)"
      process.stringValue = title
      process.toolTip = title
    } else {
      heading.stringValue = title
    }
    heading.toolTip = heading.stringValue
  }

  func refreshTime(_ now: Date) {
    let text =
      [
        WorkspacePresentation.subcallStatus(call),
        WorkspacePresentation.subcallDuration(call, now: now),
        WorkspacePresentation.subcallCPU(call), parentLabel,
      ].compactMap { $0 }.joined(separator: " · ")
    if status.stringValue != text {
      status.stringValue = text
      status.toolTip = text
    }
  }

  func select(_ stream: WorkspaceSubcallStream?) {
    timeline = nil
    timelineView?.removeFromSuperview()
    timelineView = nil
    pagePicker.isHidden = !call.hasTimeline
    pagePicker.selectedSegment = 1
    streamPicker.isHidden = streams.isEmpty
    scrollView.isHidden = false
    updateHeading()
    buffer.select(stream)
    followFailed = false
    followNotice.isHidden = true
    followNotice.stringValue = ""
    followNotice.toolTip = nil
    streamPicker.selectedSegment = stream.flatMap { streams.firstIndex(of: $0) } ?? -1
    logView.string = ""
    placeholder.stringValue = stream == nil ? "没有可查看的日志文件" : "正在读取日志…"
    placeholder.isHidden = false
  }

  func selectTimeline(subscription: UInt64) {
    guard call.hasTimeline else { return }
    select(nil)
    pagePicker.selectedSegment = 0
    placeholder.isHidden = true
    scrollView.isHidden = true
    streamPicker.isHidden = true
    let waiting = WorkspaceSubcallTimeline(
      id: call.id, subscription: subscription, status: .waiting)
    timeline = waiting
    updateHeading()
    let view = NSHostingView(
      rootView: timelineContent(waiting))
    view.sizingOptions = []
    view.translatesAutoresizingMaskIntoConstraints = false
    addSubview(view)
    NSLayoutConstraint.activate([
      view.leadingAnchor.constraint(equalTo: scrollView.leadingAnchor),
      view.trailingAnchor.constraint(equalTo: scrollView.trailingAnchor),
      view.topAnchor.constraint(equalTo: scrollView.topAnchor),
      view.bottomAnchor.constraint(equalTo: scrollView.bottomAnchor),
    ])
    timelineView = view
  }

  func receive(_ view: WorkspaceSubcallTimeline) {
    guard call.hasTimeline, view.id == call.id, view.subscription == timeline?.subscription else {
      return
    }
    timeline = view
    updateHeading()
    timelineView?.rootView = timelineContent(view)
  }

  override var acceptsFirstResponder: Bool { true }

  func focus() {
    if timeline != nil {
      if window?.makeFirstResponder(pagePicker) == false { window?.makeFirstResponder(self) }
    } else {
      window?.makeFirstResponder(stream == nil ? closeButton : logView)
    }
  }

  func followCompleted(_ result: Result<WorkspaceOutcome, WorkspaceError>) {
    if timeline != nil {
      if case .failure(let error) = result {
        followFailed = true
        timelineView?.isHidden = true
        placeholder.stringValue = error.message
        placeholder.isHidden = false
        pagePicker.selectedSegment = -1
      }
      return
    }
    switch result {
    case .success:
      buffer.begin()
      placeholder.stringValue = "暂无输出"
    case .failure(let error):
      followFailed = true
      placeholder.stringValue = error.message
    }
  }

  func receive(_ event: WorkspaceSubcallLog) {
    guard let edit = buffer.receive(event), let storage = logView.textStorage else { return }
    let clip = scrollView.contentView
    let origin = clip.bounds.origin
    let atBottom = clip.bounds.maxY >= logView.bounds.maxY - 2
    var scrollY = origin.y
    switch edit {
    case .stopped(let reason):
      let message =
        switch reason {
        case .fileReplaced: "已停止跟随：日志文件已被替换，这个路径现在是另一个文件"
        case .unknown: "已停止跟随"
        }
      followNotice.stringValue = message
      followNotice.toolTip = message
      followNotice.isHidden = false
      if storage.length == 0 { placeholder.stringValue = message }
      // The notice shrinks the viewport; scroll against its new bounds.
      layoutSubtreeIfNeeded()
    case .replace(let text):
      storage.setAttributedString(attributed(text))
      logView.setSelectedRange(NSRange(location: 0, length: 0))
    case .append(let text, let droppingUTF16):
      let anchor = !atBottom && droppingUTF16 > 0 ? topLine(at: origin.y) : nil
      let selection = logView.selectedRange()
      storage.beginEditing()
      storage.deleteCharacters(in: NSRange(location: 0, length: droppingUTF16))
      storage.append(attributed(text))
      storage.endEditing()
      if droppingUTF16 > 0 {
        let start = max(0, selection.location - droppingUTF16)
        let end = max(start, NSMaxRange(selection) - droppingUTF16)
        logView.setSelectedRange(NSRange(location: start, length: end - start))
      }
      if let anchor {
        scrollY = lineY(at: anchor.index - droppingUTF16).map { $0 + anchor.offset } ?? 0
      }
    }
    placeholder.isHidden = storage.length > 0
    if let container = logView.textContainer { logView.layoutManager?.ensureLayout(for: container) }
    var proposed = clip.bounds
    proposed.origin.y = atBottom ? logView.bounds.maxY : scrollY
    proposed.origin.x = origin.x
    clip.scroll(to: clip.constrainBoundsRect(proposed).origin)
    scrollView.reflectScrolledClipView(clip)
  }

  private func attributed(_ text: String) -> NSAttributedString {
    NSAttributedString(
      string: text, attributes: [.font: logFont, .foregroundColor: NSColor.labelColor])
  }

  // Preserve the visible text when the bounded buffer evicts earlier lines.
  private func topLine(at y: CGFloat) -> (index: Int, offset: CGFloat)? {
    guard let layout = logView.layoutManager, let container = logView.textContainer,
      layout.numberOfGlyphs > 0
    else { return nil }
    let inset = logView.textContainerOrigin.y
    let glyph = layout.glyphIndex(for: NSPoint(x: 0, y: y - inset), in: container)
    var line = NSRange()
    let rect = layout.lineFragmentRect(forGlyphAt: glyph, effectiveRange: &line)
    return (layout.characterIndexForGlyph(at: line.location), y - rect.minY - inset)
  }

  private func lineY(at index: Int) -> CGFloat? {
    guard let layout = logView.layoutManager, let storage = logView.textStorage,
      index >= 0, index < storage.length
    else { return nil }
    let glyph = layout.glyphIndexForCharacter(at: index)
    return layout.lineFragmentRect(forGlyphAt: glyph, effectiveRange: nil).minY
      + logView.textContainerOrigin.y
  }

  @objc private func close() { onClose?() }

  @objc private func locateParent() { onLocateParent?() }

  @objc private func choosePreset() {
    guard newSession.isEnabled else { return }
    onNewSession?(newSession)
  }

  @objc private func choosePage() {
    if pagePicker.selectedSegment == 0 {
      guard timeline == nil || followFailed else { return }
      onTimeline?()
    } else {
      guard timeline != nil else { return }
      onStream?(streams.first)
    }
    focus()
  }

  @objc private func chooseStream() {
    let index = streamPicker.selectedSegment
    guard streams.indices.contains(index), streams[index] != stream || followFailed else { return }
    onStream?(streams[index])
  }
}
