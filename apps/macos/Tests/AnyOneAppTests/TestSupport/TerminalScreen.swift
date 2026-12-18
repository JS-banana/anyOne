import CAnyoneCore

func screenText(_ runtime: OpaquePointer, _ id: UInt64) -> String? {
  let screen = anyone_session_screen_text(runtime, id)
  defer { anyone_screen_text_free(screen) }
  guard screen.status == UInt32(AnyoneOk.rawValue) else { return nil }
  return String(
    decoding: UnsafeBufferPointer(start: screen.text.ptr, count: screen.text.len), as: UTF8.self)
}
