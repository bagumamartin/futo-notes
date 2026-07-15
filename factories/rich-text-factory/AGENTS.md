# AGENTS.md — Rich-text factory

This factory compares the `VITE_WHATS_A_MARKDOWN=true` editor against TipTap.
It is a semantic/visual oracle, not a Markdown serializer oracle.

- Keep the reference editor isolated in `reference.ts`; FUTO code must never
  import TipTap.
- Add new cross-editor vocabulary to `protocol.ts`, then lock the comparison in
  `judge/diff.test.ts` before changing `judge/diff.ts`.
- Treat equivalent Markdown spellings (`*x*` vs `_x_`) as equal. Compare visible
  content and rich-text semantics, not serialized bytes.
- Reports and screenshots belong under `captures/` and stay untracked.
- TipTap is the deterministic structural oracle. Apple Notes/Bear may be added
  later as visual/interaction adapters without weakening this layer.
