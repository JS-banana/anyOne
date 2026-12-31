import AppKit
import CAnyoneCore
import Foundation
import SwiftUI
import Testing

@testable import AnyOneApp

extension WorkspaceIntegrationTests {
  @Test @MainActor func selectingAnAliasRetainsItsSpellingAndDoesNotStealTheNextShortcut()
    async throws
  {
    _ = NSApplication.shared
    let native = VisibleWorkspaceWindow(
      contentRect: NSRect(x: 0, y: 0, width: 900, height: 600),
      styleMask: [.titled], backing: .buffered, defer: false)
    try await withWorkspaceWindow(nativeWindow: native) { main, workspace, project, _, cwd in
      native.instance = .isolated(84)
      let root = URL(filePath: project.root, directoryHint: .isDirectory)
      let alias = root.deletingLastPathComponent().appending(path: "alias")
      try FileManager.default.createSymbolicLink(at: alias, withDestinationURL: root)
      main.addDroppedProject(alias)
      try await poll { main.titleContent.directory?.path == alias.path }
      #expect(workspace.snapshot?.projects.count == 1 && main.selection == nil)
      try #require(main.perform(.newTerminal))
      try await poll { main.selectedSession?.coreID != nil }
      let first = main.selection
      #expect(main.selectedSession?.cwd == alias.path)
      main.addDroppedProject(cwd)
      try await poll { main.sidebarState.pickedDirectory?.cwd == cwd.path }
      #expect(main.selection == first && main.titleContent.directory?.path == alias.path)
      try #require(main.perform(.newSession))
      try await poll { main.selection != first && main.selectedSession?.coreID != nil }
      #expect(main.selectedSession?.cwd == alias.path)
      let offer = try #require(main.sidebarState.pickedDirectory)
      main.sidebarHost.rootView.openPickedDirectory(offer)
      let picker = try #require(panel(LaunchPopover.self, in: main)?.state)
      try await poll { !picker.checkingDirectory }
      #expect(picker.directory == cwd.path && picker.verified != nil)
      picker.onCancel()
      #expect(workspace.snapshot?.sessions.count == 2)
    }
  }

  @Test @MainActor func checkingAPlainFolderIsReadOnlyAndRejectsEscapesAndRetargetedLinks()
    async throws
  {
    try await withWorkspaceWindow(withDaemon: false) { _, workspace, project, preset, child in
      let fm = FileManager.default
      let root = URL(filePath: project.root, directoryHint: .isDirectory)
      let sibling = root.deletingLastPathComponent().appending(path: "other")
      let escape = root.appending(path: "outside")
      let file = root.appending(path: "file")
      let link = root.appending(path: "link")
      try fm.createDirectory(at: sibling, withIntermediateDirectories: true)
      try fm.createSymbolicLink(at: escape, withDestinationURL: sibling)
      try fm.createSymbolicLink(at: link, withDestinationURL: child)
      try Data().write(to: file)
      for invalid in [sibling, escape, file, root.appending(path: "deleted")] {
        do {
          _ = try await submit(
            .validateDirectory(projectID: project.id, cwd: invalid.path), to: workspace)
          Issue.record("Unexpected launch directory")
        } catch let error as WorkspaceError {
          #expect(error.status == AnyoneDirectoryUnverified.rawValue)
        }
      }
      let checked = try await submit(
        .validateDirectory(projectID: project.id, cwd: link.path), to: workspace)
      guard case .directory(let folder) = checked else {
        throw WorkspaceTestError.unexpectedOutcome
      }
      #expect(folder.request != 0 && folder.worktree == nil && folder.branch == nil)
      try fm.removeItem(at: link)
      try fm.createSymbolicLink(at: link, withDestinationURL: root)
      do {
        _ = try await submit(
          .createPickedSession(
            projectID: project.id, cwd: link.path,
            profileID: preset.id, revision: preset.revision, model: "", effort: "",
            directoryRequest: folder.request), to: workspace)
        Issue.record("A changed directory must invalidate the picker")
      } catch let error as WorkspaceError {
        #expect(error.status == AnyoneDirectoryUnverified.rawValue)
      }
      #expect(workspace.snapshot?.projects.count == 1)
      #expect(workspace.snapshot?.sessions.isEmpty == true)
    }
  }

