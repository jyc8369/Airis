// swift-tools-version: 6.0
import PackageDescription

let package = Package(
    name: "AirisCore",
    platforms: [.iOS(.v18), .macOS(.v14)],
    products: [.library(name: "AirisCore", targets: ["AirisCore"])],
    targets: [
        .target(name: "AirisCore"),
        .testTarget(name: "AirisCoreTests", dependencies: ["AirisCore"]),
    ],
    swiftLanguageModes: [.v5]
)
