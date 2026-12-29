import AppKit
import Testing

@testable import AnyOneApp

struct CompanionSceneTests {
  @Test(arguments: [240, 300, 390, 420], [76, 88])
  func runAndStopKeepTheirPixelsAboveTheLamps(width: Int, height: Int) throws {
    let art = CompanionArtwork(size: CGSize(width: width, height: height), night: true)
    art.landscape()
    let background = art.pixels
    let camera = try #require(art.image())
    #expect(camera.width * 2 == width && camera.height * 2 == height)
    for i in 0...12 {
      let x = round(20 + Double(i) / 12 * (art.width - 40))
      let y = art.floorY(x)
      for direction in [-1.0, 1] {
        art.pixels = background
        art.character(x, facing: direction, time: Double(i) / 11, run: true)
        #expect(art.position.y == CGFloat(y * 2))
        #expect(art.footprint.minX >= 0 && art.footprint.maxX <= CGFloat(width))
        #expect(art.footprint.minY > 0)
        #expect(art.pixels != background)
        art.character(x, facing: direction, crouch: 3, eyes: .shut, tail: .lift)
        #expect(art.position.y == CGFloat(y * 2))
        for column in 0..<art.columns {
          let first = Int(art.floorY(Double(column))) + 1
          for row in first..<art.rows {
            let offset = row * art.columns + column
            if art.pixels[offset] != background[offset] {
              Issue.record("Lamp area touched at \(column), \(row)")
              return
            }
          }
        }
      }
    }
  }

  @Test func dayAndNightKeepTheSameSilhouetteAndEachPoseIsDistinct() {
    for dark in [true, false] {
      let art = CompanionArtwork(size: CGSize(width: 300, height: 88), night: dark)
      var poses = Set<[UInt32]>()
      for pose in CompanionArtwork.Pose.allCases {
        art.landscape()
        art.resting(pose, x: art.center)
        #expect(art.position == CGPoint(x: 150, y: 58))
        #expect(art.footprint.contains(CGPoint(x: 150, y: 52)))
        #expect(poses.insert(art.pixels).inserted)
      }
    }
  }

  @MainActor @Test(arguments: [1, 2])
  func nativeStageUsesWholePixelCells(scale: Int) throws {
    _ = NSApplication.shared
    let frame = NSRect(x: 0, y: 0, width: 300, height: 88)
    let window = NSWindow(
      contentRect: frame, styleMask: .borderless, backing: .buffered, defer: false)
    window.isReleasedWhenClosed = false
    defer { window.close() }
    let stage = CompanionView(frame: frame)
    window.contentView = stage
    stage.display(.waiting)
    stage.layoutSubtreeIfNeeded()
    let bitmap = try #require(
      NSBitmapImageRep(
        bitmapDataPlanes: nil, pixelsWide: 300 * scale,
        pixelsHigh: 88 * scale, bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true,
        isPlanar: false,
        colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0))
    bitmap.size = frame.size
    stage.cacheDisplay(in: stage.bounds, to: bitmap)
    let bytes = try #require(bitmap.bitmapData)
    let cell = 2 * scale
    let row = bitmap.bytesPerRow
    var colors = Set<UInt8>()
    for y in 0..<bitmap.pixelsHigh {
      for x in 0..<bitmap.pixelsWide {
        let sample = y * row + x * 4
        let origin = (y - y % cell) * row + (x - x % cell) * 4
        colors.insert(bytes[sample])
        if (0..<4).contains(where: { bytes[sample + $0] != bytes[origin + $0] }) {
          Issue.record("Unexpected interpolation at \(x), \(y)")
          return
        }
      }
    }
    #expect(colors.count > 10)
  }
}