  @Test @MainActor func firstPermissionCancellationLeavesNoProjectOrSession() async throws {
    _ = NSApplication.shared
    let native = VisibleWorkspaceWindow(
      contentRect: NSRect(x: 0, y: 0, width: 900, height: 600),
      styleMask: [.titled], backing: .buffered, defer: false)
    try await withWorkspaceWindow(withDaemon: false, nativeWindow: native) {
      main, workspace, project, _, cwd in
      native.instance = .isolated(85)
      _ = try await submit(.removeProject(project.id), to: workspace)
      let agent = try #require(workspace.snapshot?.profiles.first { $0.agentKind == "claude" })
      _ = try await submit(
        .updateProfile(agent.id, .extraArgs, "--dangerously-skip-permissions"), to: workspace)
      try #require(main.perform(.choosePreset))
      let picker = try #require(panel(LaunchPopover.self, in: main)?.state)
      picker.select(agent.id)
      picker.start()
      try await poll { native.attachedSheet != nil }
      let folder = try #require(native.attachedSheet)
      let field = try #require(folder.initialFirstResponder as? NSTextField)
      field.stringValue = cwd.path
      native.endSheet(folder, returnCode: .alertFirstButtonReturn)
      try await poll { native.attachedSheet != nil && native.attachedSheet !== folder }
      #expect(workspace.snapshot?.projects.isEmpty == true)
      native.endSheet(try #require(native.attachedSheet), returnCode: .alertFirstButtonReturn)
      try await poll { native.attachedSheet == nil }
      _ = try await submit(.setAppActive(true), to: workspace)
      #expect(
        workspace.snapshot?.projects.isEmpty == true && workspace.snapshot?.sessions.isEmpty == true
      )
    }
  }

  @Test @MainActor func keyboardCreationAndPerProjectPickerUseTheSelectedStartupDirectory()
    async throws
  {
    _ = NSApplication.shared
    let native = VisibleWorkspaceWindow(
      contentRect: NSRect(x: 0, y: 0, width: 900, height: 600),
      styleMask: [.titled], backing: .buffered, defer: false)
    try await withWorkspaceWindow(nativeWindow: native) { main, workspace, project, shell, cwd in
      native.instance = .isolated(42)
      main.createSession(project: project.id, cwd: cwd.path, profile: shell.id)
      try await poll { main.selectedSession?.coreID != nil }
      let first = main.selection
      try #require(main.perform(.newSession))
      try await poll { main.selectedSession?.coreID != nil && main.selection != first }
      #expect(main.selectedSession?.cwd == cwd.path && main.selectedSession?.agentKind == "shell")
      try #require(main.perform(.choosePreset))
      let picker = try #require(panel(LaunchPopover.self, in: main)?.state)
      try await poll { !picker.checkingDirectory }
      #expect(picker.verified?.request != nil && picker.directory == cwd.path)
      picker.select(shell.id)
      picker.start()
      try await poll {
        workspace.snapshot?.sessions.count == 3 && main.selectedSession?.coreID != nil
      }
      #expect(workspace.snapshot?.sessions.allSatisfy { $0.cwd == cwd.path } == true)
      #expect(main.profilePicker(for: project.id, cwd: nil)?.directory == cwd.path)
    }
  }

  @Test @MainActor func escapeKeepsTheLiveTerminalWhenCancellingClose() async throws {
    _ = NSApplication.shared
    let native = VisibleWorkspaceWindow(
      contentRect: NSRect(x: 0, y: 0, width: 900, height: 600),
      styleMask: .titled, backing: .buffered, defer: false)
    try await withWorkspaceWindow(nativeWindow: native) { main, workspace, _, _, _ in
      native.instance = .isolated(97)
      try #require(main.perform(.newTerminal))
      try await poll { main.selectedSession?.coreID != nil }
      let session = try #require(main.selectedSession)
      try #require(main.perform(.close))
      try await poll { native.attachedSheet != nil }
      let sheet = try #require(native.attachedSheet)
      defer {
        if native.attachedSheet === sheet {
          native.endSheet(sheet, returnCode: .alertFirstButtonReturn)
        }
      }
      NSApp.sendEvent(try key(53, "\u{1b}", windowNumber: sheet.windowNumber))
      try await poll { native.attachedSheet == nil }
      #expect(main.selection == session.id && main.selectedSession?.coreID == session.coreID)
      #expect(workspace.snapshot?.sessions.count == 1)
    }
  }

