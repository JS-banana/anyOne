// Compare two directories of offscreen PNGs by decoded pixels.
//
//   swift scripts/compare-snapshots.swift <before-dir> <after-dir>
//
// Exits 1 when any image differs outside a registered dynamic region, or when
// an image exists on one side only. Differences inside a registered region are
// listed separately so they stay visible.
import AppKit

/// A change seen between runs of the same build. A difference counts as known
/// only when every changed pixel lies in `allowed`, the number of changed
/// pixels in `signature` matches what was measured, and no channel moves by
/// more than `maxDelta`.
struct Region {
  let name: String
  let applies: (String) -> Bool
  /// Whether pixel (x, y) of an image `width` pixels wide may change in `file`.
  let allowed: (_ file: String, _ x: Int, _ y: Int, _ width: Int) -> Bool
  /// Pixels that carry the change itself, and how many of them change.
  let signature: (_ x: Int) -> Bool
  let pixels: ClosedRange<Int>
  let maxDelta: Int
}

// Seen 2026-12-17: the settings window sidebar renders its primary-colored
// labels and symbols in one of two tints up to 15 levels apart, 15,595 to
// 16,028 sidebar pixels per image. On the appearance page the theme checkmark
// follows it, and on the preset pages two pixels at the list edge. The tint
// changes over time, even midway through one run of the same build; likely
// sidebar vibrancy following the desktop. Recoloring a flat area changes far
// more pixels, and a small isolated change lacks the sidebar signature.
let sidebar = 368  // the 184 pt sidebar at 2x
let presetPages = [
  "settings.png", "settings-error.png", "settings-long.png", "settings-profiles-narrow.png",
]
let regions = [
  Region(
    name: "settings sidebar tint", applies: { $0.contains("-settings") },
    allowed: { file, x, y, width in
      if x < sidebar { return true }
      if file.contains("-settings-appearance") {
        return ((width - 588)...(width - 575)).contains(x) && (346...359).contains(y)
      }
      if presetPages.contains(where: { file.hasSuffix($0) }) {
        return (420...426).contains(x) && (580...587).contains(y)
      }
      return false
    },
    signature: { $0 < sidebar }, pixels: 15_000...17_000, maxDelta: 16)
]

struct Pixels {
  let width: Int
  let height: Int
  let bytes: [UInt8]

  init?(_ url: URL) {
    guard let image = NSImage(contentsOf: url),
      let cg = image.cgImage(forProposedRect: nil, context: nil, hints: nil)
    else { return nil }
    let (width, height) = (cg.width, cg.height)
    var bytes = [UInt8](repeating: 0, count: width * height * 4)
    let drawn = bytes.withUnsafeMutableBytes { buffer -> Bool in
      guard
        let context = CGContext(
          data: buffer.baseAddress, width: width, height: height, bitsPerComponent: 8,
          bytesPerRow: width * 4, space: CGColorSpace(name: CGColorSpace.sRGB)!,
          bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
      else { return false }
      context.draw(cg, in: CGRect(x: 0, y: 0, width: width, height: height))
      return true
    }
    guard drawn else { return nil }
    (self.width, self.height, self.bytes) = (width, height, bytes)
  }
}

let arguments = CommandLine.arguments.dropFirst()
guard arguments.count == 2 else {
  FileHandle.standardError.write(
    Data("usage: compare-snapshots.swift <before-dir> <after-dir>\n".utf8))
  exit(2)
}
let before = URL(filePath: arguments.first!, directoryHint: .isDirectory)
let after = URL(filePath: arguments.last!, directoryHint: .isDirectory)
func pngs(_ directory: URL) -> Set<String> {
  guard let names = try? FileManager.default.contentsOfDirectory(atPath: directory.path) else {
    FileHandle.standardError.write(Data("cannot read \(directory.path)\n".utf8))
    exit(2)
  }
  return Set(names.filter { $0.lowercased().hasSuffix(".png") })
}
let left = pngs(before)
let right = pngs(after)
guard !left.isEmpty || !right.isEmpty else {
  FileHandle.standardError.write(Data("no PNG files to compare\n".utf8))
  exit(1)
}
var failed = false
for name in left.symmetricDifference(right).sorted() {
  print("only in \(left.contains(name) ? "before" : "after"): \(name)")
  failed = true
}
var identical = 0
for name in left.intersection(right).sorted() {
  guard let a = Pixels(before.appending(path: name)), let b = Pixels(after.appending(path: name))
  else {
    print("unreadable: \(name)")
    failed = true
    continue
  }
  guard a.width == b.width, a.height == b.height else {
    print("size: \(name) \(a.width)x\(a.height) → \(b.width)x\(b.height)")
    failed = true
    continue
  }
  var count = 0
  var outside = [Int](repeating: 0, count: regions.count)
  var marked = [Int](repeating: 0, count: regions.count)
  var delta = 0
  var (minX, minY, maxX, maxY) = (Int.max, Int.max, -1, -1)
  let row = a.width * 4
  a.bytes.withUnsafeBytes { pa in
    b.bytes.withUnsafeBytes { pb in
      for y in 0..<a.height
      where memcmp(pa.baseAddress! + y * row, pb.baseAddress! + y * row, row) != 0 {
        for x in 0..<a.width {
          let i = y * row + x * 4
          var d = 0
          for c in 0..<4 { d = max(d, abs(Int(pa[i + c]) - Int(pb[i + c]))) }
          guard d > 0 else { continue }
          count += 1
          for (index, region) in regions.enumerated() {
            if !region.allowed(name, x, y, a.width) { outside[index] += 1 }
            if region.signature(x) { marked[index] += 1 }
          }
          delta = max(delta, d)
          (minX, minY, maxX, maxY) = (min(minX, x), min(minY, y), max(maxX, x), max(maxY, y))
        }
      }
    }
  }
  if count == 0 {
    identical += 1
    continue
  }
  let summary = "\(name): \(count) px, box x \(minX)-\(maxX) y \(minY)-\(maxY), max delta \(delta)"
  if let index = regions.indices.first(where: {
    regions[$0].applies(name) && outside[$0] == 0 && regions[$0].pixels.contains(marked[$0])
      && delta <= regions[$0].maxDelta
  }) {
    let region = regions[index]
    print("known (\(region.name)): \(summary)")
  } else {
    print("differs: \(summary)")
    failed = true
  }
}
print("\(identical) of \(left.union(right).count) identical")
exit(failed ? 1 : 0)
