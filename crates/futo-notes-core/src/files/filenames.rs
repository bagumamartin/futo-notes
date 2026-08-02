use serde::{Deserialize, Serialize};
#[cfg(feature = "host")]
use unicode_normalization::UnicodeNormalization;

pub const MAX_TITLE_LENGTH: usize = 200;
pub const FALLBACK_TITLE: &str = "Untitled";

/// The visible (non-control) characters forbidden in a title. Locked to
/// [`forbidden_title_character`] by `forbidden_char_constants_match_the_rule`.
///
/// Consumed by the native title-spec generator (`scripts/gen-title-spec.ts`)
/// and by `packages/editor`, both through the wasm projection, so the list
/// exists exactly once.
pub const FORBIDDEN_TITLE_CHARS_VISIBLE: &str = "<>:\"/\\|?*";

/// Human-readable rendering of [`FORBIDDEN_TITLE_CHARS_VISIBLE`] for UI copy.
pub const FORBIDDEN_TITLE_CHARS_DISPLAY: &str = "< > : \" / \\ | ? *";

/// [`forbidden_title_character`] expressed as a JavaScript regex source, so
/// `packages/editor`'s `FORBIDDEN_CHARS_RE` is derived from this rule instead
/// of rebuilt from a hand-listed control-character range.
///
/// `\p{Cc}` (needs the `u` flag) is precisely Rust's `char::is_control()`:
/// Unicode general category Cc = U+0000–U+001F plus U+007F–U+009F.
pub const FORBIDDEN_TITLE_CHARS_PATTERN: &str = r#"[<>:"/\\|?*\p{Cc}]"#;

/// JavaScript flags required by [`FORBIDDEN_TITLE_CHARS_PATTERN`]: `g`lobal
/// (callers use it with `.replace()`) plus `u`nicode (for `\p{Cc}`).
pub const FORBIDDEN_TITLE_CHARS_FLAGS: &str = "gu";

const WINDOWS_RESERVED_NAMES: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// The [`WINDOWS_RESERVED_NAMES`] alternation as a JavaScript regex source
/// (no anchors, no group). Spelled out once here and asserted to be a
/// substring of [`IDENTITY_SAFE_TITLE_PATTERN`] by
/// `identity_safe_pattern_states_the_same_rule`, so the guard's device-name
/// branch and this list cannot drift apart unnoticed.
#[cfg(test)]
const WINDOWS_RESERVED_ALTERNATION: &str = "CON|PRN|AUX|NUL|COM[1-9]|LPT[1-9]";

/// A JavaScript regex source that matches a title ONLY IF both title rules
/// leave it completely alone: `sanitize_title(s) == s` **and**
/// `validate_title(s)` reports nothing.
///
/// This is a fast-path GUARD, published as data so the editor can skip the
/// language boundary on the common case without restating the rule. It is
/// deliberately CONSERVATIVE in one direction only: a title that matches is
/// provably untouched, a title that does not match may still be untouched and
/// simply pays for the real call. [`identity_safe_title`] is the same
/// predicate written in Rust and is what the tests below hold the pattern to;
/// `packages/editor/src/wasm/guards.test.ts` proves the JavaScript engine
/// agrees with it over the fixture corpus plus a seeded fuzz corpus.
///
/// Reading it left to right:
///   1. `(?!(?:CON|…)(?:\.|$))` — the stem is not a Windows device name, so
///      `sanitize_title` will not append `_`.
///   2. a first character that is neither forbidden, nor `.`, nor whitespace
///      (else `sanitize_title`'s `trim`/`trim_matches('.')` would bite, or
///      `validate_title` would report `leading_dots`/`empty`).
///   3. up to 198 more characters that are merely not forbidden.
///   4. a last character under the same restriction as the first.
///
/// Steps 2–4 also bound the length at 200 UTF-16 units, which is exactly what
/// `validate_title`'s `too_long` check counts.
///
/// NOTE the `u` flag is deliberately absent: without it a JavaScript quantifier
/// counts UTF-16 code units (matching `encode_utf16().count()`), and `\p{Cc}`
/// — which needs `u` — is spelled out as the two Cc ranges instead.
///
/// The one place the two spellings are not identical is whitespace, and it
/// falls the safe way: JavaScript's `\s` covers every Unicode `White_Space`
/// character this rule cares about PLUS U+FEFF, so a title bounded by a
/// byte-order mark is declined by the pattern and accepted by
/// [`identity_safe_title`]. Declining costs a call; admitting wrongly would
/// cost a wrong answer. (`\s` also omits U+0085, which the character class
/// already excludes as a C1 control.) `guards.test.ts` asserts both the
/// implication and that U+FEFF is the only disagreement.
pub const IDENTITY_SAFE_TITLE_PATTERN: &str = r#"^(?!(?:CON|PRN|AUX|NUL|COM[1-9]|LPT[1-9])(?:\.|$))[^<>:"/\\|?*\x00-\x1F\x7F-\x9F.\s](?:[^<>:"/\\|?*\x00-\x1F\x7F-\x9F]{0,198}[^<>:"/\\|?*\x00-\x1F\x7F-\x9F.\s])?$"#;