  @Test @MainActor func escapeCancelsLaunchPasteAndRestartWarnings() async throws {
    _ = NSApplication.shared
    let native = VisibleWorkspaceWindow(
      contentRect: NSRect(x: 0, y: 0, width: 900, height: 600),
      styleMask: [.titled], backing: .buffered, defer: false)
    native.isReleasedWhenClosed = false
    defer { native.close() }
    let instance = WorkspaceInstance.isolated(94)
    for alert in [
      MainWindow.launchAlert(
        .init(agent: "claude", risks: UInt32(ANYONE_LAUNCH_BYPASS), recovery: nil),
        instance: instance),
      TerminalPaste.warningAlert(detail: "共 2 行", instance: instance),
      MainWindow.daemonRestartAlert(aliveSessions: 3, instance: instance),
    ] {
      var response: NSApplication.ModalResponse?
      #expect(alert.buttons.first?.keyEquivalent == "\r")
      alert.beginCancelFirstSheet(for: native) { response = $0 }
      try await poll { native.attachedSheet != nil }
      let sheet = try #require(native.attachedSheet)
      NSApp.sendEvent(try key(53, "\u{1b}", windowNumber: sheet.windowNumber))
      try await poll { response != nil }
      #expect(response == .alertFirstButtonReturn, "\(alert.messageText)")
    }
  }

  @Test @MainActor func emptyWorkspaceOffersPresetsAndCancelDoesNotAddAProject() async throws {
    _ = NSApplication.shared
    let native = VisibleWorkspaceWindow(
      contentRect: .init(x: 0, y: 0, width: 720, height: 440),
      styleMask: .borderless, backing: .buffered, defer: false)
    try await withWorkspaceWindow(withDaemon: false, nativeWindow: native) {
      main, workspace, project, _, _ in
      native.instance = .isolated(67)
      _ = try await submit(.removeProject(project.id), to: workspace)
      try #require(main.currentProject == nil)
      native.contentView?.layoutSubtreeIfNeeded()
      #expect(main.welcomePresetButton?.window === native)
      try #require(main.perform(.choosePreset))
      let popover = try #require(panel(LaunchPopover.self, in: main))
      let agent = try #require(popover.state.profiles.first { $0.agentKind == "pi" })
      popover.state.select(agent.id)
      popover.state.model = "custom/model"
      #expect(popover.state.directory == nil)
      var tools = WelcomeState()
      tools.read(.init(mode: "-lc", agents: [.init(kind: "pi", path: nil, nodeOK: false)]))
      main.update(tools)
      popover.state.start()
      #expect(main.pickingProfile && native.attachedSheet == nil)
      #expect(popover.state.problem?.contains("pi") == true)
      tools.finish(
        .init(mode: "-ilc", agents: [.init(kind: "pi", path: "/bin/pi", nodeOK: false)]), ms: 22)
      main.update(tools)
      #expect(popover.state.problem == nil && popover.state.model == "custom/model")
      #expect(popover.state.selected == agent && main.pickingProfile)
      #expect(workspace.snapshot?.projects.isEmpty == true)
      popover.state.onCancel()
      try await poll { !main.pickingProfile }
      popover.state.start()
      #expect(native.attachedSheet == nil)

      try #require(main.perform(.choosePreset))
      let second = try #require(panel(LaunchPopover.self, in: main))
      let shell = try #require(second.state.profiles.first { $0.agentKind == "shell" })
      second.state.select(shell.id)
      second.state.start()
      try await poll { native.attachedSheet != nil }
      let sheet = try #require(native.attachedSheet)
      native.endSheet(sheet, returnCode: .alertSecondButtonReturn)
      try await poll { native.attachedSheet == nil && !main.pickingProfile }
      _ = try await submit(.setAppActive(true), to: workspace)
      #expect(workspace.snapshot?.projects.isEmpty == true)
      #expect(workspace.snapshot?.sessions.isEmpty == true)
    }
  }

