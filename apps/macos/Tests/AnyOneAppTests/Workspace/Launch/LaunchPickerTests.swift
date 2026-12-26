import AppKit
import CAnyoneCore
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
    #expect(state.model == "gpt-6.2-sol" && state.effort == "high")
    state.choose(try #require(state.models.first))
    state.setEffort("")
    #expect(state.model.isEmpty && state.effort.isEmpty)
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
