//! Wikilink parsing: `[[target]]` and `[[target|alias]]`. Returns the link
//! TARGETS (the part before any `|`), trimmed, deduped, in first-seen order.
//! Targets are note ids/titles the UI resolves against the note index.
//!
//! Also hosts the bit-for-bit ports of the TS wikilink RULES
//! (`src/shared/note/wikilinks.ts`): occurrence scanning, resolution, shortest-unique
//! display suffix, and the rewrite-on-rename machinery. NOTE these are ports
//! of the TS regex semantics, which differ from [`extract_wikilinks`] above
//! in two pinned ways: the TS `WIKILINK_RE` captures the WHOLE inner text
//! (a `|alias` stays part of the target, untrimmed) and it tolerates a `[[`
//! inside the inner text. The port follows TS verbatim; the conformance
//! fixture `tests/conformance/wikilinks.json` locks both sides together.

/// The `WIKILINK_RE` grammar as a JavaScript regex source. [`find_wikilinks`]
/// is the implementation; this string is the spec it ports, and
/// `packages/editor` builds its `WIKILINK_RE` constant from it so the pattern
/// is written once.
pub const WIKILINK_REGEX_PATTERN: &str = r"\[\[((?:(?!\]\])[^\n])+)\]\]";

/// JavaScript flags for [`WIKILINK_REGEX_PATTERN`]: `g`lobal.
pub const WIKILINK_REGEX_FLAGS: &str = "g";

/// Extract wikilink targets from `content`. An empty target (`[[]]` or
/// `[[ |x]]`) is skipped. Matches the resolution the TS `wikilinks.ts` uses
/// (target = text before the first `|`, trimmed).
pub fn extract_wikilinks(content: &str) -> Vec<String> {
    let bytes = content.as_bytes();
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut i = 0usize;
    let n = bytes.len();
    while i + 1 < n {
        if bytes[i] == b'[' && bytes[i + 1] == b'[' {
            // Find the closing ]]
            if let Some(close) = find_close(content, i + 2) {
                let inner = &content[i + 2..close];
                let target = inner.split('|').next().unwrap_or("").trim();
                if !target.is_empty() && seen.insert(target.to_string()) {
                    out.push(target.to_string());
                }
                i = close + 2;
                continue;
            }
        }
        // Advance by one full char to stay on UTF-8 boundaries.
        i += char_len(bytes[i]);
    }
    out
}

/// Byte index of the `]]` closing a wikilink opened at `from`, or `None`.
/// A `]]` cannot be preceded by another `[[` opening (no nesting).
fn find_close(content: &str, from: usize) -> Option<usize> {
    let bytes = content.as_bytes();
    let mut j = from;
    while j + 1 < bytes.len() {
        if bytes[j] == b']' && bytes[j + 1] == b']' {
            return Some(j);
        }
        // A new `[[` before a close means the first was unterminated.
        if bytes[j] == b'[' && bytes[j + 1] == b'[' {
            return None;
        }
        j += char_len(bytes[j]);
    }
    None
}

/// UTF-8 lead-byte → encoded length.
fn char_len(b: u8) -> usize {
    match b {
        0x00..=0x7F => 1,
        0xC0..=0xDF => 2,
        0xE0..=0xEF => 3,
        _ => 4,
    }
}

// ── TS wikilink-rule ports (src/shared/note/wikilinks.ts, bit-for-bit) ───────────────

/// One `[[...]]` occurrence found by [`find_wikilinks`]. Offsets are BYTE
/// offsets into the scanned text (TS carries UTF-16 offsets; the rewrite
/// output built from them is representation-independent, which is what the
/// conformance fixture compares).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WikilinkOccurrence {
    /// Start offset of the `[[`.
    pub start: usize,
    /// End offset (exclusive) past the `]]`.
    pub end: usize,
    /// The literal title text between `[[` and `]]`.
    pub target: String,
}

