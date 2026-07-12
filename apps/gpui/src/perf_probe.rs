//! DEBUG-only large-note feel probe (editor-decision plan P1-7 / P2-9).
//!
//! Mirrors the iOS `DevLatencyProbe` in spirit: it drives the REAL editor
//! entity through the same seams a user hits — `replace_text_in_range` (the
//! IME/keystroke insertion path), `set_content` (note open), `set_scroll_top`
//! (scroll) — and closes each sample on the next painted frame via
//! `Window::on_next_frame`, the idiomatic gpui frame-callback mechanism.
//!
//! It measures three legs on the note whose id is `FUTO_PERF_NOTE`
//! (default `10k-stress`), read from the resolved vault root:
//!   1. open   — `set_content` → first painted frame (styled content visible).
//!   2. typing — ~200 single-char inserts, keystroke→next-frame latency.
//!   3. scroll — ~10s of programmatic scroll, inter-frame delta hitch rate.
//! Results print to stdout as JSON, then the app quits.
//!
//! Triggered ONLY when `FUTO_PERF_PROBE=1`; the whole module is `#[cfg(debug_
//! assertions)]` and has no release footprint. It calls only public
//! `MarkdownEditor` methods — it does not touch the engine crate.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use futo_notes_editor::MarkdownEditor;
// `EntityInputHandler` brings `replace_text_in_range` (the keystroke/IME insert
// path) into scope so the probe drives the same seam a real key event hits.
use gpui::{px, App, AsyncApp, Entity, EntityInputHandler, Window, WindowHandle};

use crate::paths;
use crate::ui::workspace::Workspace;

const TYPING_KEYS: usize = 200;
const SCROLL_SECS: f64 = 10.0;
const SCROLL_STEP_PX: f32 = 90.0;
const FRAME_MS: f64 = 1000.0 / 60.0;

enum Phase {
    Open,
    Typing,
    Scroll,
    Done,
}

struct Probe {
    editor: Entity<MarkdownEditor>,
    content: String,
    phase: Phase,

    open_ms: f64,
    open_t0: Instant,

    typing: Vec<f64>,
    typing_left: usize,
    key_t0: Instant,

    scroll_deltas: Vec<f64>,
    scroll_last: Instant,
    scroll_deadline: Instant,
    scroll_y: f32,
    scroll_dir: f32,
}

/// Kick the probe if `FUTO_PERF_PROBE=1`. Called from `main` after the window
/// opens; waits ~2.5s for the background vault scan + first paint to settle,
/// then drives the legs. No-op otherwise.
pub fn maybe_start(window: WindowHandle<Workspace>, cx: &mut App) {
    if std::env::var("FUTO_PERF_PROBE").ok().as_deref() != Some("1") {
        return;
    }
    let note_id = std::env::var("FUTO_PERF_NOTE").unwrap_or_else(|_| "10k-stress".into());
    cx.spawn(async move |cx: &mut AsyncApp| {
        cx.background_executor().timer(Duration::from_millis(2500)).await;
        let root = paths::notes_root().unwrap_or_else(|_| paths::default_notes_root());
        let path = root.join(format!("{note_id}.md"));
        let content = match std::fs::read_to_string(&path) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("[perf] cannot read {}: {e}", path.display());
                let _ = cx.update(|cx| cx.quit());
                return;
            }
        };
        let lines = content.lines().count();
        eprintln!("[perf] note {} ({lines} lines, {} bytes)", path.display(), content.len());
        let res = window.update(cx, |ws, window, cx| {
            window.activate_window();
            let editor = ws.editor().clone();
            editor.update(cx, |ed, _| ed.focus(window));
            let probe = Rc::new(RefCell::new(Probe {
                editor,
                content,
                phase: Phase::Open,
                open_ms: 0.0,
                open_t0: Instant::now(),
                typing: Vec::with_capacity(TYPING_KEYS),
                typing_left: TYPING_KEYS,
                key_t0: Instant::now(),
                scroll_deltas: Vec::new(),
                scroll_last: Instant::now(),
                scroll_deadline: Instant::now(),
                scroll_y: 0.0,
                scroll_dir: 1.0,
            }));
            step(probe, window, cx);
        });
        eprintln!("[perf] window.update -> {:?}", res.is_ok());
    })
    .detach();
}

