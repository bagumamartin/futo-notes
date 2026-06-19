import Foundation
import Testing
@testable import FutoNotesNative

// VaultImages.save(data:preferredExtension:root:now:) is the image-write seam:
// it persists picked bytes into the vault under a generated, collision-free
// filename "image-<yyyyMMdd-HHmmss>[-n].<ext>" and coerces any extension outside
// the shared image allow-list to "jpg" (the pickers only ever hand us known
// formats, so this is belt-and-suspenders). CONC-3 added the `root` + `now`
// default args precisely so this behavior is testable WITHOUT a live vault or a
// real clock: injecting a temp `root` isolates the write, and a fixed `now`
// pins the timestamp base so two saves provably collide and exercise the `-n`
// uniqueness loop. These tests drive all three observable contracts —
// unknown-ext coercion, allowed-ext preservation, and the same-`now` collision
// suffix — deterministically.
//
// `.imageAllowList` is declared once per bundle in VaultImagesTests.swift; this
// suite references the SAME tag and must NOT redeclare it (a second
// `@Tag static var imageAllowList` in the same bundle is a redeclaration error).

// `VaultImages.save` is a `nonisolated static async` func returning a Sendable
// `String?`, so a plain (non-`@MainActor`) suite can `await` it directly. A
// fresh temp directory is created per instance and torn down in `deinit`, so the
// random/parallel suite execution Swift Testing uses can't leak files between
// tests or into the user's real vault.
@Suite(.tags(.imageAllowList))
final class VaultImagesSaveTests {
    /// Per-test sandbox root, injected into `save(root:)` so writes never touch
    /// the real vault and each test gets a clean directory regardless of order.
    let root: URL

    init() {
        root = FileManager.default.temporaryDirectory
            .appendingPathComponent("VaultImagesSaveTests-\(UUID().uuidString)", isDirectory: true)
    }

    deinit {
        try? FileManager.default.removeItem(at: root)
    }

    /// An extension outside the shared image allow-list (here "tiff") is coerced
    /// to "jpg" — the saved filename must end in ".jpg", never ".tiff".
    @Test func unknownExtensionCoercedToJpg() async throws {
        let name = try #require(
            await VaultImages.save(
                data: Data([0x01, 0x02, 0x03]),
                preferredExtension: "tiff",
                root: root,
                now: Date(timeIntervalSince1970: 1_700_000_000)))
        #expect(name.hasSuffix(".jpg"))
        #expect(name.hasSuffix(".tiff") == false)
        // The file is actually written under the coerced name.
        #expect(FileManager.default.fileExists(atPath: root.appendingPathComponent(name).path))
    }

    /// An allowed extension is preserved verbatim (lowercased) — "png" stays
    /// ".png" rather than being coerced to ".jpg".
    @Test(arguments: ["png", "gif", "webp", "heic"])
    func allowedExtensionPreserved(ext: String) async throws {
        let name = try #require(
            await VaultImages.save(
                data: Data([0xFF]),
                preferredExtension: ext,
                root: root,
                now: Date(timeIntervalSince1970: 1_700_000_100)))
        #expect(name.hasSuffix(".\(ext)"))
    }

    /// A mixed-case allowed extension is lowercased, not coerced: "PNG" → ".png".
    @Test func allowedExtensionLowercased() async throws {
        let name = try #require(
            await VaultImages.save(
                data: Data([0xFF]),
                preferredExtension: "PNG",
                root: root,
                now: Date(timeIntervalSince1970: 1_700_000_200)))
        #expect(name.hasSuffix(".png"))
    }

    /// Two saves at the SAME `now` collide on the timestamp base, so the second
    /// must gain the `-2` suffix: "image-...jpg" then "image-...-2.jpg". This is
    /// the uniqueness loop the fixed-clock seam exists to pin. Both files must
    /// survive (no overwrite), and the names must differ.
    @Test func sameTimestampCollisionGetsSuffix() async throws {
        let now = Date(timeIntervalSince1970: 1_700_000_300)
        let first = try #require(
            await VaultImages.save(
                data: Data([0x0A]), preferredExtension: "jpg", root: root, now: now))
        let second = try #require(
            await VaultImages.save(
                data: Data([0x0B]), preferredExtension: "jpg", root: root, now: now))

        // Both names share the generated "image-" prefix and the .jpg extension;
        // the timestamp body is left intact (its exact digits depend on the
        // device timezone, so we never assert against them directly).
        #expect(first.hasPrefix("image-"))
        #expect(first.hasSuffix(".jpg"))
        // The second save collides on the same base and is disambiguated by the
        // uniqueness loop: it is `first` with the .jpg extension (a substring
        // that only ever appears once, as the trailing extension) replaced by
        // "-2.jpg" — i.e. "image-….jpg" → "image-…-2.jpg".
        #expect(second == first.replacingOccurrences(of: ".jpg", with: "-2.jpg"))
        #expect(second != first)
        // Both writes landed — the collision loop did not overwrite the first.
        let fm = FileManager.default
        #expect(fm.fileExists(atPath: root.appendingPathComponent(first).path))
        #expect(fm.fileExists(atPath: root.appendingPathComponent(second).path))
    }
}