/// Find all `[[...]]` occurrences in `text`. Port of the TS `WIKILINK_RE`
/// (`/\[\[((?:(?!\]\])[^\n])+)\]\]/g`): the inner text is one-or-more chars,
/// each of which is not a newline and does not start a `]]`.
///
/// The regex's greedy `+` can never usefully backtrack (every shorter inner
/// ends at a position the lookahead already proved is not `]]`), so the scan
/// below is deterministic: consume to the first `\n` / `]]` / EOF; match iff
/// stopped at `]]` with a non-empty inner; otherwise retry one position
/// later, exactly like `exec` does. All delimiters are ASCII, so the
/// byte-wise walk can't false-match inside a multi-byte UTF-8 char.
pub fn find_wikilinks(text: &str) -> Vec<WikilinkOccurrence> {
    let bytes = text.as_bytes();
    let n = bytes.len();
    let mut out = Vec::new();
    let mut i = 0usize;
    while i + 1 < n {
        if bytes[i] == b'[' && bytes[i + 1] == b'[' {
            // Greedily consume `(?:(?!\]\])[^\n])` chars.
            let mut j = i + 2;
            while j < n
                && bytes[j] != b'\n'
                && !(bytes[j] == b']' && j + 1 < n && bytes[j + 1] == b']')
            {
                j += 1;
            }
            // Match iff the inner is non-empty and we stopped at a `]]`.
            if j > i + 2 && j + 1 < n && bytes[j] == b']' && bytes[j + 1] == b']' {
                out.push(WikilinkOccurrence {
                    start: i,
                    end: j + 2,
                    target: text[i + 2..j].to_string(),
                });
                i = j + 2;
                continue;
            }
        }
        i += 1;
    }
    out
}

/// Return the leaf (last component) of a note ID. Mirrors `noteIdLeaf`.
pub fn note_id_leaf(id: &str) -> &str {
    id.rsplit('/').next().unwrap_or(id)
}

/// Compute the shortest path-suffix of `target_id` that does not collide
/// with any other ID in `all_ids`. Returns `target_id` itself if no shorter
/// suffix is unique (e.g. when two IDs are identical, which shouldn't
/// happen but we don't want an infinite loop). Mirrors
/// `shortestUniqueSuffix`: a "suffix" is a tail-aligned slice of components —
/// for ID `A/B/C`, candidates in order are `C`, `B/C`, `A/B/C`.
pub fn shortest_unique_suffix<S: AsRef<str>>(target_id: &str, all_ids: &[S]) -> String {
    let target: Vec<&str> = target_id.split('/').collect();
    // Pre-compute every other ID's components once.
    let others: Vec<Vec<&str>> = all_ids
        .iter()
        .map(AsRef::as_ref)
        .filter(|id| *id != target_id)
        .map(|id| id.split('/').collect())
        .collect();
    for i in (0..target.len()).rev() {
        let suffix_len = target.len() - i;
        let candidate = &target[i..];
        let collides = others.iter().any(|other| {
            other.len() >= suffix_len && other[other.len() - suffix_len..] == *candidate
        });
        if !collides {
            return candidate.join("/");
        }
    }
    target_id.to_string()
}

/// Resolve a wikilink target string to a note ID. Mirrors `resolveWikilink`:
///
/// - If `target` is a full path that exactly matches an ID, return that ID.
/// - If `target` is a bare filename and exactly one ID has that leaf,
///   return that ID (legacy behavior).
/// - A multi-component target that didn't match exactly resolves iff it is
///   the path-suffix of exactly one ID.
/// - Otherwise `None` (broken link — never silently pick a winner).
pub fn resolve_wikilink<S: AsRef<str>>(target: &str, all_ids: &[S]) -> Option<String> {
    resolve_wikilink_index(target, all_ids).map(|index| all_ids[index].as_ref().to_string())
}