/// One state-machine turn, scheduled on each painted frame.
fn step(probe: Rc<RefCell<Probe>>, window: &mut Window, app: &mut App) {
    // Force a redraw so `on_next_frame` fires even if gpui considers the view
    // clean this turn (belt-and-braces against an idle Wayland surface).
    window.refresh();
    let phase = {
        let p = probe.borrow();
        match p.phase {
            Phase::Open => 0,
            Phase::Typing => 1,
            Phase::Scroll => 2,
            Phase::Done => 3,
        }
    };
    match phase {
        0 => {
            // OPEN: swap in the big note, close on the next painted frame.
            let (editor, content) = {
                let mut p = probe.borrow_mut();
                p.open_t0 = Instant::now();
                (p.editor.clone(), p.content.clone())
            };
            editor.update(app, |ed, cx| ed.set_content(&content, cx));
            let probe2 = probe.clone();
            window.on_next_frame(move |window, app| {
                {
                    let mut p = probe2.borrow_mut();
                    p.open_ms = p.open_t0.elapsed().as_secs_f64() * 1000.0;
                    // Place the caret a few lines down (in the tags/prose area)
                    // so typing exercises inline decoration, not the H1.
                    let off = p.content.len().min(40);
                    p.editor.update(app, |ed, cx| ed.set_selection(off, off, cx));
                    p.phase = Phase::Typing;
                    p.key_t0 = Instant::now();
                    eprintln!("[perf] open frame fired: {:.1}ms; typing…", p.open_ms);
                }
                step(probe2, window, app);
            });
        }
        1 => {
            // TYPING: one insert per frame; sample = insert → next frame.
            let done = {
                let p = probe.borrow();
                p.typing_left == 0
            };
            if done {
                let mut p = probe.borrow_mut();
                p.phase = Phase::Scroll;
                p.scroll_last = Instant::now();
                p.scroll_deadline = Instant::now() + Duration::from_secs_f64(SCROLL_SECS);
                p.scroll_y = 0.0;
                p.scroll_dir = 1.0;
                eprintln!("[perf] typing done ({} samples); scrolling…", p.typing.len());
                drop(p);
                step(probe, window, app);
                return;
            }
            let editor = {
                let mut p = probe.borrow_mut();
                p.key_t0 = Instant::now();
                p.editor.clone()
            };
            editor.update(app, |ed, cx| ed.replace_text_in_range(None, "a", window, cx));
            let probe2 = probe.clone();
            window.on_next_frame(move |window, app| {
                {
                    let mut p = probe2.borrow_mut();
                    let ms = p.key_t0.elapsed().as_secs_f64() * 1000.0;
                    p.typing.push(ms);
                    p.typing_left -= 1;
                }
                step(probe2, window, app);
            });
        }
        2 => {
            // SCROLL: step the offset each frame, record inter-frame delta.
            let over = {
                let p = probe.borrow();
                Instant::now() >= p.scroll_deadline
            };
            if over {
                probe.borrow_mut().phase = Phase::Done;
                step(probe, window, app);
                return;
            }
            let editor = {
                let mut p = probe.borrow_mut();
                let now = Instant::now();
                let delta = (now - p.scroll_last).as_secs_f64() * 1000.0;
                p.scroll_last = now;
                // Skip the very first delta (entry transient).
                if !p.scroll_deltas.is_empty() || delta < 200.0 {
                    p.scroll_deltas.push(delta);
                }
                p.scroll_y += p.scroll_dir * SCROLL_STEP_PX;
                if p.scroll_y < 0.0 {
                    p.scroll_y = 0.0;
                    p.scroll_dir = 1.0;
                }
                p.editor.clone()
            };
            let target = probe.borrow().scroll_y;
            editor.update(app, |ed, cx| ed.set_scroll_top(px(target), cx));
            // If clamped at the bottom (didn't advance), reverse direction.
            let actual = f32::from(editor.read(app).scroll_top());
            {
                let mut p = probe.borrow_mut();
                if p.scroll_dir > 0.0 && (target - actual) > 1.0 {
                    p.scroll_dir = -1.0;
                    p.scroll_y = actual;
                }
            }
            let probe2 = probe.clone();
            window.on_next_frame(move |window, app| step(probe2, window, app));
        }
        _ => {
            report(&probe.borrow());
            app.quit();
        }
    }
}

fn pct(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let i = ((sorted.len() as f64) * p) as usize;
    sorted[i.min(sorted.len() - 1)]
}

fn report(p: &Probe) {
    let mut t = p.typing.clone();
    t.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let mut s = p.scroll_deltas.clone();
    s.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let hitches = s.iter().filter(|d| **d > 1.5 * FRAME_MS).count();
    let hitch_pct = if s.is_empty() {
        0.0
    } else {
        100.0 * hitches as f64 / s.len() as f64
    };
    let out = serde_json::json!({
        "editor": "gpui-native",
        "openMs": (p.open_ms * 100.0).round() / 100.0,
        "typing": {
            "n": t.len(),
            "p50": (pct(&t, 0.5) * 100.0).round() / 100.0,
            "p95": (pct(&t, 0.95) * 100.0).round() / 100.0,
            "p99": (pct(&t, 0.99) * 100.0).round() / 100.0,
            "max": (t.last().copied().unwrap_or(0.0) * 100.0).round() / 100.0,
        },
        "scroll": {
            "frames": s.len(),
            "seconds": (s.iter().sum::<f64>() / 1000.0 * 100.0).round() / 100.0,
            "p50": (pct(&s, 0.5) * 100.0).round() / 100.0,
            "p95": (pct(&s, 0.95) * 100.0).round() / 100.0,
            "p99": (pct(&s, 0.99) * 100.0).round() / 100.0,
            "worstMs": (s.last().copied().unwrap_or(0.0) * 100.0).round() / 100.0,
            "hitches": hitches,
            "hitchPct": (hitch_pct * 100.0).round() / 100.0,
        },
    });
    println!("[perf] RESULT {}", serde_json::to_string_pretty(&out).unwrap());
}