/// JavaScript flags for [`IDENTITY_SAFE_TITLE_PATTERN`]: `i` only, for the
/// device-name alternation. See the pattern's note on why `u` is absent.
pub const IDENTITY_SAFE_TITLE_FLAGS: &str = "i";

/// True when [`sanitize_title`] would hand `title` straight back.
///
/// Cheap and allocation-free, unlike running the rule and comparing: the
/// projection uses it to answer "nothing changed" without building a copy of
/// the title it would then have to copy across a language boundary.
/// `sanitize_identity_titles_survive_the_rule` proves the implication over
/// every Unicode scalar. Conservative in one direction only — `false` does not
/// mean the rule changes anything, just that it has to be run.
pub fn sanitize_title_is_identity(title: &str) -> bool {
    let mut chars = title.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    let last = chars.next_back().unwrap_or(first);
    let edge_ok = |c: char| !forbidden_title_character(c) && c != '.' && !c.is_whitespace();
    if !edge_ok(first) || !edge_ok(last) {
        return false;
    }
    if any_forbidden_title_character(chars.as_str(), title.is_ascii()) {
        return false;
    }
    !is_windows_reserved_name(title)
}

/// [`IDENTITY_SAFE_TITLE_PATTERN`] as a Rust predicate — the statement of the
/// guard that the tests can actually execute. Kept beside the pattern for the
/// same reason [`forbidden_title_character`] is kept beside
/// [`FORBIDDEN_TITLE_CHARS_PATTERN`].
///
/// It is [`sanitize_title_is_identity`] plus the one thing `validate_title`
/// checks that `sanitize_title` does not: the length cap.
pub fn identity_safe_title(title: &str) -> bool {
    sanitize_title_is_identity(title) && utf16_length(title, title.is_ascii()) <= MAX_TITLE_LENGTH
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilenameIssueKind {
    ForbiddenChars,
    LeadingDots,
    TrailingDots,
    TooLong,
    Empty,
    ReservedName,
    CaseCollision,
    DepthExceeded,
}

impl FilenameIssueKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::ForbiddenChars => "forbidden_chars",
            Self::LeadingDots => "leading_dots",
            Self::TrailingDots => "trailing_dots",
            Self::TooLong => "too_long",
            Self::Empty => "empty",
            Self::ReservedName => "reserved_name",
            Self::CaseCollision => "case_collision",
            Self::DepthExceeded => "depth_exceeded",
        }
    }
}

