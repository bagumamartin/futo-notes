# Settings — Spec

## All platforms

- **Theme**: Light / Dark / Auto. Auto follows the system setting; selecting a
  theme applies immediately (no restart) and persists across restarts. →
  SettingsScreen.kt (SharedPreferences `theme_mode`) *(Android)*;
  theme.ts / SettingsScreen.svelte *(Tauri)*
- The app version is shown.

## Native shells

Both native shells have a full Settings surface (Android: drawer → Settings;
iOS: nav-bar gear → Settings sheet — the cloud button still opens the Sync
sheet directly). Verified on emulator + simulator 2026-06-09. →
SettingsScreen.kt *(Android)*, SettingsView.swift *(iOS)*

- The account header shows connected vs. local state with a SYNCED / LOCAL
  badge; tapping it opens the Sync screen.
- **Sync** group: hosted-sync status and server URL, both routing to the Sync
  screen.
- **Appearance**: the Theme Light/Dark/Auto control from "All platforms"
  applies immediately (iOS: `.preferredColorScheme` + the editor WebView
  theme follows; persisted in UserDefaults `futo.themeMode` / Android
  SharedPreferences `theme_mode`; survives relaunch — verified via the
  crash-test relaunch).
- **Storage**: a notes-directory path readout.
- **About**: an open-source link (GitLab) and the app version.
- The Editor group states the "file over app" principle — notes are Markdown
  files.
- **Crash reporting**: "Share crash reports" toggle with a nested "Always
  send automatically" (see app.md for the dialog flow).
- **Labs — Generate Daily Briefing** (iOS native pre-MVP): a manual row opens a
  run sheet and immediately starts an on-device Apple Foundation Models daily
  briefing pipeline. While running, it shows the current stage, note-level
  distillation progress, and a Cancel button; cancel leaves completed
  distillation checkpoints under `.generated/briefing/distilled/` so a later run
  resumes. Completion persists stats to `.generated/briefing/last-run.json` and
  `runs/`, writes/replaces the visible note `Briefings/Daily Briefing
  YYYY-MM-DD.md`, and shows totals for wall time, selected/distilled/cached
  notes, digest token estimates/effective tok/s, verification flags, thermal
  state, battery, iOS version, and device model. The digest cites source notes
  as `[[wikilinks]]`; verification flags citations of notes outside the
  distillation bundle and mid-sentence capitalized entities absent from it
  (sentence/bullet/heading-initial capitalization is ignored as structural). A
  digest cut off at the response-token cap is trimmed back to the last complete
  sentence and flagged. Notes whose distillation overflows the model context
  retry once at half the prompt budget. If the system model is unavailable, the
  sheet stops with the concrete availability reason and stats — except simulator
  builds, which fall back to a local heuristic digest (clearly labeled in the
  output note) so the pipeline stays testable without Apple Intelligence.
- The digest itself is generated structurally (typed sections rendered to
  markdown in code — citations valid by construction, no mid-sentence
  truncation): fixed sections Top priorities / Open questions / Do next for
  the default brief, model-chosen sections under a custom briefing style.
  The context bundle is ordered by distillation richness (decisions,
  questions, actions first), and the budget doubles on iOS 26.4+ (8k model
  window). If structured generation fails, the engine falls back to the
  free-form prompt and records that in the run stats/flags.
- **Labs — Briefing style** (iOS native): a free-text field where the user
  describes the briefing they want (focus, tone, structure — e.g. D&D session
  prep, research review, journal recap). Persisted as `futo.briefingStyle`
  (UserDefaults); empty = default chief-of-staff brief. The style shapes the
  digest instructions but the grounding contract (facts only from notes,
  `[[wikilink]]` citations, word cap) is fixed and stated last so it always
  applies; style text is clipped to 600 chars. The output note's Run stats
  record which style was used.
- **Labs — Digest Experiments** (iOS native, dev tooling): runs every digest
  prompt/pipeline variant over the same distillation bundle (cache shared with
  the daily briefing) and writes a side-by-side comparison note
  `Briefings/Digest Experiments YYYY-MM-DD.md` plus a machine-readable record
  at `.generated/briefing/experiments-last.json`. Debug builds also accept the
  `FUTO_BRIEFING_EXPERIMENTS=1` launch environment variable for headless
  automated runs (restores seeded note mtimes from `.seed-mtimes.json` first).

> **Gap:** Daily briefing Labs is iOS native only; Android has no equivalent
> manual trigger yet.

> **Gap:** Daily briefing is manual only; scheduled overnight/background runs
> are not implemented yet.
- **Danger zone — Full reset**: same two-tap arm/confirm contract as the
  Tauri shell below — first tap arms ("Tap again to confirm" / "this cannot
  be undone!"), second tap deletes everything under the vault root
  (notes, folders, `.crashlogs`) behind a blocking "Deleting all notes…"
  overlay, with live sync paused and the connection + stored password
  dropped so a racing sync cannot resurrect files; the next launch reseeds
  the welcome notes and stays LOCAL (verified on both 2026-06-09).
- Debug builds add a "Test crash" row to exercise the crash pipeline.

## Tauri shell

- Settings is a sheet/modal (mobile: bottom sheet over the current screen)
  with sections: Appearance, Sync, Crash reporting, Danger zone, and a
  version footer. Verified on Android Tauri 2026-06-09. →
  SettingsScreen.svelte (see settings-visual.md for the desktop layout)
- **Sync**: server URL + password inline with a Connect button and a
  "Last sync: …" line ("never" before the first sync). Once connected the
  section shows status/disconnect (see sync.md).
- **Crash reporting**: a "Share crash reports" toggle (anonymous crash logs);
  see app.md for the crash dialog flow.
- **Danger zone — Full reset**: permanently removes all notes and app data.
  First tap arms it ("Tap again to confirm" / "This cannot be undone!");
  second tap deletes with a blocking "Deleting all notes…" overlay. Sync is
  paused for the duration so a racing sync cannot resurrect files. The
  native shells implement the same contract (see "Native shells" above). →
  SettingsScreen.svelte, notes.svelte.ts `deleteAllNotes`
