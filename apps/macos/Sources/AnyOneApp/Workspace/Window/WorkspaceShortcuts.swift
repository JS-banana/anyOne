import AppKit

struct WorkspaceShortcut {
  enum Action: Equatable {
    case newSession, newTerminal, choosePreset
    case fontSize(TerminalFont.Change)
    case activity, returnFromActivity, find, bottom
    case select(Int)
    case cycle(Int)
    case close, addProject, sidebar, companion, changes, history, reopenLatest, shortcuts
  }

  let action: Action
  let title: String
  let key: String
  var modifiers: NSEvent.ModifierFlags = .command

  static let sessionMenu = [
    Self(action: .newSession, title: "新建会话", key: "n"),
    Self(action: .newTerminal, title: "新建终端", key: "t"),
    Self(action: .choosePreset, title: "用预设新建会话…", key: "n", modifiers: [.command, .shift]),
    Self(action: .close, title: "关闭会话", key: "w"),
    Self(action: .history, title: "历史会话…", key: "y"),
    Self(action: .reopenLatest, title: "重新打开最近关闭的会话", key: "t", modifiers: [.command, .shift]),
    Self(action: .activity, title: "前往活动会话", key: "j", modifiers: [.command, .shift]),
    Self(action: .returnFromActivity, title: "从活动会话返回", key: "["),
    Self(action: .cycle(1), title: "下一个会话", key: "]", modifiers: [.command, .shift]),
    Self(action: .cycle(-1), title: "上一个会话", key: "[", modifiers: [.command, .shift]),
  ]

  static let numbered = (1...9).map {
    Self(action: .select($0), title: "切到第 \($0) 个会话", key: String($0))
  }

  static let projectMenu = [
    Self(action: .changes, title: "查看工作树改动", key: "o"),
    Self(action: .addProject, title: "添加项目…", key: "o", modifiers: [.command, .shift]),
    Self(action: .sidebar, title: "显示或隐藏边栏", key: "s", modifiers: [.command, .control]),
  ]

  static let viewMenu = [
    Self(action: .fontSize(.larger), title: "放大终端文字", key: "+"),
    Self(action: .fontSize(.smaller), title: "缩小终端文字", key: "-"),
    Self(action: .fontSize(.reset), title: "恢复默认字号", key: "0"),
    Self(action: .find, title: "查找当前终端…", key: "f"),
    Self(action: .bottom, title: "回到终端底部", key: "\u{F701}"),
  ]

  static let companion = Self(
    action: .companion, title: "查看此刻", key: "j", modifiers: [.option, .command])
  private static let all = sessionMenu + numbered + projectMenu + viewMenu + [guide, companion]

  static func action(key: String, modifiers: NSEvent.ModifierFlags) -> Action? {
    let flags = modifiers.intersection([.command, .control, .shift, .option])
    guard flags.contains(.command) else { return nil }
    // Both the shifted plus and the unshifted key are conventional zoom-in
    // commands. Keypad operators are reported without the shift modifier.
    if (key == "+" || key == "=") && (flags == .command || flags == [.command, .shift]) {
      return .fontSize(.larger)
    }
    if key == "−" && flags == .command { return .fontSize(.smaller) }
    // Shift can already be reflected in charactersIgnoringModifiers.
    let base =
      switch key {
      case "}": "]"
      case "{": "["
      default: key.lowercased()
      }
    return all.first { $0.key == base && $0.modifiers == flags }?.action
  }
}