/// Every [`FilenameIssueKind`], in the order a projection indexes into. It
/// lets an issue cross a language boundary as one integer, with the names
/// spelled once — here, beside the enum they enumerate.
pub const FILENAME_ISSUE_KINDS: [FilenameIssueKind; 8] = [
    FilenameIssueKind::ForbiddenChars,
    FilenameIssueKind::LeadingDots,
    FilenameIssueKind::TrailingDots,
    FilenameIssueKind::TooLong,
    FilenameIssueKind::Empty,
    FilenameIssueKind::ReservedName,
    FilenameIssueKind::CaseCollision,
    FilenameIssueKind::DepthExceeded,
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilenameIssue {
    pub kind: FilenameIssueKind,
    pub message: String,
}

/// The case- and NFC-folded key two filenames collide under.
///
/// `host`-gated even though it is pure. Only the durable side ever folds two
/// names together — the store's unique-name search, the sync collision
/// resolver, parked-backup recovery — and NFC drags in ~27 KB of Unicode
/// tables the per-keystroke rule surface must never pay for. LTO already
/// drops both from `crates/futo-notes-wasm` today (the module is the same
/// size either way); the gate turns "the rule surface does not normalize"
/// from a link-time accident into a compile error.
#[cfg(feature = "host")]
pub fn collision_key(filename: &str) -> String {
    filename.nfc().collect::<String>().to_lowercase()
}

/// True when `left` and `right` differ only by case or Unicode normalization.
/// `host`-gated with [`collision_key`], which it is built on.
#[cfg(feature = "host")]
pub fn collides_but_differs(left: &str, right: &str) -> bool {
    left != right && collision_key(left) == collision_key(right)
}

/// `forbidden_title_character` over a whole title.
///
/// Same predicate, but a pure-ASCII title — the overwhelmingly common case —
/// is scanned as BYTES rather than decoded into characters, which is about
/// three times less work per character and matters because this runs on every
/// keystroke of a title that can be 200 characters long. `is_ascii` is itself
/// a word-at-a-time scan, so the probe is far cheaper than the decode it
/// avoids.
fn any_forbidden_title_character(title: &str, ascii: bool) -> bool {
    if ascii {
        return title
            .bytes()
            .any(|byte| forbidden_title_character(byte as char));
    }
    title.chars().any(forbidden_title_character)
}

/// Length in UTF-16 code units — the unit `MAX_TITLE_LENGTH` is measured in,
/// because that is what JavaScript and the native shells count. ASCII skips
/// the re-encode for the same reason as above.
fn utf16_length(title: &str, ascii: bool) -> usize {
    if ascii {
        return title.len();
    }
    title.encode_utf16().count()
}

fn forbidden_title_character(character: char) -> bool {
    matches!(
        character,
        '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'
    ) || character.is_control()
}

pub(super) fn forbidden_path_character(character: char) -> bool {
    matches!(character, '<' | '>' | ':' | '"' | '|' | '?' | '*') || character.is_control()
}

pub fn is_windows_reserved_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name);
    // Every reserved name is three or four ASCII characters, and
    // `only_ascii_can_spell_a_windows_reserved_name` proves exhaustively that
    // no non-ASCII character uppercases into the alphabet they are spelled
    // with. So a longer or non-ASCII stem cannot match, and neither case needs
    // Unicode case folding — which was ~34 KB of the wasm rule module and
    // ~400 ns on every long title. `ascii_reserved_check_matches_unicode_
    // uppercasing` pins the two against each other.
    if stem.len() > 4 || !stem.is_ascii() {
        return false;
    }
    WINDOWS_RESERVED_NAMES
        .iter()
        .any(|reserved| stem.eq_ignore_ascii_case(reserved))
}

pub fn sanitize_title(title: &str) -> String {
    let filtered = title
        .chars()
        .filter(|character| !forbidden_title_character(*character))
        .collect::<String>();
    let stripped = filtered.trim().trim_matches('.').trim();
    if stripped.is_empty() {
        return FALLBACK_TITLE.to_owned();
    }
    if !is_windows_reserved_name(stripped) {
        return stripped.to_owned();
    }
    match stripped.find('.') {
        Some(dot) => format!("{}_{}", &stripped[..dot], &stripped[dot..]),
        None => format!("{stripped}_"),
    }
}

/// Every issue kind [`validate_title`] can report. Published (with
/// [`title_issue`]) so a projection can carry the KIND across a language
/// boundary and rebuild the message from this catalog instead of shipping the
/// English strings twice.
pub const TITLE_ISSUE_KINDS: [FilenameIssueKind; 5] = [
    FilenameIssueKind::Empty,
    FilenameIssueKind::ForbiddenChars,
    FilenameIssueKind::LeadingDots,
    FilenameIssueKind::TrailingDots,
    FilenameIssueKind::TooLong,
];

