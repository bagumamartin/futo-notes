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
- Trusted pointer geometry: every visible word is clicked at a known character
  boundary, then list selections are dragged in both directions from text edges
  and from the bullet gutter. The resulting visible endpoints and selected text
  are compared with TipTap, independent of Markdown/source offsets.

Markdown byte equality is deliberately **not** used as the oracle. FUTO Notes
must preserve its source bytes, while a rich-text editor owns a document tree
and may serialize equivalent Markdown with different marker choices.

## Run

```bash
just rich-text-check
just rich-text-factory --max 20
just rich-text-factory --filter heading --visual
just rich-text-factory --headed --max 5
just rich-text-factory --geometry
just rich-text-factory --geometry-file "/path/to/problem note.md" --visual
```

The report is written to `captures/last-run.json`; `--visual` adds
`captures/screenshots/<case>.{futo,rich}.png`.

`--geometry` runs the checked-in pointer playground. `--geometry-file` accepts
any Markdown note and builds a probe matrix from what both editors actually
render. A finding is a non-zero exit, with `geometry-click-selection-drift`,
`geometry-click-row-drift`, `geometry-drag-selection-drift`, and
`geometry-drag-text-drift` reported separately. The target and actual visible
offsets, pointer coordinates, and selected text are retained in the JSON report
so a miss cannot be hidden by equivalent Markdown serialization.

Source offsets and ProseMirror tree positions are deliberately never compared.
Keyboard and pointer adapters compare user-visible caret/selection outcomes;
the static layer continues to compare rendered semantics.
