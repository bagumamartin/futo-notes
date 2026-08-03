# A Markdown serializer's guarantees must be verified, not scanned for

**Date:** 2026-08-04. **Context:** the TipTap rich-text spike
(`codex/tiptap-desktop`) and its lossless block-scoped Markdown serializer. The
bugs below are specific to that spike, but the class is not: it applies to any
code that keeps exact source slices alongside a parsed document, and to any
"fail closed on risky syntax" guard.

## What went wrong, four times

The spike's design was sound — a semantic editor plus a sidecar holding the exact
source bytes per block, so an edit re-serializes only its own block. The
guarantee it claimed was "unchanged blocks stay byte-for-byte", and it was
regression-guarded by 268 corpus cases. Every failure below slipped past that
guard because the guard only exercised two of the three ways a document changes.

1. **A token's `raw` is not the source.** marked's core tokenizers emit the blank
   line between blocks as its own `space` token, but TipTap's task-list extension
   tokenizer swallows it into the following token's `raw`. The block splitter
   normalized trailing whitespace only, so the separator lived inside the block's
   exact slice — and serializing an edited block trims its own newlines, so the
   blank line vanished: `Intro paragraph.- [x] Toggle me`.
2. **…and it is not the source in the other direction either.** marked's list
   tokenizer *drops* trailing spaces before a line break, so a line ending in
   whitespace (a bare `"* "` bullet) carries bytes the `raw` never mentions.
   Token-exact consumption failed, and the whole note degraded to a mode where
   every edit anywhere in it threw. That single trigger accounted for 65 of 70
   un-editable notes in a real 2,608-note vault.
3. **The serializer silently under-emits escapes.** A double-backtick code span
   came back as a single backtick; an escaped table pipe lost its backslash and
   split the cell; `\# not a heading` lost its escape and became an H1; a
   four-backtick fence dropped to three and stopped enclosing its inner fence.
   Byte checks cannot see these — the bytes legitimately changed, because the
   block was edited. Only meaning checks can.
4. **A source-text scan cannot decide what is safe.** The fail-closed guard
   tested the block's raw text for `<tag>`-shaped substrings, so a fenced code
   block containing `<div>` became permanently un-editable — while inline HTML in
   prose, which really does corrupt (`<u>x</u>` is re-emitted as
   `&lt;u&gt;x&lt;/u&gt;`), was caught by the same blunt rule for the wrong
   reason.

## The rules

**Never treat a parser's token `raw` as the source.** Consume the real source
against the token and keep the slice you actually consumed. Normalize leading
*and* trailing whitespace off every token — whichever tokenizer produced it — and
tolerate whitespace the tokenizer dropped. An extension tokenizer you do not
control can violate any assumption about `raw`, silently, in a patch release.

**Verify the round-trip; do not predict it.** After serializing a block, reparse
it and compare against the block you meant to serialize. This replaces an
open-ended list of "risky syntax" heuristics with a proof, catches classes
nobody enumerated, and — the useful part — lets you *narrow* the heuristics that
remain, because a precise net now sits behind them. Compare structure, not
attributes: a freshly parsed block carries only what Markdown states, while a
block from a live editor also carries every schema default, so comparing
attributes rejects ordinary edits.

**Know what your verification cannot see.** Entity escaping survives a
meaning check, because the entities decode back to the same text. Anything whose
damage is only visible to *other* renderers needs a separate guard.

**A corpus guard covers what you drive through it.** 268 cases proving identity
round-trip and append-only edits proved nothing about edits *inside* blocks. The
sweep that found all of this drives a real editor edit at the first and last text
offset of every block of every case, and asserts byte preservation outside the
block, meaning preservation of the whole document, and source churn separately —
because those three fail independently and only the first two are defects.

**Measure the rate on real data before pricing a design.** The vault census
turned "40 notes fail closed (1.5%)" and "the marked lexer mismatch is
unmeasurable statically" into exact numbers with named causes, and one of those
causes turned out to be a one-line tolerance worth 65 notes. Static reasoning
would not have ranked it.

## Where this lives

- Sweep: `src/features/editor/tiptap/localizedMarkdownEditSweep.test.ts`
- Serializer + verification: `src/features/editor/tiptap/localizedMarkdown.ts`
- Measured outcomes and open product questions:
  `docs/plan/editor-decision.md` §7