/// [`resolve_wikilink`] as a POSITION in `all_ids` — the canonical form of the
/// rule; `resolve_wikilink` is the adapter that copies the winning id out.
///
/// Every branch resolves to an element of `all_ids` (the exact-match branch
/// returns `target`, which it has just proved IS one of them), so an index
/// always exists when the rule resolves; `resolve_by_index_matches_by_value`
/// pins that over the fixture corpus. A language projection can therefore
/// answer a link resolution with one integer instead of a string copy.
pub fn resolve_wikilink_index<S: AsRef<str>>(target: &str, all_ids: &[S]) -> Option<usize> {
    if target.is_empty() {
        return None;
    }
    // Exact ID match — covers full paths and root-level bare filenames.
    if let Some(index) = all_ids.iter().position(|id| id.as_ref() == target) {
        return Some(index);
    }
    // Bare filename: target has no `/`. Find candidates whose leaf matches.
    if !target.contains('/') {
        let mut candidates = all_ids
            .iter()
            .enumerate()
            .filter(|(_, id)| note_id_leaf(id.as_ref()) == target);
        let (first, _) = candidates.next()?;
        if candidates.next().is_none() {
            return Some(first);
        }
        return None; // ambiguous — broken
    }
    // Multi-component target that didn't match exactly. Try as a unique
    // path-suffix: if exactly one ID ends in the same components, accept.
    //
    // Components are `/`-separated, so "the last N components of `id` are
    // `target`" is exactly "`id` ends with `target`, and the character before
    // it is a `/`". Testing that textually avoids splitting every id into a
    // `Vec` on a path the editor runs per wikilink per keystroke —
    // `suffix_match_is_component_wise` pins it against the split form.
    let mut found: Option<usize> = None;
    let mut count = 0usize;
    for (index, id) in all_ids.iter().enumerate() {
        let id = id.as_ref();
        if id.len() <= target.len() || !id.ends_with(target) {
            continue;
        }
        // `ends_with` put the boundary on a char boundary, so the byte before
        // it is the whole preceding character when it is ASCII `/`.
        if id.as_bytes()[id.len() - target.len() - 1] == b'/' {
            found = Some(index);
            count += 1;
        }
    }
    if count == 1 {
        return found;
    }
    None
}