/// The issue [`validate_title`] reports for `kind`. It is the ONLY way
/// `validate_title` builds an issue, so a catalog built from
/// [`TITLE_ISSUE_KINDS`] and the issues a caller actually receives are one
/// definition rather than two that have to be kept in step.
///
/// Kinds outside [`TITLE_ISSUE_KINDS`] belong to the folder rules, which
/// carry a context-dependent message (the offending name, the depth limit);
/// they get an empty message here and `title_issue_catalog_covers_the_rule`
/// pins that they are never reachable from a title.
/// The `too_long` message. A literal rather than a `format!` so reporting the
/// issue is one string copy instead of dragging integer formatting onto a
/// per-keystroke path (and into the wasm module). The `const` assertion below
/// is what keeps the number in it honest.
const TOO_LONG_MESSAGE: &str = "Title cannot exceed 200 characters";
const _: () = assert!(
    MAX_TITLE_LENGTH == 200,
    "TOO_LONG_MESSAGE spells the limit out; update it with MAX_TITLE_LENGTH"
);

pub fn title_issue(kind: FilenameIssueKind) -> FilenameIssue {
    let message = match kind {
        FilenameIssueKind::Empty => "Title cannot be empty".to_owned(),
        FilenameIssueKind::ForbiddenChars => {
            "That character can't be used in a note title".to_owned()
        }
        FilenameIssueKind::LeadingDots => "Title cannot start with a dot".to_owned(),
        FilenameIssueKind::TrailingDots => "Title cannot end with a dot".to_owned(),
        FilenameIssueKind::TooLong => TOO_LONG_MESSAGE.to_owned(),
        _ => String::new(),
    };
    FilenameIssue { kind, message }
}

pub fn validate_title(title: &str) -> Vec<FilenameIssue> {
    if title.trim().is_empty() {
        return vec![title_issue(FilenameIssueKind::Empty)];
    }

    let mut issues = Vec::new();
    let ascii = title.is_ascii();
    if any_forbidden_title_character(title, ascii) {
        issues.push(title_issue(FilenameIssueKind::ForbiddenChars));
    }
    if title.starts_with('.') {
        issues.push(title_issue(FilenameIssueKind::LeadingDots));
    }
    if title.ends_with('.') {
        issues.push(title_issue(FilenameIssueKind::TrailingDots));
    }
    if utf16_length(title, ascii) > MAX_TITLE_LENGTH {
        issues.push(title_issue(FilenameIssueKind::TooLong));
    }
    issues
}

