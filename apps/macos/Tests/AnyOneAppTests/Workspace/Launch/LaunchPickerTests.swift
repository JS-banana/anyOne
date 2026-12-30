import AppKit
import CAnyoneCore
import SwiftUI
import Testing

@testable import AnyOneApp

@MainActor
struct LaunchPickerTests {
  private func profile(
    _ id: Int64, _ kind: String, name: String? = nil, model: String? = nil, effort: String? = nil,
    isDefault: Bool = true
  ) -> WorkspaceSnapshot.Profile {
    .init(
      id: id, agentKind: kind, name: name ?? kind, model: model, effort: effort,
      optionAsAlt: AnyoneAltBoth.rawValue, isDefault: isDefault, revision: 19)
  }

  @Test func compactPickerFitsTheSelectionAndCapsLongPresetLists() {
    _ = NSApplication.shared
    let usual = [
      profile(1, "claude"), profile(2, "codex", model: "gpt-6.2-sol", effort: "high"),
      profile(3, "agy", model: "gemini-4-neon-high"), profile(4, "pi"), profile(5, "shell"),
    ]
    func size(_ profiles: [WorkspaceSnapshot.Profile], preferred: String? = "codex") -> NSSize {
      let state = LaunchPickerState(
        profiles: profiles, preferred: preferred, fallback: nil,
        directory: "/projects/one-rust-wt/long-topic-name/src", fromSubcall: false)
      return NSHostingView(rootView: LaunchPicker(state: state)).fittingSize
    }
    let agent = size(usual)
    let shell = size(usual, preferred: "shell")
    let empty = size([])
    let extra = (6...25).map {
      profile(Int64($0), "codex", name: "另一个工作目录的评审预设 \($0)", isDefault: false)
    }
    let many = size(usual + extra)
    #expect((320...336).contains(agent.width) && agent.height <= 280)
    #expect(empty.width == agent.width && shell.width == agent.width && many.width == agent.width)
    #expect(empty.height < shell.height && shell.height < agent.height)
    #expect(many.height > agent.height && many.height <= 310)
    #expect(many.height == size(usual + extra.prefix(10)).height)
  }

  @Test func longListsExposeTheDefaultShellAlongsideEveryAgent() {
    let defaults = [
      profile(1, "claude"), profile(2, "codex", model: "gpt-6.2-sol", effort: "high"),
      profile(3, "agy"), profile(4, "pi"), profile(5, "shell"),
    ]
    let extra = (10...18).map {
      profile(Int64($0), "codex", name: "评审 \($0)", isDefault: false)
    }
    let state = LaunchPickerState(
      profiles: extra + defaults, preferred: "codex", fallback: 1,
      directory: "/project/topic", fromSubcall: false)
    #expect(state.profiles.prefix(5).map(\.id) == defaults.map(\.id))
    #expect(state.profiles.dropFirst(5).map(\.id) == extra.map(\.id))
    #expect(state.selected?.id == 2)
    state.modelQuery = "astra"
    state.move(3)
    #expect(state.selected?.agentKind == "shell")
    #expect(state.launchNote == "使用登录 Shell")
    #expect(state.model.isEmpty && state.effort.isEmpty && state.modelQuery == nil)
    var launched: [Int64] = []
    state.onLaunch = { launched.append($0.profile.id) }
    state.start()
    state.start()
    #expect(launched == [5])
    let subcall = LaunchPickerState(
      profiles: defaults, preferred: "shell", fallback: 1, directory: "/project/topic",
      fromSubcall: true)
    #expect(subcall.launchNote == "仅沿用目录，不带入任务")
  }

