# Rich-text factory

Compares the experimental **What's a Markdown?** CM6 editor with a real TipTap
rich-text editor over the shared `markdown-spec/cases/**` corpus.

TipTap is the first oracle because it runs in the same deterministic browser
harness as FUTO Notes and exposes JSON, HTML, plain text, selection state, and
Markdown import/export. Apple Notes can become a later visual/interaction leg,
but it cannot provide the structural state needed for this first layer.

## What is compared

- Visible word content, normalized across punctuation and widget glyphs.
- Semantic formatting: headings, emphasis, strike, code, links, quotes,
  bullet/ordered/task lists, rules, images, and tables.
- Optional screenshot pairs for human visual judgment.

Markdown byte equality is deliberately **not** used as the oracle. FUTO Notes
must preserve its source bytes, while a rich-text editor owns a document tree
and may serialize equivalent Markdown with different marker choices.

## Run

```bash
just rich-text-check
just rich-text-factory --max 20
just rich-text-factory --filter heading --visual
just rich-text-factory --headed --max 5
```

The report is written to `captures/last-run.json`; `--visual` adds
`captures/screenshots/<case>.{futo,rich}.png`.

Movement cases are intentionally excluded from this first layer because source
offsets and ProseMirror tree positions are different coordinate systems. A
future interaction adapter should compare user-visible arrow/selection outcomes
rather than raw offsets.
