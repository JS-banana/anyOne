// swift-tools-version: 6.2

import PackageDescription

let rustTarget =
  Context.environment["ANYONE_RUST_TARGET"] ?? Context.packageDirectory + "/../../target"
let coreArchive = rustTarget + "/release/libanyone_core.a"
let warningsAsErrors: [SwiftSetting] = [.treatAllWarnings(as: .error)]

let package = Package(
  name: "anyOne",
  platforms: [.macOS(.v14)],
  targets: [
    .systemLibrary(name: "CAnyoneCore"),
    .target(
      name: "AnyOneApp",
      dependencies: ["CAnyoneCore"],
      resources: [.process("Terminal/Render/Terminal.metal"), .process("Marks.xcassets")],
      swiftSettings: warningsAsErrors,
      linkerSettings: [.unsafeFlags([coreArchive]), .linkedLibrary("sqlite3")]
    ),
    .executableTarget(name: "anyOne", dependencies: ["AnyOneApp"], swiftSettings: warningsAsErrors),
    .testTarget(
      name: "AnyOneAppTests", dependencies: ["AnyOneApp", "CAnyoneCore"],
      swiftSettings: warningsAsErrors),
  ],
  swiftLanguageModes: [.v6]
)