pub fn is_valid_title(title: &str) -> bool {
    validate_title(title).is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_rules_match_the_public_cross_platform_contract() {
        assert_eq!(sanitize_title(" ..CON.md.. "), "CON_.md");
        assert_eq!(sanitize_title("<>..."), FALLBACK_TITLE);
        assert_eq!(sanitize_title("café 1.4"), "café 1.4");
        assert!(is_windows_reserved_name("lpt9.txt"));

        let kinds = validate_title(".bad<name>.")
            .into_iter()
            .map(|issue| issue.kind)
            .collect::<Vec<_>>();
        assert_eq!(
            kinds,
            vec![
                FilenameIssueKind::ForbiddenChars,
                FilenameIssueKind::LeadingDots,
                FilenameIssueKind::TrailingDots,
            ]
        );
        assert!(validate_title(&"😀".repeat(MAX_TITLE_LENGTH / 2)).is_empty());
        assert_eq!(
            validate_title(&"😀".repeat(MAX_TITLE_LENGTH / 2 + 1))[0].kind,
            FilenameIssueKind::TooLong
        );
    }

    /// The published constants and the predicate that actually decides are two
    /// statements of one rule, so pin them to each other over the whole
    /// Unicode range. `FORBIDDEN_TITLE_CHARS_PATTERN` is checked structurally
    /// (it is a JS regex, not runnable here); the TypeScript side proves it
    /// behaves the same via the conformance fixtures.
    #[test]
    fn forbidden_char_constants_match_the_rule() {
        for code in 0u32..=0x10FFFF {
            let Some(character) = char::from_u32(code) else {
                continue;
            };
            assert_eq!(
                forbidden_title_character(character),
                FORBIDDEN_TITLE_CHARS_VISIBLE.contains(character) || character.is_control(),
                "U+{code:04X}"
            );
        }
        // The JS pattern must list the same visible characters (backslash
        // escaped for the character class) and defer to `\p{Cc}` for controls.
        for character in FORBIDDEN_TITLE_CHARS_VISIBLE.chars() {
            assert!(
                FORBIDDEN_TITLE_CHARS_PATTERN.contains(character),
                "{character:?} missing from FORBIDDEN_TITLE_CHARS_PATTERN"
            );
        }
        assert!(FORBIDDEN_TITLE_CHARS_PATTERN.contains(r"\p{Cc}"));
        assert!(
            FORBIDDEN_TITLE_CHARS_FLAGS.contains('u'),
            "\\p{{Cc}} needs /u"
        );
        assert_eq!(
            FORBIDDEN_TITLE_CHARS_DISPLAY,
            FORBIDDEN_TITLE_CHARS_VISIBLE
                .chars()
                .map(String::from)
                .collect::<Vec<_>>()
                .join(" ")
        );
    }

    /// Every issue `validate_title` can hand back must come from the published
    /// catalog, or a projection that rebuilds messages from the catalog would
    /// hand the user a different string than a Rust caller gets.
    #[test]
    fn title_issue_catalog_covers_the_rule() {
        for kind in TITLE_ISSUE_KINDS {
            assert!(
                !title_issue(kind.clone()).message.is_empty(),
                "{kind:?} has no catalog message"
            );
        }
        for probe in identity_probe_corpus() {
            for issue in validate_title(&probe) {
                assert!(
                    TITLE_ISSUE_KINDS.contains(&issue.kind),
                    "{:?} is outside TITLE_ISSUE_KINDS ({probe:?})",
                    issue.kind
                );
                assert_eq!(
                    issue,
                    title_issue(issue.kind.clone()),
                    "issue for {probe:?} is not the catalog's"
                );
            }
        }
    }

    /// Deterministic probe corpus: every interesting title shape crossed with
    /// the characters the rules care about. Shared by the catalog and
    /// identity-guard tests below.
    fn identity_probe_corpus() -> Vec<String> {
        // One representative per equivalence class the rules distinguish,
        // plus a few that only length or device-name handling reaches.
        let pieces = [
            "a", ".", " ", "\u{a0}", "\u{3000}", "\u{85}", "\u{feff}", "<", "*", "\\", "\u{0}",
            "\u{7f}", "\u{9f}", "é", "🎉", "CON", "con", "COM1", "lpt9", "CONSOLE", "-", "_", "0",
            "\t", "\n",
        ];
        let mut out = Vec::new();
        for a in pieces {
            out.push(a.to_string());
            for b in pieces {
                out.push(format!("{a}{b}"));
                out.push(format!("{a}note{b}"));
                out.push(format!("{a}{b}note"));
                out.push(format!("note{a}{b}"));
            }
        }
        out.push(String::new());
        out.push("a".repeat(MAX_TITLE_LENGTH));
        out.push("a".repeat(MAX_TITLE_LENGTH + 1));
        out.push("🎉".repeat(MAX_TITLE_LENGTH / 2));
        out.push("🎉".repeat(MAX_TITLE_LENGTH / 2 + 1));
        out.push(format!("a{}a", "🎉".repeat(MAX_TITLE_LENGTH / 2 - 1)));
        out
    }

    /// SOUNDNESS of the editor's fast-path guard: whenever
    /// `identity_safe_title` says yes, BOTH title rules must be no-ops.
    /// Exhaustive over every single character, over that character embedded at
    /// each edge and in the middle of a word, and over the shape corpus. The
    /// converse is deliberately not asserted — the guard is allowed to say no
    /// about a title the rules would have left alone.
    #[test]
    fn identity_safe_titles_are_untouched_by_both_title_rules() {
        let check = |title: &str| {
            if identity_safe_title(title) {
                assert_eq!(
                    sanitize_title(title),
                    title,
                    "guard admitted a title sanitize_title rewrites: {title:?}"
                );
                assert!(
                    validate_title(title).is_empty(),
                    "guard admitted a title validate_title rejects: {title:?} -> {:?}",
                    validate_title(title)
                );
            }
        };
        for code in 0u32..=0x10FFFF {
            let Some(character) = char::from_u32(code) else {
                continue;
            };
            let mut buffer = [0u8; 4];
            let c = &*character.encode_utf8(&mut buffer);
            check(c);
            check(&format!("{c}note"));
            check(&format!("note{c}"));
            check(&format!("no{c}te"));
            check(&format!("CO{c}"));
        }
        for probe in identity_probe_corpus() {
            check(&probe);
        }
    }

    /// The cheaper half of the guard, used by the wasm projection to answer
    /// "sanitize changed nothing" without allocating: whenever it says yes,
    /// `sanitize_title` must be the identity. Same exhaustive sweep.
    #[test]
    fn sanitize_identity_titles_survive_the_rule() {
        let check = |title: &str| {
            if sanitize_title_is_identity(title) {
                assert_eq!(
                    sanitize_title(title),
                    title,
                    "guard admitted a title sanitize_title rewrites: {title:?}"
                );
            }
        };
        for code in 0u32..=0x10FFFF {
            let Some(character) = char::from_u32(code) else {
                continue;
            };
            let mut buffer = [0u8; 4];
            let c = &*character.encode_utf8(&mut buffer);
            check(c);
            check(&format!("{c}note"));
            check(&format!("note{c}"));
            check(&format!("no{c}te"));
            check(&format!("CO{c}"));
        }
        for probe in identity_probe_corpus() {
            check(&probe);
        }
        // The two differ on exactly one thing: the length cap.
        let long = "a".repeat(MAX_TITLE_LENGTH + 1);
        assert!(sanitize_title_is_identity(&long));
        assert!(!identity_safe_title(&long));
    }

    /// The guard's JavaScript spelling is checked structurally here (it is a
    /// regex source, not runnable in Rust); `packages/editor`'s
    /// `guards.test.ts` runs it against `identity_safe_title` itself over the
    /// fixtures and a seeded fuzz corpus.
    #[test]
    fn identity_safe_pattern_states_the_same_rule() {
        assert!(IDENTITY_SAFE_TITLE_PATTERN.contains(WINDOWS_RESERVED_ALTERNATION));
        for character in FORBIDDEN_TITLE_CHARS_VISIBLE.chars() {
            assert!(
                IDENTITY_SAFE_TITLE_PATTERN.contains(character),
                "{character:?} missing from IDENTITY_SAFE_TITLE_PATTERN"
            );
        }
        // Cc spelled out as ranges, because the pattern cannot use `\p{Cc}`
        // without the `u` flag it deliberately omits.
        assert!(IDENTITY_SAFE_TITLE_PATTERN.contains(r"\x00-\x1F\x7F-\x9F"));
        assert!(
            !IDENTITY_SAFE_TITLE_FLAGS.contains('u'),
            "{{n,m}} must count UTF-16 units"
        );
        assert!(
            IDENTITY_SAFE_TITLE_FLAGS.contains('i'),
            "device names fold case"
        );
        // The interior quantifier plus the two mandatory edge characters is
        // exactly the length `validate_title` allows.
        assert!(IDENTITY_SAFE_TITLE_PATTERN.contains(&format!("{{0,{}}}", MAX_TITLE_LENGTH - 2)));
    }

    /// The guard's device-name lookahead is an ASCII, case-insensitive
    /// alternation, while the rule uppercases with full Unicode. That is only
    /// equivalent because no non-ASCII character uppercases into the alphabet
    /// the reserved names are spelled with — so no reserved stem can contain
    /// one. Exhaustive over the whole Unicode range.
    #[test]
    fn only_ascii_can_spell_a_windows_reserved_name() {
        let alphabet: Vec<char> = WINDOWS_RESERVED_NAMES
            .iter()
            .flat_map(|name| name.chars())
            .collect();
        for code in 0u32..=0x10FFFF {
            let Some(character) = char::from_u32(code) else {
                continue;
            };
            if character.is_ascii() {
                continue;
            }
            let upper: String = character.to_uppercase().collect();
            assert!(
                !upper.chars().all(|c| alphabet.contains(&c)),
                "U+{code:04X} uppercases to {upper:?}, inside the reserved alphabet"
            );
        }
    }

    /// The ASCII shortcut in `is_windows_reserved_name` has to agree with the
    /// Unicode uppercasing it replaced, everywhere. Exhaustive over single
    /// characters and over each one embedded in a name-shaped string, plus
    /// every reserved name in mixed case with and without extensions.
    #[test]
    fn ascii_reserved_check_matches_unicode_uppercasing() {
        fn reference(name: &str) -> bool {
            let stem = name.split('.').next().unwrap_or(name).to_uppercase();
            WINDOWS_RESERVED_NAMES.contains(&stem.as_str())
        }
        let check = |name: &str| {
            assert_eq!(is_windows_reserved_name(name), reference(name), "{name:?}");
        };
        for code in 0u32..=0x10FFFF {
            let Some(character) = char::from_u32(code) else {
                continue;
            };
            let mut buffer = [0u8; 4];
            let c = &*character.encode_utf8(&mut buffer);
            check(c);
            check(&format!("CO{c}"));
            check(&format!("{c}ON"));
            check(&format!("CO{c}.md"));
            check(&format!("COM{c}"));
            check(&format!("LPT{c}"));
        }
        for reserved in WINDOWS_RESERVED_NAMES {
            for name in [
                reserved.to_string(),
                reserved.to_lowercase(),
                format!("{reserved}.md"),
                format!("{}.txt", reserved.to_lowercase()),
                format!("{reserved}x"),
                format!("x{reserved}"),
                format!(".{reserved}"),
                format!("{reserved} "),
            ] {
                check(&name);
            }
        }
        for probe in identity_probe_corpus() {
            check(&probe);
        }
    }

    #[cfg(feature = "host")]
    #[test]
    fn collision_key_folds_case() {
        assert_eq!(collision_key("welcome.md"), collision_key("Welcome.md"));
        assert_eq!(collision_key("README"), collision_key("readme"));
        assert_ne!(collision_key("note-a.md"), collision_key("note-b.md"));
    }

    #[cfg(feature = "host")]
    #[test]
    fn collision_key_folds_nfc_nfd() {
        let nfc = "caf\u{00E9}.md";
        let nfd = "cafe\u{0301}.md";
        assert_ne!(nfc, nfd);
        assert_eq!(collision_key(nfc), collision_key(nfd));
    }

    #[cfg(feature = "host")]
    #[test]
    fn collides_but_differs_detects_case_and_norm_only() {
        assert!(collides_but_differs("note", "Note"));
        assert!(collides_but_differs("caf\u{00E9}", "cafe\u{0301}"));
        assert!(!collides_but_differs("Note", "Note"));
        assert!(!collides_but_differs("note", "other"));
    }

    #[test]
    fn validate_title_is_readonly() {
        let title = "hello<world>";
        assert_eq!(validate_title(title), validate_title(title));
        assert_eq!(title, "hello<world>");
    }

    #[test]
    fn sanitize_is_idempotent() {
        for input in [
            "hello<world>",
            "a:b|c*d",
            "normal",
            "café",
            "📝",
            "...",
            "",
            "   spaces   ",
        ] {
            let once = sanitize_title(input);
            assert_eq!(sanitize_title(&once), once, "{input:?}");
        }
    }
}

