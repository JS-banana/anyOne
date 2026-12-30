import Foundation

/// Coordinates are relative to the top left of the content view. Only the
/// currently visible columns are installed. Reserve the expanded *position*,
/// never a transparent hit area to the right or below.
struct LaunchPickerLayout: Equatable {
  static let row: CGFloat = 40
  static let head: CGFloat = 60
  static let foot: CGFloat = 34
  let origin: CGPoint
  let primary: CGFloat
  let options: CGFloat
  let height: CGFloat
  let optionsHeight: CGFloat
  let stacked: Bool

  init(
    viewport: CGRect = .init(x: 0, y: 0, width: 1353, height: 853),
    button: CGRect? = nil, rows: Int = 5
  ) {
    let rect = viewport.insetBy(dx: 10, dy: 9)
    let right = button.map { $0.maxX + 14 } ?? rect.minX
    let room = rect.maxX - right
    stacked = room < 448
    primary = min(289, max(1, stacked ? rect.width : max(244, floor(room * 0.54))))
    options = stacked ? primary : min(244, room - primary)
    let normal: CGFloat = rows == 0 ? 172 : rows > 5 ? 361 : 320
    let available = max(1, rect.height)
    let total = min(available, stacked && rows != 0 ? 514 : normal)
    height = stacked && rows != 0 ? min(normal, max(152, total - 210)) : total
    optionsHeight = stacked ? max(1, total - height) : height
    let fullWidth = primary + (stacked ? 0 : options)
    let x = button == nil ? rect.midX - fullWidth / 2 : right
    let y = button.map { $0.minY - 14 } ?? rect.minY + 43
    origin = CGPoint(
      x: max(rect.minX, min(x, rect.maxX - fullWidth)),
      y: max(rect.minY, min(y, rect.maxY - total)))
  }

  func frame(expanded: Bool) -> CGRect {
    CGRect(
      origin: origin,
      size: CGSize(
        width: primary + (expanded && !stacked ? options : 0),
        height: height + (expanded && stacked ? optionsHeight : 0)))
  }
}

/// A pointer crossing other rows on the way to the option pane gets a
/// longer grace period. Use an explicit instant so cancellation at the exact
/// boundary is testable without running an animation or sleeping in tests.
struct LaunchHover {
  enum Target: Equatable {
    case row(Int64)
    case options, gap, outside
  }
  enum Action: Equatable {
    case preview(Int64)
    case collapse
  }
  struct Pending: Equatable {
    let action: Action
    let deadline: ContinuousClock.Instant
  }
  private var previous: CGPoint?
  private var ignoredOrigin: CGPoint?
  private(set) var pending: Pending?

  mutating func pause(at point: CGPoint?) {
    ignoredOrigin = point ?? previous
    previous = nil
    pending = nil
  }

  mutating func move(
    _ target: Target, at location: CGPoint, expanded: Int64?, layout: LaunchPickerLayout,
    keyboardInOptions: Bool, now: ContinuousClock.Instant
  ) {
    if let origin = ignoredOrigin {
      guard hypot(location.x - origin.x, location.y - origin.y) > 7 else { return }
      ignoredOrigin = nil
    }
    let start = previous
    previous = location
    switch target {
    case .options, .gap: pending = nil
    case .outside:
      guard expanded != nil, !keyboardInOptions else {
        pending = nil
        return
      }
      if pending?.action != .collapse {
        pending = Pending(action: .collapse, deadline: now + .milliseconds(260))
      }
    case .row(let id):
      guard expanded != id else {
        pending = nil
        return
      }
      guard pending?.action != .preview(id) else { return }
      let crossing = start.map { headingToOptions(from: $0, to: location, layout: layout) } ?? false
      let delay = expanded == nil ? 155 : crossing ? 300 : 120
      pending = Pending(action: .preview(id), deadline: now + .milliseconds(delay))
    }
  }

  mutating func take(at now: ContinuousClock.Instant) -> Action? {
    guard let next = pending, now >= next.deadline else { return nil }
    pending = nil
    return next.action
  }

  private func headingToOptions(from start: CGPoint, to point: CGPoint, layout: LaunchPickerLayout)
    -> Bool
  {
    let dx = point.x - start.x
    let dy = point.y - start.y
    if layout.stacked {
      guard dy > 0 else { return false }
      let x = point.x + (layout.height - point.y) * dx / dy
      return (-24...layout.primary + 24).contains(x)
    }
    guard dx > 0 else { return false }
    let y = point.y + (layout.primary - point.x) * dy / dx
    return (-24...layout.height + 24).contains(y)
  }
}