  @Test func nativePickerTracksRowsModelEditingAndToolAvailability() async throws {
    _ = NSApplication.shared
    let owner = VisibleWorkspaceWindow(
      contentRect: .init(x: 0, y: 0, width: 720, height: 440), styleMask: .borderless,
      backing: .buffered, defer: false)
    owner.isReleasedWhenClosed = false
    let state = LaunchPickerState(
      profiles: [
        profile(3, "claude"), profile(1, "codex", model: "gpt-6.2-sol", effort: "high"),
        profile(2, "shell"),
      ],
      preferred: "codex", fallback: nil, directory: "/work", fromSubcall: false)
    let picker = LaunchPopover(state, owner: owner)
    var launched: [LaunchPickerState.Choice] = []
    state.onLaunch = { launched.append($0) }
    let native = try #require(panel(NSPopover.self, in: picker))
    native.animates = false
    defer {
      picker.close()
      owner.close()
    }
    let host = try #require(owner.contentView)
    picker.show(at: .init(x: 250, y: 220, width: 15, height: 15), in: host, edge: .minY)
    try await poll { state.presented }
    @MainActor func measured(_ phase: String) async throws -> NSSize {
      let expected = NSHostingView(rootView: LaunchPicker(state: state)).fittingSize
      do {
        try await poll {
          native.contentViewController?.view.layoutSubtreeIfNeeded()
          return native.contentSize == expected
        }
      } catch {
        Issue.record(
          "\(phase): expected \(expected), got \(native.contentSize), fitting \(String(describing: native.contentViewController?.view.fittingSize))"
        )
        throw error
      }
      return expected
    }
    let agent = try await measured("agent")
    try #require(state.selected?.id == 1)
    #expect((320...336).contains(agent.width) && agent.height > 120)
    let window = try #require(native.contentViewController?.view.window)
    window.sendEvent(
      try key(
        125, "\u{F701}", modifiers: [.function, .numericPad], windowNumber: window.windowNumber))
    try await poll { state.selected?.id == 2 }
    let shell = try await measured("shell")
    #expect(shell.height < agent.height && shell.width == agent.width)
    window.sendEvent(
      try key(
        126, "\u{F700}", modifiers: [.function, .numericPad], windowNumber: window.windowNumber))
    try await poll { state.selected?.id == 1 }
    #expect(try await measured("agent again") == agent)
    // Tab moves out of the list. It must not move through and select a
    // different tool just to reach the model field.
    window.sendEvent(try key(48, "\t", windowNumber: window.windowNumber))
    window.sendEvent(try key(48, "\t", type: .keyUp, windowNumber: window.windowNumber))
    await withCheckedContinuation { done in DispatchQueue.main.async { done.resume() } }
    #expect(state.selected?.id == 1)
    window.sendEvent(try key(48, "\t", modifiers: .shift, windowNumber: window.windowNumber))
    window.sendEvent(
      try key(48, "\t", modifiers: .shift, type: .keyUp, windowNumber: window.windowNumber))
    await withCheckedContinuation { done in DispatchQueue.main.async { done.resume() } }
    #expect(state.selected?.id == 1)
    window.sendEvent(
      try key(
        124, "\u{F703}", modifiers: [.function, .numericPad], windowNumber: window.windowNumber))
    try await poll { state.modelQuery != nil }
    let editing = try await measured("custom")
    #expect(editing.height > agent.height && editing.width == agent.width)
    #expect(state.model == "gpt-6.2-sol" && state.selectedEffort == "high")
    try await poll { window.firstResponder is NSTextView }
    let editor = try #require(window.firstResponder as? NSTextView)
    editor.selectAll(nil)
    editor.setMarkedText(
      "zhong", selectedRange: NSRange(location: 5, length: 0),
      replacementRange: editor.selectedRange())
    try #require(editor.hasMarkedText())
    for code: UInt16 in [53, 36, 76, 125, 126] {
      #expect(try !picker.handle(key(code)))
    }
    #expect(native.isShown)
    editor.insertText("team/preview", replacementRange: .init(location: NSNotFound, length: 0))
    try await poll { state.modelQuery == "team/preview" }
    #expect(state.model == "gpt-6.2-sol")
    state.start()
    #expect(launched.isEmpty)
    try #require(picker.handle(key(36)))
    #expect(state.model == "team/preview" && state.modelQuery == nil && launched.isEmpty)
    #expect(try await measured("custom ID committed") == agent)
    state.modelQuery = "astra"
    _ = try await measured("filter")
    try await poll { window.firstResponder is NSTextView }
    #expect(state.modelResults.map(\.id) == ["gpt-6.2-astra", "astra"])
    func arrow(_ keyCode: UInt16, _ text: String) throws {
      window.sendEvent(
        try key(
          keyCode, text, modifiers: [.function, .numericPad], windowNumber: window.windowNumber))
    }
    try arrow(125, "\u{F701}")
    #expect(state.modelIndex == 1 && state.model == "team/preview" && launched.isEmpty)
    try arrow(126, "\u{F700}")
    #expect(state.modelIndex == 0)
    window.sendEvent(try key(36, "\r", windowNumber: window.windowNumber))
    try await poll { state.modelQuery == nil }
    #expect(state.model == "gpt-6.2-astra" && launched.isEmpty)
    state.choose(try #require(state.models.first))
    #expect(try await measured("CLI default") == agent)
    #expect(state.modelQuery == nil && state.model.isEmpty)
    var missing = WelcomeState()
    missing.read(.init(mode: "-lc", agents: [.init(kind: "codex", path: nil, nodeOK: false)]))
    state.tools = missing
    let absent = try await measured("missing")
    #expect(absent.height > shell.height && absent.width == agent.width && state.selected?.id == 1)
    state.tools = WelcomeState()
    #expect(try await measured("available") == agent)
    #expect(state.selected?.id == 1 && state.model.isEmpty && launched.isEmpty)
    window.sendEvent(try key(36, "\r", windowNumber: window.windowNumber))
    try await poll { launched.count == 1 }
    #expect(launched.first?.profile.id == 1 && launched.first?.model == "")
  }

  @Test func filteringNeverStartsTheDraftOrLeaksToTheNextPreset() throws {
    let state = LaunchPickerState(
      profiles: [profile(1, "agy", model: "gemini-4-neon-high"), profile(2, "codex")],
      preferred: "agy", fallback: nil, directory: "/work", fromSubcall: false)
    state.onLaunch = { _ in Issue.record("a filter cannot dispatch a preset") }
    state.modelQuery = "carbon"
    state.start()
    state.confirmModel()
    #expect(state.model == "gemini-4-carbon-high" && state.selectedEffort == "high")
    state.modelQuery = "gemini-4-neon-xhigh"
    state.confirmModel()
    #expect(state.model == "gemini-4-neon-xhigh" && state.selectedEffort == "xhigh")
    state.modelQuery = "gemini-4-neon-high"
    state.confirmModel()
    #expect(state.model == "gemini-4-neon-high" && state.selectedEffort == "high")
    state.modelQuery = "custom/model"
    state.moveModel(1)
    state.select(2)
    #expect(state.modelQuery == nil && state.modelIndex == 0 && state.model.isEmpty)
    state.modelQuery = " sol "
    state.moveModel(1)
    state.confirmModel()
    #expect(state.model == "sol" && state.modelQuery == nil)
    state.modelQuery = ""
    #expect(state.modelResults[state.modelIndex].id == "sol")
    state.confirmModel()
    #expect(state.model == "sol")
  }

  // The lists the Swift picker hard-coded before the core supplied them.
  @Test(arguments: [
    ("claude", ["opus", "sonnet", "fable", "haiku"], ["low", "medium", "high", "xhigh", "max"]),
    (
      "codex", ["gpt-6.2-sol", "gpt-6.2-astra"], ["low", "medium", "high", "xhigh", "max", "ultra"]
    ),
    (
      "agy",
      [
        "gemini-4-neon-low", "gemini-4-neon-medium", "gemini-4-neon-high", "gemini-4-neon-xhigh",
        "gemini-4-carbon-low", "gemini-4-carbon-medium", "gemini-4-carbon-high",
        "gemini-4-hydrogen-low", "gemini-4-hydrogen-medium", "gemini-4-hydrogen-high",
        "gemini-4-hydrogen-xhigh",
      ], ["none", "low", "medium", "high", "xhigh", "max"]
    ),
    (
      "pi", ["openai-codex/gpt-6.2-sol", "openai-codex/gpt-6.2-astra"],
      ["off", "minimal", "low", "medium", "high", "xhigh", "max"]
    ),
    ("shell", [], []),
  ])
  func coreSuggestionsMatchThePreviousSwiftLists(
    kind: String, models: [String], efforts: [String]
  ) {
    let suggestions = LaunchSuggestions(kind: kind, profiles: [])
    #expect(suggestions.models == models)
    #expect(suggestions.efforts == efforts)
  }

  @Test func oneRowPerPresetAndNoCrossAgentModelSuggestions() throws {
    let claude = profile(1, "claude")
    let custom = profile(4, "codex", name: "团队", model: "alternate", isDefault: false)
    let codex = profile(2, "codex", model: "gpt-6.2-sol", effort: "high")
    let state = LaunchPickerState(
      profiles: [custom, codex, claude], preferred: "codex", fallback: nil, directory: "/work",
      fromSubcall: false)
    #expect(state.profiles.map(\.displayName) == ["Claude", "Codex", "团队"])
    #expect(codex.hasAlternatives(in: state.profiles))
    #expect(!claude.hasAlternatives(in: state.profiles))
    #expect(state.selected?.id == codex.id)
    #expect(state.models.map(\.id) == ["", "gpt-6.2-sol", "alternate", "gpt-6.2-astra"])
    state.model = "other"
    state.setEffort("xhigh")
    state.move(-1)
    #expect(state.selected?.id == claude.id && state.model.isEmpty && state.effort.isEmpty)
    #expect(state.models.contains { $0.id == "opus" })
    #expect(!state.models.contains { $0.id == "alternate" })
    state.move(1)
    #expect(state.model == "other" && state.effort == "xhigh")
    #expect(state.modified)
    state.reset()
    #expect(!state.modified && state.model == "gpt-6.2-sol" && state.effort == "high")
    state.choose(try #require(state.models.first))
    state.setEffort("")
    #expect(state.model.isEmpty && state.effort.isEmpty)
  }

  @Test func draftsBelongToOnePresentationAndOneProfileEvenForIdenticalNames() throws {
    let a = profile(1, "codex", name: "开发", model: "a", effort: "low")
    let b = profile(2, "codex", name: "开发", model: "b", effort: "high", isDefault: false)
    let state = LaunchPickerState(
      profiles: [a, b], preferred: "codex", fallback: nil, directory: "/work", fromSubcall: false)
    var launches = [LaunchPickerState.Choice]()
    state.onLaunch = { launches.append($0) }
    state.model = "team/a"
    state.setEffort("xhigh")
    state.select(b.id)
    #expect(state.model == "b" && state.effort == "high" && !state.modified)
    state.model = "team/b"
    state.setEffort("medium")
    state.select(a.id)
    #expect(state.model == "team/a" && state.effort == "xhigh")
    state.reset()
    #expect(state.model == "a" && state.effort == "low")
    state.select(b.id)
    #expect(state.model == "team/b" && state.effort == "medium")
    state.dismiss()
    state.start()
    #expect(!state.modified && state.model == "b" && state.effort == "high" && launches.isEmpty)
    #expect(state.profiles == [a, b])
  }

  @Test func explicitStartCopiesOnlyThisLaunchAndDoesNotRepeat() {
    let saved = profile(2, "codex", model: "seed", effort: "low")
    let picker = LaunchPickerState(
      profiles: [saved], preferred: "codex", fallback: nil, directory: "/work", fromSubcall: true)
    var choices: [LaunchPickerState.Choice] = []
    picker.onLaunch = { choices.append($0) }
    picker.model = "invalid model"
    picker.start()
    #expect(picker.problem != nil && choices.isEmpty)
    picker.model = "my-org/preview:one"
    picker.setEffort("xhigh")
    #expect(picker.problem == nil && choices.isEmpty)
    picker.start()
    picker.start()
    #expect(choices.count == 1)
    let command = choices.first?.command(project: 3, cwd: "/work")
    guard case .createPickedSession(3, "/work", 2, 19, "my-org/preview:one", "xhigh", 0)? = command
    else {
      Issue.record("模型、档位、预设版本和目录应一起传到核心")
      return
    }
    #expect(picker.selected == saved && saved.model == "seed" && saved.effort == "low")
  }

  @Test func agySelectsAnActualVariantAndDoesNotAddAnEffortOverride() throws {
    let picker = LaunchPickerState(
      profiles: [profile(3, "agy", model: "gemini-4-neon-high")], preferred: "agy",
      fallback: nil, directory: "/work", fromSubcall: false)
    #expect(picker.models.filter { $0.name == "Gemini 4 Neon" }.count == 1)
    #expect(picker.selectedEffort == "high")
    picker.setEffort("xhigh")
    #expect(picker.model == "gemini-4-neon-xhigh" && picker.effort.isEmpty)
    picker.choose(try #require(picker.models.first { $0.name == "Gemini 4 Carbon" }))
    #expect(picker.model == "gemini-4-carbon-high")
    #expect(!picker.levels.contains("xhigh"))
    picker.model = "future-neon-custom"
    picker.setEffort("low")
    #expect(picker.model == "future-neon-custom" && picker.effort == "low")
  }

  @Test func handTypedVariantsReplacePreviousLevelsAndPreflightRetainsInvalidDrafts() {
    var saved = profile(3, "agy", model: "gemini-4-neon-high")
    let state = LaunchPickerState(
      profiles: [saved], preferred: "agy", fallback: nil, directory: "/work", fromSubcall: false)
    state.model = ""
    state.setEffort("low")
    state.model = "gemini-4-carbon-high"
    #expect(state.selectedEffort == "high" && state.effort.isEmpty)
    #expect(state.problem == nil)
    saved.extraArgs = "--effort low"
    let conflict = LaunchPickerState(
      profiles: [saved], preferred: "agy", fallback: nil, directory: "/work", fromSubcall: false)
    #expect(conflict.problem == nil)
    conflict.setEffort("xhigh")
    #expect(conflict.problem?.contains("额外参数") == true)
    conflict.onLaunch = { _ in Issue.record("额外参数有冲突，不得提交") }
    conflict.start()
    #expect(conflict.model == "gemini-4-neon-xhigh")

    var custom = profile(2, "codex", name: "评审")
    #expect(custom.spokenName == "评审，Codex")
    #expect(profile(1, "claude", name: "评审").spokenName == "评审，Claude")
    custom.extraArgs = "--model other"
    let composer = LaunchPickerState(
      profiles: [custom], preferred: "codex", fallback: nil, directory: "/work", fromSubcall: true)
    var calls = 0
    composer.onLaunch = { _ in calls += 1 }
    for invalid in ["--help", "gpt-6.2-sol"] {
      composer.model = invalid
      #expect(composer.problem != nil)
      composer.start()
      #expect(composer.model == invalid && calls == 0)
    }
    composer.model = ""
    composer.start()
    #expect(calls == 1)
  }

  @Test func emptyListStillPermitsEditingAndShellNeverInheritsAnAgentDraft() {
    let empty = LaunchPickerState(
      profiles: [], preferred: nil, fallback: nil, directory: "/", fromSubcall: false)
    var edited = false
    empty.onEdit = { edited = true }
    empty.onLaunch = { _ in Issue.record("空预设列表不能启动") }
    empty.move(1)
    empty.start()
    empty.onEdit()
    #expect(edited && empty.problem != nil)
    let picker = LaunchPickerState(
      profiles: [profile(1, "claude", model: "sonnet"), profile(2, "shell")],
      preferred: nil, fallback: 1, directory: "/", fromSubcall: false)
    picker.setEffort("max")
    picker.select(2)
    #expect(picker.model.isEmpty && picker.effort.isEmpty)
  }
}

extension WorkspaceIntegrationTests {
  @Test(arguments: [true, false])
  @MainActor func choosingAgyInThePickerRequiresApproval(mouse: Bool) async throws {
    _ = NSApplication.shared
    let owner = VisibleWorkspaceWindow(
      contentRect: .init(x: 0, y: 0, width: 900, height: 600), styleMask: .titled,
      backing: .buffered, defer: false)
    try await withWorkspaceWindow(withDaemon: false, nativeWindow: owner) {
      main, workspace, project, _, cwd in
      let agy = try #require(workspace.snapshot?.profiles.first { $0.agentKind == "agy" })
      _ = try await submit(
        .updateProfile(agy.id, .extraArgs, "--dangerously-skip-permissions"), to: workspace)
      let state = try #require(main.profilePicker(for: project.id, cwd: cwd.path))
      let codex = try #require(state.profiles.first { $0.agentKind == "codex" })
      let anchor = try #require(owner.contentView)
      main.showPicker(
        state, at: .init(x: 300, y: 300, width: 10, height: 10), in: anchor, edge: .minY,
        project: project.id)
      // A selection made while opening must survive AppKit's first focus.
      state.select(codex.id)
      let picker = try #require(panel(LaunchPopover.self, in: main))
      let native = try #require(panel(NSPopover.self, in: picker))
      try await poll { state.presented && !state.checkingDirectory }
      try #require(state.selected?.id == codex.id)
      let view = try #require(native.contentViewController?.view)
      let window = try #require(view.window)
      if mouse {
        @MainActor func rows(_ view: NSView) -> NSView? {
          if let list = view as? NSScrollView { return list.documentView }
          for child in view.subviews {
            if let row = rows(child) { return row }
          }
          return nil
        }
        let list = try #require(rows(view))
        let index = try #require(state.profiles.firstIndex { $0.id == agy.id })
        let height = list.bounds.height / CGFloat(state.profiles.count)
        let point = list.convert(
          .init(x: list.bounds.midX, y: (CGFloat(index) + 0.5) * height), to: nil)
        for type in [NSEvent.EventType.leftMouseDown, .leftMouseUp] {
          let event = try #require(
            NSEvent.mouseEvent(
              with: type, location: point, modifierFlags: [], timestamp: 1,
              windowNumber: window.windowNumber, context: nil, eventNumber: 0, clickCount: 1,
              pressure: 1))
          window.sendEvent(event)
        }
      } else {
        window.sendEvent(
          try key(
            125, "\u{F701}", modifiers: [.function, .numericPad], windowNumber: window.windowNumber)
        )
      }
      // Confirm immediately after the arrow, before the next layout pass.
      try #require(state.selected?.id == agy.id)
      try #require(state.selected?.launchRisks == UInt32(ANYONE_LAUNCH_BYPASS))
      window.sendEvent(try key(36, "\r", windowNumber: window.windowNumber))
      try await poll { owner.attachedSheet != nil }
      let sheet = try #require(owner.attachedSheet)
      let labels = visibleLabels(in: try #require(sheet.contentView))
      #expect(labels.contains { $0.contains("确认启动 agy") })
      #expect(labels.contains { $0.contains("跳过工具权限确认") })
      #expect(workspace.snapshot?.sessions.isEmpty == true)
      owner.endSheet(sheet, returnCode: .alertFirstButtonReturn)
      try await poll { owner.attachedSheet == nil }
      _ = try await submit(.setAppActive(true), to: workspace)
      #expect(workspace.snapshot?.sessions.isEmpty == true)
    }
  }
}