extension MainWindow: NSMenuItemValidation {
  func workspaceMenus() -> [NSMenuItem] {
    let sessions = NSMenu(title: "会话")
    for shortcut in WorkspaceShortcut.sessionMenu { sessions.addItem(makeItem(shortcut)) }
    let numbered = NSMenuItem(title: "切到会话", action: nil, keyEquivalent: "")
    numbered.submenu = NSMenu(title: "切到会话")
    for shortcut in WorkspaceShortcut.numbered { numbered.submenu?.addItem(makeItem(shortcut)) }
    sessions.addItem(.separator())
    sessions.addItem(numbered)

    let projects = NSMenu(title: "项目")
    for shortcut in WorkspaceShortcut.projectMenu { projects.addItem(makeItem(shortcut)) }

    let help = NSMenu(title: "帮助")
    help.addItem(makeItem(.guide))
    let display = terminalViewMenu()
    display.submenu?.addItem(.separator())
    let quotas = NSMenuItem(title: "订阅额度…", action: #selector(toggleQuotas), keyEquivalent: "")
    quotas.target = self
    display.submenu?.addItem(quotas)
    display.submenu?.addItem(menuItem(companionMenu()))
    return [menuItem(sessions), menuItem(projects), display, menuItem(help)]
  }

  func companionMenu() -> NSMenu {
    let menu = NSMenu(title: "伙伴")
    menu.addItem(makeItem(.companion))
    func add(_ title: String, _ selector: Selector) {
      let item = menu.addItem(withTitle: title, action: selector, keyEquivalent: "")
      item.target = self
    }
    add("定位当前会话", #selector(locateWithCompanion))
    menu.addItem(.separator())
    add("自由漫游", #selector(toggleCompanionWalk))
    add("伙伴动效", #selector(toggleCompanionMotion))
    return menu
  }

  @objc private func locateWithCompanion() { performCompanionAction(.locate) }
  @objc private func toggleCompanionWalk() { sidebarHost.rootView.stroll() }
  @objc private func toggleCompanionMotion() { setCompanionMotion(!companionMotion) }

  private func menuItem(_ menu: NSMenu) -> NSMenuItem {
    let item = NSMenuItem()
    item.submenu = menu
    return item
  }

  func terminalViewMenu() -> NSMenuItem {
    let view = NSMenu(title: "显示")
    for shortcut in WorkspaceShortcut.viewMenu { view.addItem(makeItem(shortcut)) }
    return menuItem(view)
  }

  private func makeItem(_ shortcut: WorkspaceShortcut) -> NSMenuItem {
    let item = NSMenuItem(
      title: shortcut.title, action: #selector(runShortcut(_:)), keyEquivalent: shortcut.key)
    item.keyEquivalentModifierMask = shortcut.modifiers
    item.representedObject = shortcut.action
    item.target = self
    return item
  }

  // The workspace owns ⌘W in the menu. When a separate window is key,
  // leave closing to that window and its delegate, never the terminal.
  func auxiliaryCloseTarget(_ key: NSWindow?) -> NSWindow? {
    guard let key, key !== window, key.styleMask.contains(.closable),
      key.parent == nil, key.sheetParent == nil, key.attachedSheet == nil
    else { return nil }
    return key
  }

  func validateMenuItem(_ menuItem: NSMenuItem) -> Bool {
    switch menuItem.action {
    case #selector(locateWithCompanion):
      return canPerform(.companion) && selectedSession != nil
    case #selector(toggleCompanionWalk):
      menuItem.title = sidebarState.wandering ? "停止漫游" : "自由漫游"
      return sidebarState.wandering
        || (sidebarHost.rootView.canInteract() && sidebarState.notice == nil)
    case #selector(toggleCompanionMotion):
      menuItem.state = companionMotion ? .on : .off
      return showsCompanion && window.isKeyWindow && window.attachedSheet == nil
    case #selector(toggleQuotas):
      return window.attachedSheet == nil && window.isKeyWindow
    case #selector(runShortcut(_:)):
      guard let action = menuItem.representedObject as? WorkspaceShortcut.Action else {
        return false
      }
      if action == .newSession {
        menuItem.title = currentProject.map { "在「\($0.name)」新建会话" } ?? "新建会话"
      } else if action == .close {
        if auxiliaryCloseTarget(NSApp.keyWindow) != nil {
          menuItem.title = "关闭窗口"
          return true
        }
        if pickingProfile {
          menuItem.title = "关闭启动面板"
        } else if panels.open[.excerpt] != nil {
          menuItem.title = "关闭最近消息"
        } else if panels.open[.history] != nil {
          menuItem.title = "关闭历史会话"
        } else if !findBar.isHidden {
          menuItem.title = "关闭查找"
        } else if panels.open[.changes] != nil {
          menuItem.title = "关闭改动清单"
        } else if panels.open[.activity] != nil {
          menuItem.title = "关闭活动列表"
        } else if fileReading != nil {
          menuItem.title = "关闭文件预览"
        } else if subcallDrawerHasFocus {
          menuItem.title = "关闭调用详情"
        } else {
          menuItem.title = selectedSession.flatMap { closeAction(for: $0) }?.title ?? "关闭会话"
        }
      } else if action == .newTerminal {
        menuItem.title = currentProject.map { "在「\($0.name)」新建终端" } ?? "选择目录并新建终端…"
      }
      if case .fontSize(.reset) = action {
        menuItem.title = "恢复默认字号（\(TerminalFont.standard.points) 磅）"
      }
      return canPerform(action)
    default:
      return false
    }
  }

  @objc private func runShortcut(_ sender: NSMenuItem) {
    guard let action = sender.representedObject as? WorkspaceShortcut.Action else { return }
    if action == .close, let target = auxiliaryCloseTarget(NSApp.keyWindow) {
      target.performClose(sender)
      return
    }
    perform(action)
  }

  private var defaultProfile: WorkspaceSnapshot.Profile? {
    WorkspacePresentation.defaultProfile(
      for: selectedSession?.agentKind, profiles: snapshotValue?.profiles ?? [],
      fallback: snapshotValue?.fallbackProfileID)
  }

  private func canPerform(_ action: WorkspaceShortcut.Action) -> Bool {
    // ⌘W belongs to the open panel even when it shares the terminal's window.
    let list = pickingProfile || panels.open[.activity] != nil || panels.open[.changes] != nil
    if action == .close,
      list || panels.open[.history] != nil || panels.open[.excerpt] != nil || !findBar.isHidden
    {
      return !isComposing && window.attachedSheet == nil
    }
    if list && action != .history && action != .find && action != .choosePreset { return false }
    let historyShortcut = action == .history || action == .reopenLatest
    guard window.attachedSheet == nil,
      window.isKeyWindow || (historyShortcut && historyHasKeyWindow)
    else { return false }
    guard
      workspace != nil || action == .companion
        || WorkspaceShortcut.viewMenu.contains(where: { $0.action == action })
    else { return false }
    switch action {
    case .companion:
      return hasVisibleCompanion && sidebarTarget == nil && sidebarState.canManage && !isComposing
        && terminal?.hasPendingInput != true && snapshotValue != nil
    case .find, .bottom: return canFind
    case .fontSize(let change):
      return terminal != nil && terminalFont.applying(change) != terminalFont
    case .newSession: return currentProject != nil && defaultProfile != nil
    case .newTerminal: return snapshotValue != nil
    case .choosePreset: return snapshotValue != nil && !isComposing
    case .select(let number):
      return !isComposing
        && WorkspacePresentation.numberedSession(number, in: visibleSessionIDs) != nil
    case .activity: return nextActivity != nil
    case .returnFromActivity: return canReturnFromActivity
    case .cycle: return !isComposing && !visibleSessionIDs.isEmpty
    case .close:
      return fileReading != nil || subcallDrawerHasFocus
        || selectedSession.flatMap { closeAction(for: $0) } != nil
    case .changes: return canOpenDirectoryPanel && selectedGitProject != nil
    case .reopenLatest: return canReopenLatest && !isComposing
    case .history: return !isComposing
    case .addProject, .sidebar, .shortcuts: return true
    }
  }

  @discardableResult
  func perform(_ action: WorkspaceShortcut.Action) -> Bool {
    guard canPerform(action) else { return false }
    switch action {
    case .companion: showCompanion()
    case .find: openFind()
    case .bottom:
      findBar.dismiss(restoreFocus: true)
      terminal?.scrollToBottom()
    case .newSession:
      if let project = currentProject, let profile = defaultProfile,
        let cwd = launchDirectory(for: project.id)
      {
        if localTools.unavailableReason(for: profile.agentKind) != nil {
          showProfiles(for: project.id, cwd: cwd)
        } else {
          createSession(project: project.id, cwd: cwd, profile: profile.id)
        }
      }
    case .fontSize(let change): changeTerminalFontSize(change)
    case .newTerminal: newTerminal(in: currentProject?.id)
    case .choosePreset: showProfiles(for: currentProject?.id)
    case .select(let number):
      if let id = WorkspacePresentation.numberedSession(number, in: visibleSessionIDs) {
        selectSession(id)
      }
    case .activity: jumpToActivity()
    case .returnFromActivity: returnFromActivity()
    case .cycle(let offset):
      if let id = WorkspacePresentation.cycle(visibleSessionIDs, from: selection, by: offset) {
        selectSession(id)
      }
    case .close:
      if pickingProfile {
        closePicker()
      } else if panels.open[.excerpt] != nil {
        panels.close(.excerpt)
      } else if panels.open[.history] != nil {
        panels.close(.history)
      } else if !findBar.isHidden {
        findBar.dismiss(restoreFocus: true)
      } else if panels.open[.changes] != nil {
        panels.close(.changes)
      } else if panels.open[.activity] != nil {
        panels.close(.activity)
      } else if fileReading != nil {
        closeFile(returnToList: true)
      } else if subcallDrawerHasFocus {
        _ = dismissFocusedSubcallDrawer()
      } else {
        closeSelectedSession(nil)
      }
    case .changes:
      if let project = selectedGitProject { openChanges(project.id) }
    case .history: openHistory()
    case .reopenLatest: reopenSession(nil)
    case .addProject: addProject(nil)
    case .sidebar: toggleSidebar(nil)
    case .shortcuts: toggleShortcutGuide()
    }
    return true
  }
}
