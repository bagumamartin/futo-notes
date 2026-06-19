import Testing
@testable import FutoNotesNative

// Thin BINDING-PARITY guard over the five FFI note-rule free functions the
// editor's rename / conflict-copy / list paths depend on — sanitizeTitle,
// makeId, splitId, extractTags, makePreview (crates/futo-notes-ffi/src/lib.rs
// :172-203, exported as Sources/Generated/futo_notes_ffi.swift free funcs).
//
// This is deliberately NOT a re-derivation of the Rust conformance corpus
// (tests/conformance/*.json + crates/futo-notes-model/tests/conformance.rs
// already lock the rule SEMANTICS bit-for-bit across TS↔Rust). The risk this
// suite covers is different and orthogonal: a UniFFI BINDING / string-encoding
// regression on the Swift side would sail through the Rust conformance suite
// yet still corrupt what the app actually computes. So we exercise the rules
// through the generated Swift surface with a handful of load-bearing cases —
// chiefly the "filename IS the title" invariant (sanitize strips fs-breaking
// chars but performs NO case-folding and NO dash/space transform), and the
// makeId↔splitId round-trip the rename path relies on.

extension Tag {
    /// FFI note-rule binding-parity coverage. Declared here (TEST-7 is the
    /// canonical user); no other suite in the bundle redeclares it.
    @Tag static var rules: Self
}

@Suite(.tags(.rules))
struct NoteRulesFfiTests {

    // ── sanitizeTitle ───────────────────────────────────────────────────
    // CRITICAL invariant: the filename IS the title. sanitizeTitle ONLY strips
    // filesystem-breaking characters (< > : " / \ | ? * and control chars) and
    // trims surrounding whitespace. It must NOT change case, must NOT turn
    // dashes into spaces (or vice-versa), and must NOT collapse internal spaces.

    /// Identity cases: titles with no fs-breaking chars survive byte-for-byte,
    /// proving no case-fold / no dash↔space transform.
    @Test(arguments: [
        "grocery list",            // internal space preserved, lowercase kept
        "Grocery List",            // mixed case preserved exactly
        "MEETING-NOTES",           // dash preserved, uppercase preserved
        "kebab-case-title",        // dashes NOT turned into spaces
        "snake_case_title",        // underscores preserved
        "café résumé",             // non-ASCII preserved
        "Q3 2026 Plan",            // digits + spaces preserved
        "a  b",                    // internal double-space NOT collapsed
    ])
    func sanitizeTitlePreservesNonForbiddenInput(title: String) {
        #expect(sanitizeTitle(title: title) == title)
    }

    /// Strip-and-trim cases: only the forbidden chars come out; the surviving
    /// characters keep their case and spacing.
    @Test(arguments: zip(
        [
            "  padded  ",               // leading/trailing whitespace trimmed
            "a/b",                       // path separator stripped
            "a\\b",                      // backslash stripped
            "what?",                     // '?' stripped
            "a:b|c",                     // ':' and '|' stripped
            "name<tag>",                 // '<' '>' stripped
            #"quote"here"#,             // '"' stripped
            "star*",                     // '*' stripped
        ],
        [
            "padded",
            "ab",
            "ab",
            "what",
            "abc",
            "nametag",
            "quotehere",
            "star",
        ]
    ))
    func sanitizeTitleStripsForbiddenCharsOnly(input: String, expected: String) {
        #expect(sanitizeTitle(title: input) == expected)
    }

    /// Empty / whitespace-only / all-forbidden / all-dots fall back to the
    /// canonical "Untitled" sentinel (FALLBACK_TITLE).
    @Test(arguments: [
        "",
        "   ",
        "///",
        "***",
        "...",
        "..",
    ])
    func sanitizeTitleFallsBackToUntitled(input: String) {
        #expect(sanitizeTitle(title: input) == "Untitled")
    }

    // ── makeId / splitId round-trip ─────────────────────────────────────
    // The rename / move paths compose an id from (folder, title) and split it
    // back apart; a binding regression there reorders or mis-encodes the
    // separator. We pin the composed id AND the round-trip.

    /// makeId composes "folder/title" (or bare title when folder empty), and
    /// splitId is its inverse for the already-sanitized leaf/folder.
    @Test(arguments: zip(
        // (folder, title) inputs
        [
            ("", "grocery list"),
            ("Work", "Meeting Notes"),
            ("Work/Projects", "Roadmap"),
        ],
        // expected composed id
        [
            "grocery list",
            "Work/Meeting Notes",
            "Work/Projects/Roadmap",
        ]
    ))
    func makeIdComposesFolderAndTitle(pair: (String, String), expectedId: String) {
        let id = makeId(folder: pair.0, title: pair.1)
        #expect(id == expectedId)

        // splitId is the inverse: folder is everything before the last '/',
        // the leaf is the title. (Bare title → empty folder.)
        let parts = splitId(id: id)
        let expectedFolder = pair.0.isEmpty ? "" : pair.0
        #expect(parts.folder == expectedFolder)
        #expect(parts.title == pair.1)
    }

    /// splitId on a folderless id yields an empty folder and the whole string
    /// as the leaf — the encoding the list/editor read back.
    @Test func splitIdFolderlessYieldsEmptyFolder() {
        let parts = splitId(id: "just a title")
        #expect(parts.folder == "")
        #expect(parts.title == "just a title")
    }

    // ── extractTags ─────────────────────────────────────────────────────
    // Bare tag names (no leading '#'), first-seen order. A '#' only opens a tag
    // at start-of-string or after whitespace, so a mid-word '#' is NOT a tag.
    // (Tags are lowercased by the rule; we feed lowercase input so this guard
    // stays a binding/encoding check rather than a case-rule re-derivation.)

    @Test(arguments: zip(
        [
            "#a #b text",          // two leading tags, trailing prose ignored
            "no tags here",         // none
            "word#notatag here",    // mid-word '#' is not a boundary → no tag
            "#dup text #dup",       // de-duplicated, first-seen order
            "#one #two #three",     // order preserved
        ],
        [
            ["a", "b"],
            [],
            [],
            ["dup"],
            ["one", "two", "three"],
        ]
    ))
    func extractTagsReturnsBareNames(content: String, expected: [String]) {
        #expect(extractTags(content: content) == expected)
    }

    // ── makePreview ─────────────────────────────────────────────────────
    // CR/LF/TAB collapse to single spaces, leading/trailing whitespace trimmed,
    // then the first ~100 code points. (Runs of regular spaces are preserved —
    // only CR/LF/TAB collapse.) We pin the newline-collapse behavior and the
    // 100-code-point cap rather than re-deriving the truncation×trim corpus.

    /// Newlines and tabs become single spaces; surrounding whitespace trimmed.
    @Test func makePreviewCollapsesNewlinesAndTabs() {
        #expect(makePreview(content: "  hello\nworld\ttab  ") == "hello world tab")
        #expect(makePreview(content: "line1\r\nline2") == "line1 line2")
    }

    /// A short, single-line note passes through unchanged.
    @Test func makePreviewShortContentUnchanged() {
        #expect(makePreview(content: "a quick note") == "a quick note")
    }

    /// The preview is capped at ~100 code points; a long body is truncated, a
    /// body under the cap is not.
    @Test func makePreviewCapsAtAround100CodePoints() {
        let long = String(repeating: "x", count: 250)
        let preview = makePreview(content: long)
        #expect(preview.count == 100)

        let short = String(repeating: "y", count: 40)
        #expect(makePreview(content: short).count == 40)
    }
}
