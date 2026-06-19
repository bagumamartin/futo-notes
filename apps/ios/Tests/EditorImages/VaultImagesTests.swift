import Testing
@testable import FutoNotesNative

// VaultImages.mimeType is the serve allow-list / security gate for the
// futo-asset:// scheme: it returns a concrete Content-Type only for the
// extensions in `futoImageExtensions` (a hand-copied lockstep mirror of
// IMAGE_EXTENSIONS in @futo-notes/shared) and nil for everything else, which
// is exactly what FutoAssetSchemeHandler.validatedFilename keys its accept/
// reject decision off of. These tests pin that mapping AND the full allowed
// extension set so a silent drift of the copied list fails loudly here rather
// than silently changing what the app will serve.
//
// `futoImageExtensions` is file-private in EditorImages.swift, so the set-parity
// guard reconstructs the served set through the public mimeType(for:) gate
// (the one observable surface of that list) rather than reaching into it.

extension Tag {
    /// Image serve allow-list / save-coercion coverage. Declared here (TEST-2 is
    /// the canonical first user); TEST-8's VaultImagesSaveTests references the
    /// SAME tag — it must NOT redeclare it (a second `@Tag static var
    /// imageAllowList` in the same bundle is a redeclaration error).
    @Tag static var imageAllowList: Self
}

@Suite(.tags(.imageAllowList))
struct VaultImagesTests {
    /// Every allowed extension → its concrete Content-Type, including case
    /// variants (the gate lowercases the extension) and double-dotted names
    /// (only the final path-extension component is considered).
    @Test(arguments: [
        ("photo.jpg", "image/jpeg"),
        ("photo.jpeg", "image/jpeg"),
        ("Photo.JPEG", "image/jpeg"),
        ("photo.png", "image/png"),
        ("photo.PNG", "image/png"),
        ("anim.gif", "image/gif"),
        ("pic.webp", "image/webp"),
        ("vector.svg", "image/svg+xml"),
        ("old.bmp", "image/bmp"),
        ("fav.ico", "image/x-icon"),
        ("modern.avif", "image/avif"),
        ("shot.heic", "image/heic"),
        ("a.b.heic", "image/heic"),           // double-dotted → uses last component
        ("SHOT.HEIC", "image/heic"),
    ])
    func allowedExtensionsMapToMime(filename: String, expectedMime: String) {
        #expect(VaultImages.mimeType(for: filename) == expectedMime)
    }

    /// Anything outside the allow-list (other file types, no extension, empty)
    /// must be rejected with nil so the scheme handler refuses to serve it.
    @Test(arguments: [
        "note.md",
        "archive.zip",
        "noext",
        "",
        "trailingdot.",
        "script.js",
        "page.html",
    ])
    func disallowedFilenamesReturnNil(filename: String) {
        #expect(VaultImages.mimeType(for: filename) == nil)
    }

    /// Pin the EXACT allowed extension set so a hand-edit of the file-private
    /// `futoImageExtensions` in EditorImages.swift (the lockstep copy of
    /// @futo-notes/shared IMAGE_EXTENSIONS) fails loudly. We can't read the
    /// private set, so we assert through the observable gate: every extension
    /// in the expected set must produce a non-nil mime, and a broad sweep of
    /// plausible-but-disallowed extensions must all be nil — together these pin
    /// the membership boundary. Dropping e.g. "heic" from the source set makes
    /// the served-set assertion fail (heic.served == false).
    @Test func allowListMembershipIsExact() {
        let expected: Set<String> = [
            "jpg", "jpeg", "png", "gif", "webp", "svg", "bmp", "ico", "avif", "heic",
        ]
        // Forward: every expected extension is served.
        for ext in expected {
            #expect(
                VaultImages.mimeType(for: "x.\(ext)") != nil,
                "expected '\(ext)' to be served (drifted out of futoImageExtensions?)")
        }
        // Reverse: a sweep of disallowed extensions must NOT be served, so the
        // set can't silently GROW past the pinned membership either.
        let disallowed: Set<String> = [
            "md", "zip", "js", "html", "txt", "pdf", "tiff", "tif", "raw",
            "mp4", "mov", "exe", "sh", "json", "css", "psd", "doc",
        ]
        #expect(expected.isDisjoint(with: disallowed))  // guard against typo overlap
        for ext in disallowed {
            #expect(
                VaultImages.mimeType(for: "x.\(ext)") == nil,
                "expected '\(ext)' to be rejected (crept into futoImageExtensions?)")
        }
    }
}