// Property-based tests. `sanitize_title` is the only thing between a typed title
// and a filename, so its output has to be safe for every input, and re-applying
// it must not keep changing the name.
#[cfg(test)]
pub(super) mod property_tests {
    use proptest::prelude::*;

    use super::*;

    /// Titles whose outer dots hide inner dots, so stripping the outer pair and
    /// trimming the spaces leaves exactly `"."` or `".."`: a dot, spaces, one or
    /// two inner dots, spaces, a dot. Its own arm because random dot-and-space
    /// soup reaches this shape too rarely to demonstrate the gap it exposes.
    pub fn directory_reference_title() -> impl Strategy<Value = String> {
        (1usize..3, 1usize..3, 1usize..3).prop_map(|(lead, inner, trail)| {
            format!(
                ".{}{}{}.",
                " ".repeat(lead),
                ".".repeat(inner),
                " ".repeat(trail)
            )
        })
    }

    /// Titles ending in N repetitions of `". "` followed by a dot. Each
    /// `sanitize_title` pass peels exactly one group, so these need N passes to
    /// reach a fixed point.
    pub fn trailing_dot_space_title() -> impl Strategy<Value = String> {
        (1usize..6).prop_map(|groups| format!("a{}.", ". ".repeat(groups)))
    }

    /// Titles a user could type or a peer could send, including the dot-and-space
    /// soup that stresses the dot-stripping passes. Shared with
    /// `paths::property_tests` so both test modules explore the same title space.
    pub fn arbitrary_title() -> impl Strategy<Value = String> {
        prop_oneof![
            directory_reference_title(),
            trailing_dot_space_title(),
            prop::collection::vec(any::<char>(), 0..24)
                .prop_map(|characters| characters.into_iter().collect()),
            "[a-z<>:\"/\\\\|?* .]{0,20}",
            "[a-z]{1,4}( \\.){0,4}",
            "[A-Z]{3}[0-9]?(\\.[a-z]{1,3})?",
            prop::collection::vec(
                prop_oneof![
                    Just(".".to_owned()),
                    Just("..".to_owned()),
                    Just(" ".to_owned()),
                    "[a-z]{1,2}",
                ],
                0..7,
            )
            .prop_map(|parts| parts.concat()),
        ]
    }

