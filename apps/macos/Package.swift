// swift-tools-version: 6.0

import PackageDescription

let coreArchive = Context.packageDirectory + "/../../target/release/libanyone_core.a"

let package = Package(
  name: "anyOne",
  platforms: [.macOS(.v14)],
  targets: [
    .systemLibrary(name: "CAnyoneCore"),
    .target(
      name: "AnyOneApp",
      dependencies: ["CAnyoneCore"],
      resources: [.process("Terminal.metal"), .process("Marks.xcassets")],
      linkerSettings: [.unsafeFlags([coreArchive]), .linkedLibrary("sqlite3")]
    ),
    .executableTarget(name: "anyOne", dependencies: ["AnyOneApp"]),
    .testTarget(name: "AnyOneAppTests", dependencies: ["AnyOneApp", "CAnyoneCore"]),
  ],
  swiftLanguageModes: [.v6]
)