  @Test @MainActor func firstPresetLaunchPreservesTheChosenFolderAndDoesNotCreateTwice()
    async throws
  {
    _ = NSApplication.shared
    let native = VisibleWorkspaceWindow(
      contentRect: .init(x: 0, y: 0, width: 900, height: 600),
      styleMask: .borderless, backing: .buffered, defer: false)
    try await withWorkspaceWindow(nativeWindow: native) { main, workspace, project, shell, cwd in
      native.instance = .isolated(68)
      _ = try await submit(.removeProject(project.id), to: workspace)
      let original = try #require(workspace.snapshot?.profiles)
      let welcome = try #require(panel(NSHostingView<WorkspaceWelcome>.self, in: main))
      welcome.rootView.start(nil, .choosePreset)
      try await poll { main.pickingProfile }
      let picker = try #require(panel(LaunchPopover.self, in: main)?.state)
      picker.select(shell.id)
      picker.start()
      picker.start()
      try await poll { native.attachedSheet != nil }
      let sheet = try #require(native.attachedSheet)
      let field = try #require(sheet.initialFirstResponder as? NSTextField)
      field.stringValue = cwd.path
      #expect(workspace.snapshot?.projects.isEmpty == true)
      native.endSheet(sheet, returnCode: .alertFirstButtonReturn)
      try await poll { main.selectedSession?.coreID != nil }
      #expect(main.selectedSession?.cwd == cwd.path)
      #expect(main.selectedSession?.profileID == shell.id)
      #expect(workspace.snapshot?.projects.count == 1)
      #expect(workspace.snapshot?.sessions.count == 1)
      #expect(workspace.snapshot?.profiles == original)
    }
  }

  @Test @MainActor func welcomeOnlyRecoversAnExplicitCurrentDormantRow() async throws {
    try await withWorkspaceWindow { main, workspace, project, shell, _ in
      let created = try await submit(
        .createSession(projectID: project.id, profileID: shell.id), to: workspace)
      guard case .session(let id) = created else { throw WorkspaceTestError.unexpectedOutcome }
      let welcome = try #require(panel(NSHostingView<WorkspaceWelcome>.self, in: main))
      try await poll { welcome.rootView.project?.recent.first?.row.run.coreID != nil }
      let live = try #require(welcome.rootView.project?.recent.first)
      _ = try await submit(.closeSession(id), to: workspace)
      try await poll { workspace.snapshot?.hasArchivedSessions == true }
      _ = try await submit(.reopenSession(id), to: workspace)
      try await poll { welcome.rootView.project?.recent.first?.lifecycle == AnyoneDormant.rawValue }
      let sleeping = try #require(welcome.rootView.project?.recent.first)
      try #require(main.snapshotPNG() != nil)
      welcome.rootView.openSession(live)
      _ = try await submit(.setAppActive(true), to: workspace)
      #expect(main.selection == nil && workspace.snapshot?.focused == nil)
      #expect(workspace.snapshot?.sessions.first?.lifecycle == AnyoneDormant.rawValue)
      welcome.rootView.openSession(sleeping)
      try await poll { main.selectedSession?.id == id && main.selectedSession?.coreID != nil }
      #expect(workspace.snapshot?.sessions.count == 1)
    }
  }

  @Test @MainActor func aMissingCLINeverFallsBackOrDispatchesAnAgent() async throws {
    try await withWorkspaceWindow(withDaemon: false) { main, workspace, project, _, _ in
      var tools = WelcomeState()
      tools.finish(
        .init(
          mode: "-lc",
          agents: [
            .init(kind: "codex", path: "/bin/codex", nodeOK: false),
            .init(kind: "pi", path: nil, nodeOK: false),
          ]), ms: 12)
      main.update(tools)
      for kind in ["codex", "pi"] {
        let picker = try #require(main.profilePicker(for: project.id, cwd: nil))
        let agent = try #require(picker.profiles.first { $0.agentKind == kind })
        picker.select(agent.id)
        var dispatched = false
        picker.onLaunch = { _ in dispatched = true }
        picker.start()
        #expect(picker.selected == agent)
        #expect(picker.problem?.contains(kind == "codex" ? "Node" : "pi") == true)
        #expect(!dispatched)
      }
      #expect(workspace.snapshot?.sessions.isEmpty == true)
    }
  }

