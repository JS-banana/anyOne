import AppKit
import CAnyoneCore
import Testing

@testable import AnyOneApp

struct ProfileSettingsTests {
  @Test @MainActor func validatesBeforeSavingAndDisplaysCoreErrorsInTheField() {
    _ = NSApplication.shared
    var submissions: [WorkspaceRuntime.Command] = []
    var reply: WorkspaceRuntime.Completion?
    let settings = ProfileSettingsWindow { command, completion in
      submissions.append(command)
      reply = completion
    }
    let first = WorkspaceSnapshot.Profile(
      id: 1, agentKind: "codex", name: "codex", model: "gpt-6.2-sol", effort: "high",
      optionAsAlt: AnyoneAltBoth.rawValue, isDefault: true, extraArgs: "--no-daemon")
    let second = WorkspaceSnapshot.Profile(
      id: 2, agentKind: "shell", name: "终端", model: nil, effort: nil,
      optionAsAlt: AnyoneAltBoth.rawValue, isDefault: true)
    settings.receive([first, second])

    settings.setValue("--no-daemon '未闭合", for: .extraArgs)
    settings.commit(.extraArgs, value: "--no-daemon '未闭合")
    #expect(settings.fieldError(.extraArgs) == "单引号未闭合。")
    #expect(submissions.isEmpty)

    settings.commit(.name, value: "  日常  ")
    if case .updateProfile(1, .name, "日常")? = submissions.last {
      #expect(submissions.count == 1)
    } else {
      Issue.record("名称应以规范化后的文本提交")
    }
    reply?(.failure(WorkspaceError(status: AnyoneInvalidArgument.rawValue, detail: "核心拒绝了名称。")))
    #expect(settings.fieldError(.name) == "核心拒绝了名称。")
    #expect(settings.fieldError(.extraArgs) == "单引号未闭合。")

    settings.select(2)
    #expect(settings.fieldError(.name) == nil)
    #expect(settings.fieldError(.extraArgs) == nil)
    settings.select(1)
    settings.commit(.extraArgs, value: "--no-daemon")
    #expect(submissions.count == 1)
  }
}
