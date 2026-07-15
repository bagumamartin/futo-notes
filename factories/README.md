# Editor factories

Reusable oracle harnesses live here. They answer different questions and must
not be conflated:

- `obsidian-factory/` compares FUTO Notes CM6 live preview with Obsidian.
- `native-cm6-factory/` compares each full-native mobile editor with the CM6
  editor embedded in the same native app.

The native-vs-CM6 factory owns the release-parity matrix. The Obsidian factory
owns markdown-editor convergence; it does not prove native touch, keyboard,
scroll, persistence, or platform geometry behavior.