  @Test @MainActor func riskyLaunchIsCancelledByDefaultAndStartsOnceOnlyAfterApproval()
    async throws
  {
    _ = NSApplication.shared
    let native = VisibleWorkspaceWindow(
      contentRect: NSRect(x: 0, y: 0, width: 900, height: 600),
      styleMask: [.titled], backing: .buffered, defer: false)
    let fixture = #"""
      #!/bin/sh
      printf '%s\n' "$@" > "$PWD/arguments"
      IFS= read -r ignored
      """#
    try await withWorkspaceWindow(claude: fixture, nativeWindow: native) {
      main, workspace, project, _, cwd in
      native.instance = .isolated(71)
      let profile = try #require(workspace.snapshot?.profiles.first { $0.agentKind == "claude" })
      let flag = "--dangerously-skip-permissions"
      _ = try await submit(.updateProfile(profile.id, .extraArgs, flag), to: workspace)
      let picker = try #require(main.profilePicker(for: project.id, cwd: cwd.path))
      picker.select(profile.id)
      let risks = try #require(picker.selected?.launchRisks)
      #expect(risks == UInt32(ANYONE_LAUNCH_BYPASS))
      let alert = MainWindow.launchAlert(
        .init(agent: "claude", risks: risks, recovery: nil), instance: native.instance)
      #expect(alert.buttons.first?.title == "取消" && alert.buttons.first?.keyEquivalent == "\r")
      #expect(alert.buttons.last?.hasDestructiveAction == true)
      #expect(alert.informativeText.contains("跳过工具权限确认"))
      #expect(!alert.informativeText.contains(flag))
      let args = cwd.appendingPathComponent("arguments")
      main.createSession(project: project.id, cwd: cwd.path, profile: profile.id)
      try await poll { native.attachedSheet != nil }
      #expect(workspace.snapshot?.sessions.isEmpty == true)
      native.endSheet(try #require(native.attachedSheet), returnCode: .alertFirstButtonReturn)
      try await poll { native.attachedSheet == nil }
      _ = try await submit(.setAppActive(true), to: workspace)
      #expect(workspace.snapshot?.sessions.isEmpty == true && main.selection == nil)
      #expect(!FileManager.default.fileExists(atPath: args.path))
      picker.start()
      picker.start()
      try await poll { native.attachedSheet != nil }
      native.endSheet(try #require(native.attachedSheet), returnCode: .alertSecondButtonReturn)
      try await poll {
        main.selectedSession?.coreID != nil && FileManager.default.fileExists(atPath: args.path)
      }
      #expect(main.selectedSession?.cwd == cwd.path)
      #expect(workspace.snapshot?.sessions.count == 1)
      let arguments = try String(contentsOf: args, encoding: .utf8).split(separator: "\n")
      #expect(arguments.filter { $0 == flag }.count == 1)
    }
  }

  @Test @MainActor func subcallPresetOpensFreshSessionInItsDirectoryOnlyAfterChoice() async throws {
    try await withWorkspaceWindow { window, workspace, project, preset, cwd in
      let outcome = try await submit(
        .createSession(projectID: project.id, profileID: preset.id), to: workspace)
      guard case .session(let parent) = outcome else { throw WorkspaceTestError.unexpectedOutcome }
      var snapshot = try #require(workspace.snapshot)
      let call = WorkspaceSnapshot.Subcall.make(
        id: 9, session: parent, cwd: cwd.path, startedAt: Date())
      snapshot.subcallsBySession[parent] = [call]
      window.updateWorkspace(snapshot)
      window.openSubcall(call)
      let picker = try #require(window.profilePicker(for: call))
      picker.select(preset.id)
      #expect(picker.fromSubcall)
      #expect(picker.directory == cwd.path)
      #expect(picker.canUse(preset))
      #expect(workspace.snapshot?.sessions.count == 1 && workspace.snapshot?.projects.count == 1)
      window.updateWorkspace(try #require(workspace.snapshot))
      #expect(!picker.canUse(preset))
      picker.start()
      #expect(!picker.isCurrent)
      #expect(workspace.snapshot?.sessions.count == 1)
      window.updateWorkspace(snapshot)
      window.openSubcall(call)
      let current = try #require(window.profilePicker(for: call))
      current.select(preset.id)
      try #require(current.canUse(preset))
      current.start()
      try await poll { window.selectedSession?.cwd == cwd.path }
      let session = try #require(window.selectedSession)
      #expect(session.id != parent && session.profileID == preset.id)
      #expect(session.agentKind == "shell" && session.title == nil)
      #expect(workspace.snapshot?.sessions.count == 2)
      #expect(window.subcallDrawer == nil)
    }
  }

  @Test @MainActor func presetPickerValidatesAndLaunchesItsChoice() async throws {
    try await withWorkspaceWindow { window, workspace, project, preset, cwd in
      let snapshot = try #require(workspace.snapshot)
      let picker = try #require(window.profilePicker(for: project.id, cwd: cwd.path))
      picker.select(preset.id)
      #expect(!picker.fromSubcall && picker.canUse(preset))
      var destination: SettingsDestination?
      window.onOpenSettings = { destination = $0 }
      picker.onEdit()
      #expect(destination == .profiles(preset.id))
      #expect(picker.directory == cwd.path)
      #expect(workspace.snapshot?.sessions.isEmpty == true)

      window.updateWorkspace(
        WorkspaceSnapshot.make(projects: snapshot.projects))
      let empty = try #require(window.profilePicker(for: project.id, cwd: nil))
      empty.onEdit()
      #expect(destination == .profiles(nil))

      for (projects, profiles) in [
        (snapshot.projects, snapshot.profiles.filter { $0.id != preset.id }),
        (snapshot.projects.filter { $0.id != project.id }, snapshot.profiles),
      ] {
        window.updateWorkspace(
          WorkspaceSnapshot.make(projects: projects, profiles: profiles))
        #expect(!picker.canUse(preset))
      }

      window.updateWorkspace(snapshot)
      let shortcuts = try #require(window.workspaceMenus().first?.submenu)
      let newItem = try #require(shortcuts.item(withTitle: "新建会话"))
      shortcuts.update()
      #expect(newItem.title == "在「\(project.name)」新建会话")

      try #require(picker.canUse(preset))
      picker.start()
      picker.start()
      try await poll { window.selection != nil }
      #expect(workspace.snapshot?.sessions.count == 1)
      let session = try #require(window.selectedSession)
      #expect(session.projectID == project.id)
      #expect(session.profileID == preset.id)
      #expect(session.cwd == cwd.path)
    }
  }

  @Test @MainActor func aProjectRootAliasKeepsItsLaunchPathAndShowsProjectContext() async throws {
    try await withWorkspaceWindow { window, workspace, project, preset, cwd in
      let root = URL(filePath: project.root, directoryHint: .isDirectory)
      let alias = root.deletingLastPathComponent().appendingPathComponent("alias")
      try FileManager.default.createSymbolicLink(at: alias, withDestinationURL: root)
      window.createSession(project: project.id, cwd: alias.path, profile: preset.id)
      try await poll {
        window.titleContent.directory?.path == alias.path
          && window.titleContent.directory?.isRoot == true
      }
      let source = try #require(window.selection)
      #expect(window.selectedSession?.cwd == alias.path)
      #expect(window.titleContent.directory?.label == nil)
      #expect(window.pathMenu()?.item(withTitle: "在此目录新建会话…")?.toolTip == alias.path)
      window.createSession(project: project.id, cwd: cwd.path, profile: preset.id)
      try await poll { window.selectedSession?.cwd == cwd.path }
      #expect(window.titleContent.directory?.isRoot == false)
      window.selectSession(source)
      #expect(window.titleContent.directory?.isRoot == true)
      #expect(workspace.snapshot?.sessions.count == 2)
    }
  }

  @Test @MainActor func terminalButtonAndShortcutUseTheProjectOrSelectedWorkingDirectory()
    async throws
  {
    _ = NSApplication.shared
    let native = VisibleWorkspaceWindow(
      contentRect: NSRect(x: 0, y: 0, width: 900, height: 600),
      styleMask: [.titled], backing: .buffered, defer: false)
    try await withWorkspaceWindow(nativeWindow: native) { window, workspace, project, preset, cwd in
      window.newTerminal(in: project.id)
      try await poll { window.selection != nil }
      let atRoot = try #require(window.selectedSession)
      #expect(atRoot.cwd == project.root)
      #expect(atRoot.agentKind == "shell" && atRoot.profileID == preset.id)

      let result = try await submit(
        .createSession(projectID: project.id, cwd: cwd.path, profileID: preset.id), to: workspace)
      guard case .session(let id) = result else { throw WorkspaceTestError.unexpectedOutcome }
      window.selectSession(id)
      let shortcut = try key(
        17, "t", modifiers: .command, timestamp: 0, windowNumber: native.windowNumber)
      #expect(native.performKeyEquivalent(with: shortcut))
      try await poll { window.selection != id }
      let next = try #require(window.selectedSession)
      #expect(next.agentKind == "shell" && next.profileID == preset.id)
      #expect(next.cwd == cwd.path && next.projectID == project.id)
      #expect(workspace.snapshot?.sessions.count == 3)
    }
  }

  @Test @MainActor func terminalCreationReportsMissingPresetAndOnlyRebuildsOnConfirmation()
    async throws
  {
    try await withWorkspaceWindow { _, workspace, project, preset, cwd in
      _ = try await submit(.removeProfile(preset.id), to: workspace)
      let request = try await submit(
        .createTerminal(projectID: project.id, cwd: cwd.path), to: workspace)
      guard case .rebuildTerminal(let proposal) = request else {
        throw WorkspaceTestError.unexpectedOutcome
      }
      #expect(workspace.snapshot?.sessions.isEmpty == true)
      #expect(workspace.snapshot?.profiles.contains { $0.agentKind == "shell" } == false)
      let result = try await submit(.resolveLaunch(proposal, true), to: workspace)
      guard case .session(let id) = result else { throw WorkspaceTestError.unexpectedOutcome }
      let session = try #require(workspace.snapshot?.sessions.first { $0.id == id })
      #expect(session.cwd == cwd.path && session.agentKind == "shell")
      let shells = try #require(workspace.snapshot?.profiles.filter { $0.agentKind == "shell" })
      #expect(shells.count == 1 && shells[0].isDefault && shells[0].id == session.profileID)
    }
  }

  @Test @MainActor func rebuildingTheTerminalNeverApprovesAReplacementFolder() async throws {
    _ = NSApplication.shared
    let native = VisibleWorkspaceWindow(
      contentRect: NSRect(x: 0, y: 0, width: 900, height: 600),
      styleMask: [.titled], backing: .buffered, defer: false)
    try await withWorkspaceWindow(nativeWindow: native) { main, workspace, project, shell, cwd in
      native.instance = .isolated(87)
      _ = try await submit(.removeProfile(shell.id), to: workspace)
      _ = try await submit(.removeProject(project.id), to: workspace)
      try #require(main.perform(.newTerminal))
      try await poll { native.attachedSheet != nil }
      let sheet = try #require(native.attachedSheet)
      let field = try #require(sheet.initialFirstResponder as? NSTextField)
      field.stringValue = cwd.path
      native.endSheet(sheet, returnCode: .alertFirstButtonReturn)
      try await poll { native.attachedSheet != nil && native.attachedSheet !== sheet }
      let confirm = try #require(native.attachedSheet)
      let original = cwd.appendingPathExtension("original")
      try FileManager.default.moveItem(at: cwd, to: original)
      try FileManager.default.createDirectory(at: cwd, withIntermediateDirectories: false)
      native.endSheet(confirm, returnCode: .alertSecondButtonReturn)
      try await poll {
        (native.attachedSheet != nil && native.attachedSheet !== confirm)
          || workspace.snapshot?.sessions.isEmpty == false
      }
      #expect(workspace.snapshot?.projects.isEmpty == true)
      #expect(workspace.snapshot?.sessions.isEmpty == true)
      #expect(workspace.snapshot?.profiles.contains { $0.agentKind == "shell" } == false)
      if let error = native.attachedSheet {
        native.endSheet(error, returnCode: .alertFirstButtonReturn)
      }
    }
  }

  @Test @MainActor func anOlderLaunchCannotPresentItsPermissionSheetAfterReselection() async throws
  {
    _ = NSApplication.shared
    let native = VisibleWorkspaceWindow(
      contentRect: NSRect(x: 0, y: 0, width: 900, height: 600),
      styleMask: [.titled], backing: .buffered, defer: false)
    try await withWorkspaceWindow(nativeWindow: native) { main, workspace, project, shell, cwd in
      native.instance = .isolated(88)
      let existing = try await submit(
        .createSession(projectID: project.id, profileID: shell.id), to: workspace)
      guard case .session(let selected) = existing else {
        throw WorkspaceTestError.unexpectedOutcome
      }
      let agent = try #require(workspace.snapshot?.profiles.first { $0.agentKind == "claude" })
      _ = try await submit(
        .updateProfile(agent.id, .extraArgs, "--dangerously-skip-permissions"), to: workspace)
      main.createSession(project: project.id, cwd: cwd.path, profile: agent.id)
      main.selectSession(selected)
      // Another directory request finishes after the old launch check.
      _ = try await submit(.validateDirectory(projectID: project.id, cwd: cwd.path), to: workspace)
      #expect(native.attachedSheet == nil)
      #expect(main.selection == selected && workspace.snapshot?.sessions.count == 1)
      if let error = native.attachedSheet {
        native.endSheet(error, returnCode: .alertFirstButtonReturn)
      }
    }
  }

  @Test @MainActor func lateLaunchAndFailureCannotTakeFocusFromTheSameTerminal() async throws {
    let native = VisibleWorkspaceWindow(
      contentRect: .init(x: 0, y: 0, width: 1000, height: 720),
      styleMask: .titled, backing: .buffered, defer: false)
    try await withWorkspaceWindow(nativeWindow: native) { main, workspace, project, shell, _ in
      let create = WorkspaceRuntime.Command.createSession(
        projectID: project.id, profileID: shell.id)
      guard case .session(let first) = try await submit(create, to: workspace) else {
        throw WorkspaceTestError.unexpectedOutcome
      }
      main.selectSession(first)
      let terminal = try #require(main.terminal)
      try await poll { terminal.hasUsableWorkspaceBinding }
      let finish = main.trackSessionCreation(in: project.id)
      let another = try await submit(create, to: workspace)
      native.noteWorkspaceInteraction()
      finish(.success(another))
      #expect(main.selection == first && native.firstResponder === terminal)
      let failure = main.trackSessionCreation(in: project.id)
      native.noteWorkspaceInteraction()
      failure(.failure(.stopped))
      #expect(
        native.attachedSheet == nil
          && main.sidebarState.launchFailure?.contains(project.name) == true)
      let later = main.trackSessionCreation(in: project.id)
      main.openFind()
      later(.success(another))
      #expect(main.selection == first && !main.findBar.isHidden)
      main.findBar.dismiss(restoreFocus: true)
      let disabled = main.trackSessionCreation(in: project.id)
      native.key = false
      disabled(.success(another))
      #expect(main.selection == first)
    }
  }

  @Test @MainActor func finishingCreationPreservesALaterSessionSelection() async throws {
    try await withWorkspaceWindow { window, workspace, project, preset, cwd in
      let first = try await submit(
        .createSession(projectID: project.id, profileID: preset.id), to: workspace)
      guard case .session(let selected) = first else { throw WorkspaceTestError.unexpectedOutcome }

      window.createSession(project: project.id, cwd: cwd.path, profile: preset.id)
      window.selectSession(selected)
      try await poll { workspace.snapshot?.sessions.filter { $0.coreID != nil }.count == 2 }
      // The state thread sends create's completion before handling this command.
      _ = try await submit(.setAppActive(true), to: workspace)
      #expect(window.selection == selected)
      #expect(workspace.snapshot?.focused == selected)
    }
  }

  @Test(arguments: [true, false], [true, false])
  @MainActor func consecutiveCreationsRespectTheLatestSelectionIntent(
    olderCompletesFirst: Bool, userSelectsExisting: Bool
  ) async throws {
    try await withWorkspaceWindow { window, workspace, project, preset, cwd in
      let added = try await submit(.addProject(cwd.path), to: workspace)
      guard case .project(let otherProject) = added, otherProject != project.id
      else { throw WorkspaceTestError.unexpectedOutcome }

      let existing = try await submit(
        .createSession(projectID: project.id, profileID: preset.id), to: workspace)
      guard case .session(let existingID) = existing else {
        throw WorkspaceTestError.unexpectedOutcome
      }

      let finishOlder = window.trackSessionCreation(in: project.id)
      let finishNewer = window.trackSessionCreation(in: otherProject)
      if userSelectsExisting { window.selectSession(existingID) }
      let older = try await submit(
        .createSession(projectID: project.id, profileID: preset.id), to: workspace)
      let newer = try await submit(
        .createSession(projectID: otherProject, profileID: preset.id), to: workspace)
      guard case .session(let newerID) = newer else { throw WorkspaceTestError.unexpectedOutcome }

      if olderCompletesFirst {
        finishOlder(.success(older))
        #expect(window.selection == (userSelectsExisting ? existingID : nil))
        finishNewer(.success(newer))
      } else {
        finishNewer(.success(newer))
        #expect(window.selection == (userSelectsExisting ? existingID : newerID))
        finishOlder(.success(older))
      }
      #expect(window.selection == (userSelectsExisting ? existingID : newerID))
      #expect(
        window.selectedSession?.projectID == (userSelectsExisting ? project.id : otherProject))
    }
  }
}
