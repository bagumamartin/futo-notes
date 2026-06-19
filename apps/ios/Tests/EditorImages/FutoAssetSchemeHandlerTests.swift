import Testing
@testable import FutoNotesNative

// FutoAssetSchemeHandler.validatedFilename(forPath:) is the security-relevant
// path-traversal / allow-list guard for the futo-asset:// scheme: WebKit hands
// the handler a percent-DECODED `url.path` (e.g. futo-asset:///my%20pic.png →
// "/my pic.png"), and the guard must reject anything that escapes the flat
// vault root before any file read happens. It is a pure `static` seam (extracted
// by CONC-3) precisely so this gate can be exercised exhaustively WITHOUT
// standing up a WKWebView — these tests call it directly.
//
// Reject rules under test (in the order the seam applies them): drop the leading
// slash, then reject empty / any '/' (no subdirectories) / any '..' (traversal) /
// any extension not in the shared image allow-list. The decoded-traversal case
// ("..%2F..%2Fx.png") is the load-bearing regression: WebKit decodes the percent
// escapes before we ever see the path, so the literal "/../../x.png" the guard
// receives must still be rejected by the '/' + '..' checks.

extension Tag {
    /// Security-relevant guards (path traversal, allow-lists, keychain service
    /// separation). Declared here (TEST-3 is the canonical first user in this
    /// bundle); TEST-5's KeychainTests references the SAME tag and must NOT
    /// redeclare it — a second `@Tag static var security` in the same test
    /// bundle is a redeclaration error (cf. `.imageAllowList` in
    /// VaultImagesTests.swift).
    @Tag static var security: Self
}

// `validatedFilename(forPath:)` is a `static func` on the `@MainActor`
// `FutoAssetSchemeHandler`, so it inherits main-actor isolation (it is not
// marked `nonisolated`). Under complete strict concurrency a non-isolated test
// can't call it synchronously, so the suite is `@MainActor` — the tests run on
// the main actor and call the seam directly, no `await` needed.
@MainActor
@Suite(.tags(.security))
struct FutoAssetSchemeHandlerTests {
    /// Paths that must be rejected (nil). These are the values WebKit delivers
    /// in `url.path` — already percent-decoded — for each malicious or
    /// malformed request:
    ///   - "/../secret.png"   parent-directory traversal
    ///   - "/sub/dir/a.png"   subdirectory (only flat filenames are served)
    ///   - "/.."              bare traversal, no extension
    ///   - "/"                empty after dropping the leading slash
    ///   - "//a.png"          dropFirst leaves "/a.png" → still contains '/'
    ///   - "/note.md"         disallowed (non-image) extension
    @Test(arguments: [
        "/../secret.png",   // traversal via ..
        "/sub/dir/a.png",   // subdirectory — contains '/'
        "/..",              // bare traversal token, no extension
        "/",                // empty filename after dropFirst
        "//a.png",          // decoded leading-slash form → still contains '/'
        "/note.md",         // disallowed extension
    ])
    func rejectsTraversalAndDisallowed(path: String) {
        #expect(FutoAssetSchemeHandler.validatedFilename(forPath: path) == nil)
    }

    /// Regression: a percent-encoded traversal ("..%2F..%2Fx.png") is decoded by
    /// WebKit BEFORE the handler sees it, so `url.path` arrives as the literal
    /// "/../../x.png". The guard must reject it on the '/' (and '..') checks —
    /// the encoding buys an attacker nothing. We assert against the DECODED form
    /// the seam actually receives, which is the contract the production
    /// `webView(start:)` relies on.
    @Test func rejectsDecodedPercentEncodedTraversal() {
        // "..%2F..%2Fx.png" percent-decodes to "../../x.png"; WebKit prepends
        // the leading slash in url.path → "/../../x.png".
        #expect(FutoAssetSchemeHandler.validatedFilename(forPath: "/../../x.png") == nil)
        // Defense-in-depth: even a slash-less decoded form (the seam drops the
        // first char, leaving "./../x.png") still trips the '/' and '..' checks.
        #expect(FutoAssetSchemeHandler.validatedFilename(forPath: "../../x.png") == nil)
    }

    /// Valid flat image filenames: the guard returns the bare filename (leading
    /// slash dropped) unchanged — including spaces, which the decoder turns
    /// "%20" into and which are perfectly legal in a filename. Use `#require`
    /// so an unexpected nil stops the case immediately rather than crashing on a
    /// force-unwrap.
    @Test(arguments: zip(
        ["/photo.png", "/my pic.jpeg", "/x.heic"],
        ["photo.png", "my pic.jpeg", "x.heic"]
    ))
    func acceptsFlatImageFilenames(path: String, expected: String) throws {
        let filename = try #require(FutoAssetSchemeHandler.validatedFilename(forPath: path))
        #expect(filename == expected)
    }
}
