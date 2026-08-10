# Jot first-character optimization — 10 iterations

Date: 2026-08-07

Machine: local macOS development host

Course: desktop performance obstacle course v2, seed 1, 5,000 generated notes

The red-capable loop launches a fresh Tauri process and private vault clone, sends the real
Cmd/Ctrl+N shortcut, inserts `x` through CodeMirror's contenteditable input, waits two paint frames,
and fails unless that character is present in a visible editor. Focused rounds used three to five
fresh launches; the final result uses the complete prescribed course with three repetitions.

| Iteration | One-variable probe                                             | Evidence and decision                                                                                                                                                                                                        |
| --------- | -------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 1         | Establish baseline                                             | Existing prescribed samples were 627/564/574 ms (median 574 ms). A new focused 3-launch loop reproduced 538/548/568 ms and exposed phase timings.                                                                            |
| 2         | Split route readiness from editor visibility                   | The editor became visible 6–8 ms after Cmd+N, while the route took 211–234 ms. The new-note UI itself was not the slow part.                                                                                                 |
| 3         | Mark authoritative hydration                                   | Hydration projected at about 330 ms after page start; the route still arrived roughly 200 ms later. Kept the markers because they make the course diagnostic.                                                                |
| 4         | Queue readiness before hydrated projection                     | Reordering readiness and projection did not improve the median (focused warm samples remained 527–575 ms), so the scheduling change was reverted.                                                                            |
| 5         | Mark tab config/readiness/hydration                            | Config was ready near 102 ms and `tabsStore.hydrate` near 329 ms. Config I/O was falsified as the route-delay cause; kept the phase markers.                                                                                 |
| 6         | Delay hydrated projection by one second                        | Jot remained 555–562 ms after warm-up. This falsified the hydrated preview/tag render as the blocker; the debug delay was removed.                                                                                           |
| 7         | Virtualize from an estimated first viewport                    | Starting with `innerHeight` did not improve jot (warm samples 569–574 ms), and the live DOM already contained only 21 virtual rows. Reverted.                                                                                |
| 8         | Inspect DOM and note-open events                               | The virtual tree had 21 mounted rows and `note-open` completed in about 12 ms, but the pre-input polling frame still took about 200 ms. This isolated WebKit frame throttling in the harness.                                |
| 9         | Show and unminimize the measurement window                     | Shortcut-to-paint fell to 41–54 ms once the harness could show/unminimize/focus the window, but async-slot polling moved about 200 ms ahead of the shortcut. Kept the window activation; removed the coarse completion wait. |
| 10        | Use direct bounded activation and event-driven route readiness | Replaced sync-oriented async-slot waiting with the direct idempotent bridge path and replaced intermediate frame/timer polling with `hashchange`; the final focused 5-launch median was 538 ms.                              |

## Authoritative result

`just perf-course --reps 3` completed every leg. `jot-first-character` measured
1260/562/561 ms; the first launch also paid the one-time post-rebuild WebKit startup cost, so the
prescribed median was **562 ms**, down from the comparable **574 ms** baseline (**-12 ms, -2.1%**).
The in-course assertion confirmed the character was visibly painted on every repetition.

The retained changes also reduce discovery/readiness polling granularity from 2 seconds to 25 ms,
activate a hidden or minimized measurement window before frame-sensitive legs, and report
launch-to-shortcut, shortcut-to-route/editor, insertion-to-paint, and hydration phase timings.