    proptest! {
        /// The path layer treats a sanitized title as a ready-to-use filename, so
        /// it must never come back empty and never carry a character the path
        /// rules forbid.
        #[test]
        fn sanitized_titles_are_usable_filenames(title in arbitrary_title()) {
            let sanitized = sanitize_title(&title);
            prop_assert!(!sanitized.is_empty(), "sanitize_title({title:?}) was empty");
            prop_assert!(
                !sanitized.chars().any(forbidden_title_character),
                "sanitize_title({:?}) kept a forbidden character: {:?}",
                title,
                sanitized,
            );
            prop_assert!(!sanitized.contains('/'), "{sanitized:?}");
            prop_assert!(!sanitized.contains('\\'), "{sanitized:?}");
            prop_assert!(!is_windows_reserved_name(&sanitized), "{sanitized:?}");
        }

        #[test]
        fn sanitizing_the_same_title_twice_gives_the_same_result(title in arbitrary_title()) {
            prop_assert_eq!(sanitize_title(&title), sanitize_title(&title));
        }

        /// FAILS TODAY — kept as the honest statement of the invariant, and the
        /// root cause of the two path-safety gaps recorded in `paths.rs`.
        /// Counterexamples: `sanitize_title(". .. .")` is `".."` and
        /// `sanitize_title(". . .")` is `"."` — a filename that names the parent
        /// or the current directory rather than a note.
        ///
        /// Root cause: `trim().trim_matches('.').trim()` strips the outer dots and
        /// then trims the spaces they were hiding, exposing dots the pass order
        /// never revisits. The `FALLBACK_TITLE` guard only fires when the result is
        /// empty, and `"."` is not empty.
        ///
        /// Nothing escapes the vault — `ensure_safe_note_id` and
        /// `classify_incoming_sync_path` both screen `sanitize_title`'s output —
        /// but the title rule alone does not guarantee a usable filename.
        ///
        /// Closing it here is a coordinated rule change:
        /// `packages/editor/src/filename.ts` has the same passes and
        /// `tests/conformance/filename.json` locks the two together, so the fix
        /// touches both sides plus regenerated fixtures (AGENTS.md M7).
        #[test]
        #[ignore = "known gap: dot-and-space titles sanitize to \".\" or \"..\""]
        fn sanitized_titles_are_never_a_directory_reference(title in arbitrary_title()) {
            let sanitized = sanitize_title(&title);
            prop_assert_ne!(sanitized.as_str(), ".", "sanitize_title({:?})", title);
            prop_assert_ne!(sanitized.as_str(), "..", "sanitize_title({:?})", title);
        }

        /// FAILS TODAY — kept as the honest statement of the invariant, which the
        /// example-based `sanitize_is_idempotent` above already claims.
        /// Counterexample: `sanitize_title("a. .")` is `"a."`, and
        /// `sanitize_title("a.")` is `"a"`.
        ///
        /// Root cause: `trim().trim_matches('.').trim()` is a fixed three-pass
        /// strip, so each application peels exactly one trailing ". " group —
        /// `"a. . . . . ."` needs six applications to reach `"a"`. That makes
        /// `classify_incoming_sync_path` heal an incoming name over several sync
        /// rounds, renaming the note each round (see
        /// `paths::property_tests::healing_an_incoming_path_settles_in_one_round`).
        /// `packages/editor/src/filename.ts` has the same three-pass shape, so TS
        /// and Rust agree and the conformance lock holds; closing this is a
        /// coordinated rule change plus regenerated fixtures (AGENTS.md M7).
        #[test]
        #[ignore = "known gap: a trailing '. ' group needs one sanitize pass per group"]
        fn sanitize_title_is_idempotent(title in arbitrary_title()) {
            let once = sanitize_title(&title);
            prop_assert_eq!(sanitize_title(&once), once);
        }
    }
}
