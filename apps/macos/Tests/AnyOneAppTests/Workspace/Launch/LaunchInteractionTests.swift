import AppKit
import Testing

@testable import AnyOneApp

struct LaunchInteractionTests {
  @Test func thePointerCanCutAcrossSeveralRowsIntoOptions() {
    let t = ContinuousClock.now
    let layout = LaunchPickerLayout()
    var hover = LaunchHover()
    func point(
      _ target: LaunchHover.Target, _ x: CGFloat, _ y: CGFloat, _ ms: Int, expanded: Int64? = 1,
      keys: Bool = false
    ) {
      hover.move(
        target, at: .init(x: x, y: y), expanded: expanded, layout: layout,
        keyboardInOptions: keys, now: t + .milliseconds(ms))
    }
    hover.pause(at: .init(x: 70, y: 80))
    point(.row(1), 77, 80, 0, expanded: nil)
    #expect(hover.pending == nil)
    point(.row(1), 78, 80, 1, expanded: nil)
    #expect(hover.take(at: t + .milliseconds(155)) == nil)
    #expect(hover.take(at: t + .milliseconds(156)) == .preview(1))
    point(.row(2), 130, 111, 180)
    #expect(hover.pending?.deadline == t + .milliseconds(480))
    point(.row(3), 220, 180, 240)
    #expect(hover.pending?.deadline == t + .milliseconds(540))
    point(.options, 370, 258, 408)
    #expect(hover.take(at: t + .seconds(1)) == nil)
    point(.row(1), 110, 88, 1100)
    point(.row(2), 110, 126, 1110)
    #expect(hover.take(at: t + .milliseconds(1229)) == nil)
    #expect(hover.take(at: t + .milliseconds(1230)) == .preview(2))
    point(.outside, 555, 200, 1300)
    #expect(hover.take(at: t + .milliseconds(1559)) == nil)
    point(.options, 488, 200, 1559)
    #expect(hover.pending == nil)
    point(.outside, 540, 180, 1600, keys: true)
    #expect(hover.pending == nil)
    point(.outside, 542, 180, 1700)
    #expect(hover.take(at: t + .milliseconds(1960)) == .collapse)
    point(.row(2), 118, 128, 2000)
    hover.pause(at: nil)
    #expect(hover.take(at: t + .seconds(5)) == nil)
  }

  @Test func narrowAndBottomOpenersKeepBothTargetsInsideTheVisibleWindow() {
    let standard = LaunchPickerLayout(button: .init(x: 262, y: 145, width: 28, height: 28))
    #expect(standard.frame(expanded: false) == CGRect(x: 304, y: 131, width: 289, height: 320))
    #expect(standard.frame(expanded: true) == CGRect(x: 304, y: 131, width: 533, height: 320))
    for width: CGFloat in [720, 780, 805, 920, 1353] {
      for side: CGFloat in [240, 300, 308, 390, 420] {
        for height: CGFloat in [440, 520, 853] {
          let viewport = CGRect(x: 0, y: 0, width: width, height: height)
          let button = CGRect(x: side - 46, y: height - 71, width: 28, height: 28)
          let layout = LaunchPickerLayout(viewport: viewport, button: button, rows: 39)
          let small = layout.frame(expanded: false)
          let big = layout.frame(expanded: true)
          #expect(small.origin == big.origin)
          #expect(viewport.contains(big))
          #expect(!button.intersects(big))
          #expect(layout.stacked == (width - button.maxX - 24 < 448))
          #expect(small.width >= 244 && small.width <= 289 && small.height >= 180)
          #expect(layout.optionsHeight >= 200)
          if layout.stacked {
            #expect(small.width == big.width && small.height < big.height)
          } else {
            #expect(small.height == big.height && small.width < big.width)
          }
        }
      }
    }
  }

  @MainActor private func picker() -> LaunchPickerState {
    LaunchPickerState(
      profiles: WorkspaceScenes.profiles, preferred: "codex", fallback: nil,
      directory: "/project", fromSubcall: false)
  }

  @Test @MainActor func pointerPreviewCannotRedirectKeyboardOrOverwriteAnotherProfile() throws {
    let state = picker()
    let codex = try #require(state.selected)
    let gemini = try #require(state.profiles.first { $0.agentKind == "agy" })
    let saved = state.draft(for: codex)
    state.expand(gemini.id, keyboard: false)
    #expect(state.preview == gemini && state.selected == codex)
    #expect(state.model == "gemini-4-neon-high")
    var sent = [LaunchPickerState.Choice]()
    state.onLaunch = { sent.append($0) }
    state.start()
    state.launch(gemini.id)
    #expect(sent.count == 1 && sent.first?.profile == codex)
    #expect(sent.first?.model == saved.model && sent.first?.effort == saved.effort)
  }

  @Test @MainActor func modelAndNameUseTheSameDraftAndResetOnlyWhenRequested() throws {
    let state = picker()
    let codex = try #require(state.selected)
    let other = try #require(state.profiles.first { $0.agentKind == "agy" })
    state.expand(codex.id, keyboard: false)
    state.selectLevel("xhigh")
    state.pick(try #require(state.options.first { $0.id == "gpt-6.2-astra" }))
    state.expand(other.id, keyboard: false)
    state.selectLevel("low")
    state.reset()
    state.expand(codex.id, keyboard: false)
    #expect(state.selectedEffort == "xhigh" && state.model == "gpt-6.2-astra")
    #expect(state.summary(for: codex).contains("超高"))
    var sent = [LaunchPickerState.Choice]()
    state.onLaunch = { sent.append($0) }
    state.launch(codex.id)
    #expect(sent.first?.model == "gpt-6.2-astra" && sent.first?.effort == "xhigh")
    #expect(codex.model == "gpt-6.2-sol" && codex.effort == "high")
  }

  @Test @MainActor func filterFailureAndCloseRevokeTheOnlyPendingSubmission() throws {
    let state = picker()
    let id = try #require(state.selected?.id)
    var sent = 0
    state.onLaunch = { _ in sent += 1 }
    state.filterTools("no-match")
    state.start()
    state.launch(id)
    #expect(state.visible.isEmpty && sent == 0)
    state.filterTools("Codex")
    #expect(state.selected?.id == id)
    var checks = [UInt64]()
    state.onValidate = { _, serial in checks.append(serial) }
    state.chooseDirectory("/project")
    state.start()
    state.dismiss()
    state.receiveDirectory(
      .success(.directory(.init(request: 30, worktree: nil, branch: nil))), revision: checks[0])
    #expect(state.verified == nil && sent == 0)
  }

  @Test @MainActor func staleChecksCannotDispatchEitherSideOfAnABARoundTrip() throws {
    let state = picker()
    var sent = [LaunchPickerState.Choice]()
    var checks = [UInt64]()
    state.onLaunch = { sent.append($0) }
    state.onValidate = { _, serial in checks.append(serial) }
    state.chooseDirectory("/a")
    state.start()
    state.chooseDirectory("/b")
    state.chooseDirectory("/a")
    func reply(_ index: Int) {
      state.receiveDirectory(
        .success(.directory(.init(request: UInt64(40 + index), worktree: nil, branch: nil))),
        revision: checks[index])
    }
    reply(0)
    reply(1)
    #expect(state.verified == nil && sent.isEmpty && state.checkingDirectory)
    state.start()
    state.start()
    reply(2)
    reply(2)
    #expect(sent.count == 1 && state.directory == "/a" && sent.first?.directoryRequest == 42)
  }
}
