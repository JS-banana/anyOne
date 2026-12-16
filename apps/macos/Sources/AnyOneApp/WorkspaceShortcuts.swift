import AppKit

struct WorkspaceShortcut {
  enum Action: Equatable {
    case newSession, newTerminal, choosePreset
    case fontSize(TerminalFont.Change)
    case activity, returnFromActivity, find, bottom
    case select(Int)
    case cycle(Int)
    case close, addProject, sidebar, changes, history, reopenLatest, shortcuts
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
    Self(action: .changes, title: "查看项目根目录改动", key: "o"),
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

  private static let all = sessionMenu + numbered + projectMenu + viewMenu + [guide]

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

@MainActor
class WorkspaceWindow: NSWindow {
  var instance: WorkspaceInstance = .standard
  var handleShortcut: ((WorkspaceShortcut.Action) -> Bool)?
  var handleLogEscape: (() -> Bool)?
  var dismissGuide: (() -> Void)?
  private(set) var lastTerminalInput = -Double.infinity
  var onWorkspaceInteraction: (() -> Void)?
  func noteWorkspaceInteraction() {
    lastTerminalInput = CACurrentMediaTime()
    onWorkspaceInteraction?()
  }
  var handlePopoverKey: ((NSEvent) -> Bool)?
  // A transient panel can close on key-down. Its repeats and matching
  // release still belong to that gesture, even after the terminal takes focus.
  private var popoverKeys = Set<UInt16>()
  // The field editor owns the entire press, even when the IME handles
  // key-down and the terminal becomes first responder before key-up.
  private var editorKeys = Set<UInt16>()

  func holdPopoverKey(_ code: UInt16) { popoverKeys.insert(code) }

  override func sendEvent(_ event: NSEvent) {
    if event.type == .keyUp {
      let fromEditor = editorKeys.remove(event.keyCode) != nil
      if popoverKeys.remove(event.keyCode) != nil || (fromEditor && firstResponder is TerminalView)
      {
        return
      }
    } else if event.type == .keyDown {
      if event.isARepeat {
        if popoverKeys.contains(event.keyCode)
          || (firstResponder is TerminalView && editorKeys.contains(event.keyCode))
        {
          return
        }
      } else {
        // The previous release may have gone to another window.
        popoverKeys.remove(event.keyCode)
        if (firstResponder as? NSTextView)?.isFieldEditor == true {
          editorKeys.insert(event.keyCode)
        } else {
          editorKeys.remove(event.keyCode)
        }
      }
    }
    if event.type == .scrollWheel || event.type == .leftMouseDragged
      || (event.type == .keyDown && firstResponder is TerminalView)
    {
      noteWorkspaceInteraction()
    }
    switch event.type {
    case .keyDown, .leftMouseDown, .rightMouseDown, .scrollWheel: dismissGuide?()
    default: break
    }
    if event.type == .keyDown, attachedSheet == nil, handlePopoverKey?(event) == true { return }
    if event.type == .keyDown, event.keyCode == 53, attachedSheet == nil,
      event.modifierFlags.intersection([.command, .control, .shift, .option]).isEmpty,
      handleLogEscape?() == true
    {
      return
    }
    super.sendEvent(event)
  }

  override func performKeyEquivalent(with event: NSEvent) -> Bool {
    if event.type == .keyDown, let key = event.charactersIgnoringModifiers,
      let action = WorkspaceShortcut.action(key: key, modifiers: event.modifierFlags),
      handleShortcut?(action) == true
    {
      return true
    }
    return super.performKeyEquivalent(with: event)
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
    return [menuItem(sessions), menuItem(projects), display, menuItem(help)]
  }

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
        menuItem.title =
          pickingProfile
          ? "关闭启动面板" : selectedSession.flatMap { closeAction(for: $0) }?.title ?? "关闭会话"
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
      for: selectedSession?.agentKind, profiles: snapshotValue?.profiles ?? [])
  }

  private func canPerform(_ action: WorkspaceShortcut.Action) -> Bool {
    if pickingProfile { return action == .close }
    let historyShortcut = action == .history || action == .reopenLatest
    guard window.attachedSheet == nil,
      window.isKeyWindow || (historyShortcut && historyHasKeyWindow)
    else { return false }
    guard workspace != nil || WorkspaceShortcut.viewMenu.contains(where: { $0.action == action })
    else { return false }
    switch action {
    case .find, .bottom: return canFind
    case .fontSize(let change):
      return terminal != nil && terminalFont.applying(change) != terminalFont
    case .newSession: return currentProject != nil && defaultProfile != nil
    case .newTerminal: return snapshotValue != nil
    case .choosePreset: return currentProject != nil
    case .select(let number):
      return WorkspacePresentation.numberedSession(number, in: visibleSessionIDs) != nil
    case .activity: return nextActivity != nil
    case .returnFromActivity: return returnSession != nil && terminal?.hasMarkedText() != true
    case .cycle: return !visibleSessionIDs.isEmpty
    case .close:
      return selectedSession.flatMap { closeAction(for: $0) } != nil
    case .changes: return canOpenDirectoryPanel && selectedGitProject != nil
    case .reopenLatest: return canReopenLatest
    case .history: return true
    case .addProject, .sidebar, .shortcuts: return true
    }
  }

  @discardableResult
  func perform(_ action: WorkspaceShortcut.Action) -> Bool {
    guard canPerform(action) else { return false }
    switch action {
    case .find: openFind()
    case .bottom:
      findBar.dismiss(restoreFocus: true)
      terminal?.scrollToBottom()
    case .newSession:
      if let project = currentProject, let profile = defaultProfile {
        createSession(project: project.id, profile: profile.id)
      }
    case .fontSize(let change): changeTerminalFontSize(change)
    case .newTerminal: newTerminal(in: currentProject?.id)
    case .choosePreset:
      if let project = currentProject { showProfiles(for: project.id) }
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
      if pickingProfile { closePicker() } else { closeSelectedSession(nil) }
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