/// Rewrite every wikilink in `text` whose target resolves to `old_id` (per
/// the resolution rules) so the on-disk text uses `new_id`. Returns the
/// rewritten text and the count of rewrites. Mirrors `rewriteWikilinks`,
/// including its text-level scope: links inside code fences/inline code are
/// rewritten too (the TS makes no markdown-context exception).
pub fn rewrite_wikilinks<S: AsRef<str>>(
    text: &str,
    old_id: &str,
    new_id: &str,
    all_ids: &[S],
) -> (String, u32) {
    let occurrences = find_wikilinks(text);
    if occurrences.is_empty() {
        return (text.to_string(), 0);
    }
    // The id-resolution context must include `old_id` so legacy bare-filename
    // links targeting it still resolve. Replace `new_id` with `old_id` so
    // resolution sees the pre-rename universe.
    let mut ctx: Vec<&str> = all_ids.iter().map(AsRef::as_ref).collect();
    if !ctx.contains(&old_id) {
        if let Some(position) = ctx.iter().position(|id| *id == new_id) {
            ctx[position] = old_id;
        } else {
            ctx.push(old_id);
        }
    }
    let mut rewrites = 0u32;
    let mut cursor = 0usize;
    let mut out = String::with_capacity(text.len());
    for occ in &occurrences {
        let resolved = resolve_wikilink(&occ.target, &ctx);
        out.push_str(&text[cursor..occ.start]);
        if resolved.as_deref() == Some(old_id) {
            out.push_str("[[");
            out.push_str(new_id);
            out.push_str("]]");
            rewrites += 1;
        } else {
            out.push_str(&text[occ.start..occ.end]);
        }
        cursor = occ.end;
    }
    out.push_str(&text[cursor..]);
    (out, rewrites)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    // ── find_wikilinks: pin the TS WIKILINK_RE semantics ─────────────────

    #[test]
    fn find_basic_and_offsets() {
        let occ = find_wikilinks("a [[note]] b");
        assert_eq!(occ.len(), 1);
        assert_eq!(
            (occ[0].start, occ[0].end, occ[0].target.as_str()),
            (2, 10, "note")
        );
    }

    #[test]
    fn find_keeps_pipe_alias_in_target() {
        // The TS regex captures the WHOLE inner text — `|alias` included.
        let occ = find_wikilinks("[[Specs/x|the spec]]");
        assert_eq!(occ[0].target, "Specs/x|the spec");
    }

    #[test]
    fn find_rejects_newline_and_empty() {
        assert!(find_wikilinks("[[a\nb]]").is_empty());
        assert!(find_wikilinks("[[]]").is_empty());
    }

    #[test]
    fn find_stops_at_first_close_and_tolerates_inner_open() {
        // `[[a]]]` → target `a`, trailing `]` left alone.
        let occ = find_wikilinks("[[a]]]");
        assert_eq!((occ[0].target.as_str(), occ[0].end), ("a", 5));
        // The TS regex happily swallows a nested `[[` (unlike extract_wikilinks).
        let occ = find_wikilinks("[[a[[b]]");
        assert_eq!(occ[0].target, "a[[b");
    }

    #[test]
    fn find_recovers_after_failed_match() {
        // The unterminated `[[a\n` fails; the scan resumes and finds `[[b]]`.
        let occ = find_wikilinks("[[a\n[[b]]");
        assert_eq!(occ.len(), 1);
        assert_eq!(occ[0].target, "b");
    }

    #[test]
    fn find_handles_unicode_targets() {
        let occ = find_wikilinks("voir [[café résumé]] et [[🎉 party]]");
        let targets: Vec<&str> = occ.iter().map(|o| o.target.as_str()).collect();
        assert_eq!(targets, vec!["café résumé", "🎉 party"]);
    }

    // ── resolve_wikilink ─────────────────────────────────────────────────

    #[test]
    fn resolve_exact_bare_and_ambiguous() {
        let universe = ids(&["notes", "Projects/notes", "Specs/x", "Drafts/x"]);
        // Exact id wins even when the leaf is ambiguous.
        assert_eq!(
            resolve_wikilink("notes", &universe).as_deref(),
            Some("notes")
        );
        // Ambiguous bare leaf is broken, never a silent winner.
        assert_eq!(resolve_wikilink("x", &universe), None);
        assert_eq!(resolve_wikilink("", &universe), None);
        assert_eq!(resolve_wikilink("missing", &universe), None);
    }

    #[test]
    fn resolve_unique_path_suffix() {
        let universe = ids(&["Recipes/pasta", "Recipes/Dinner/pasta"]);
        assert_eq!(
            resolve_wikilink("Dinner/pasta", &universe).as_deref(),
            Some("Recipes/Dinner/pasta")
        );
        // Two ids end in `pasta` → the bare leaf stays broken.
        assert_eq!(resolve_wikilink("pasta", &universe), None);
    }

    // ── shortest_unique_suffix ───────────────────────────────────────────

    #[test]
    fn suffix_grows_until_unique() {
        let universe = ids(&[
            "Specs/folder-support",
            "Specs/Drafts/folder-support",
            "other",
        ]);
        assert_eq!(
            shortest_unique_suffix("Specs/Drafts/folder-support", &universe),
            "Drafts/folder-support"
        );
        assert_eq!(shortest_unique_suffix("other", &universe), "other");
    }

    #[test]
    fn suffix_falls_back_to_full_id_on_total_collision() {
        // A longer id ending in the FULL target collides at every suffix
        // length → return target_id itself (the no-infinite-loop fallback).
        let universe = ids(&["a/x", "b/a/x"]);
        assert_eq!(shortest_unique_suffix("a/x", &universe), "a/x");
        // Duplicate ids are excluded from the collision set entirely (the TS
        // `if (id === targetId) continue` skips BOTH copies), so the leaf wins.
        let universe = ids(&["dup/x", "dup/x"]);
        assert_eq!(shortest_unique_suffix("dup/x", &universe), "x");
    }

    // ── rewrite_wikilinks ────────────────────────────────────────────────

    #[test]
    fn rewrite_full_path_and_legacy_bare() {
        // Post-rename universe (old id already replaced) — the ctx re-adds it.
        let universe = ids(&["Lists/grocery list", "other"]);
        let (text, n) = rewrite_wikilinks(
            "see [[grocery list]] and [[grocery list]]",
            "grocery list",
            "Lists/grocery list",
            &universe,
        );
        assert_eq!(
            text,
            "see [[Lists/grocery list]] and [[Lists/grocery list]]"
        );
        assert_eq!(n, 2);
    }

    #[test]
    fn rewrite_leaves_alias_and_ambiguous_links_alone() {
        let universe = ids(&["Specs/x", "Drafts/x", "Specs/y"]);
        // `|alias` is part of the target per the TS regex → unresolvable → kept.
        let (text, n) = rewrite_wikilinks("[[Specs/y|spec]]", "Specs/y", "Specs/z", &universe);
        assert_eq!((text.as_str(), n), ("[[Specs/y|spec]]", 0));
        // Ambiguous bare leaf doesn't resolve to old_id → kept.
        let (text, n) = rewrite_wikilinks("[[x]]", "Specs/x", "Specs/x2", &universe);
        assert_eq!((text.as_str(), n), ("[[x]]", 0));
    }

    #[test]
    fn rewrite_is_text_level_like_ts() {
        // The TS rewrite has no code-fence exception; neither does the port.
        let universe = ids(&["a", "b"]);
        let (text, n) = rewrite_wikilinks("```\n[[a]]\n```", "a", "a2", &universe);
        assert_eq!((text.as_str(), n), ("```\n[[a2]]\n```", 1));
    }

    /// The wasm projection answers a link resolution with an INDEX and lets
    /// JavaScript read the id out of the array it already holds. That is only
    /// the same answer if the index always names an id equal to the string
    /// form. Cross every target shape with every id-universe shape.
    #[test]
    fn resolve_by_index_matches_by_value() {
        let universes = [
            ids(&[]),
            ids(&["notes"]),
            ids(&["a", "a"]),
            ids(&[
                "grocery list",
                "notes",
                "Projects/notes",
                "Specs/folder-support",
                "Specs/Drafts/folder-support",
                "Recipes/pasta",
                "Recipes/Dinner/pasta",
                "Journal/2026/June/pasta night",
                "Unicode/café résumé",
                "Emoji/🎉 party",
                "Deep/a/b/c/leaf",
            ]),
        ];
        let targets = [
            "",
            "a",
            "notes",
            "Projects/notes",
            "pasta",
            "pasta night",
            "leaf",
            "b/c/leaf",
            "Dinner/pasta",
            "Nope/pasta",
            "/pasta",
            "missing",
            "Specs/folder-support|alias",
            "café résumé",
            "🎉 party",
            "Deep/a/b/c/leaf",
        ];
        for universe in &universes {
            for target in targets {
                let by_value = resolve_wikilink(target, universe);
                let by_index = resolve_wikilink_index(target, universe);
                assert_eq!(
                    by_index.map(|i| universe[i].clone()),
                    by_value,
                    "target {target:?} in {universe:?}"
                );
            }
        }
    }

    /// The textual suffix test in `resolve_wikilink_index` has to agree with
    /// the component-wise one it replaced, for every target/id shape.
    #[test]
    fn suffix_match_is_component_wise() {
        fn reference(target: &str, id: &str) -> bool {
            let target_parts: Vec<&str> = target.split('/').collect();
            let id_parts: Vec<&str> = id.split('/').collect();
            id_parts.len() >= target_parts.len()
                && id_parts[id_parts.len() - target_parts.len()..] == *target_parts.as_slice()
        }
        let pieces = [
            "",
            "a",
            "b",
            "/",
            "//",
            "a/b",
            "leaf",
            "aleaf",
            "caf\u{e9}",
            "\u{1f389}",
        ];
        for target in pieces {
            for id in pieces {
                for combined in [
                    id.to_string(),
                    format!("x/{id}"),
                    format!("{id}/x"),
                    format!("p/q/{id}"),
                ] {
                    let textual = combined.len() > target.len()
                        && combined.ends_with(target)
                        && combined.as_bytes()[combined.len() - target.len() - 1] == b'/';
                    let expected = reference(target, &combined) && combined != target;
                    assert_eq!(textual, expected, "target={target:?} id={combined:?}");
                }
            }
        }
    }

    /// The wasm projection returns wikilink OFFSETS only and lets JavaScript
    /// slice the target out of the string it already holds, so the target has
    /// to be exactly the text between the brackets.
    #[test]
    fn wikilink_targets_are_the_slice_between_their_offsets() {
        for text in [
            "a [[note]] b",
            "[[Specs/x|the spec]]",
            "[[a]]] [[b]]",
            "🎉 [[Emoji/🎉 party]] tail",
            "[[a\nb]] [[]] [[c]]",
            "[[a[[b]]",
        ] {
            for occurrence in find_wikilinks(text) {
                assert_eq!(
                    &text[occurrence.start + 2..occurrence.end - 2],
                    occurrence.target,
                    "{text:?}"
                );
            }
        }
    }
}
