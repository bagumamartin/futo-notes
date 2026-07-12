//! Headless large-note render bench for the editor-decision A/B (P1-7/P2-9).
//!
//! The real gpui desktop window is frame-callback-throttled when not the
//! interactively-focused surface (native Wayland delivers no frames; XWayland
//! pins to ~15fps), so the `FUTO_PERF_PROBE` in-app probe cannot measure true
//! keystroke→frame latency in an automated run. This bench instead drives the
//! REAL `MarkdownEditor` entity through gpui's `TestAppContext` window and
//! times each synchronous `run_until_parked` (a full layout + element
//! prepaint/paint + scene build). No compositor is involved, so the numbers are
//! throttle-free and reproducible.
//!
//! Caveat: the test text system is gpui's deterministic fake monospace shaper,
//! not Cosmic-text, so absolute costs UNDERESTIMATE real font shaping. Real
//! shaping is viewport-bounded (only visible lines are shaped — see
//! `element.rs`), so this bench's value is isolating the STRUCTURAL O(doc) cost
//! (the whole-document height walk, damage handling, viewport slicing) that
//! determines whether the editor scales to 10k lines at all.
//!
//! `#[ignore]` by default; run with:
//!   cargo test -p futo-notes-gpui --test perf_headless --release -- --ignored --nocapture

use std::time::Instant;

use gpui::{px, size, EntityInputHandler, TestAppContext};

use futo_notes_editor::{EditorStyle, MarkdownEditor};

fn build_doc() -> String {
    let mut lines: Vec<String> = vec![
        "# 10k Stress Note".into(),
        String::new(),
        "Perf A/B fixture. Tags: #perf #stress #desktop".into(),
        String::new(),
    ];
    let mut section = 0;
    while lines.len() < 10_000 {
        section += 1;
        lines.push(format!("## Section {section}"));
        lines.push(String::new());
        lines.push(format!("Some plain prose paragraph number {section} that wraps a bit and carries text for the layout engine to shape and measure across the viewport width here."));
        lines.push(String::new());
        lines.push("- first bullet item in the list".into());
        lines.push("- second bullet with **bold** and *italic* and `code` spans".into());
        lines.push("- third bullet mentioning a [[Wikilink]] and #tag".into());
        lines.push(String::new());
        lines.push("- [ ] an unchecked task item to do later".into());
        lines.push("- [x] a completed task item already done".into());
        lines.push(String::new());
        lines.push("> a blockquote line giving some context".into());
        lines.push(String::new());
        lines.push("```rust".into());
        lines.push(format!("fn section_{section}() -> usize {{"));
        lines.push(format!("    let n = {section};"));
        lines.push("    n * 2 + 1".into());
        lines.push("}".into());
        lines.push("```".into());
        lines.push(String::new());
        lines.push(format!("Closing paragraph for section {section}."));
        lines.push(String::new());
    }
    lines.truncate(10_000);
    lines.join("\n") + "\n"
}

fn pct(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let i = ((sorted.len() as f64) * p) as usize;
    (sorted[i.min(sorted.len() - 1)] * 100.0).round() / 100.0
}

fn report(label: &str, mut v: Vec<f64>) {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    println!(
        "[headless] {label}: n={} p50={} p95={} p99={} max={} (ms)",
        v.len(),
        pct(&v, 0.5),
        pct(&v, 0.95),
        pct(&v, 0.99),
        (v.last().copied().unwrap_or(0.0) * 100.0).round() / 100.0,
    );
}

#[gpui::test]
#[ignore]
fn headless_10k_render_cost(cx: &mut TestAppContext) {
    let doc = build_doc();
    let lines = doc.lines().count();
    println!("[headless] doc: {lines} lines, {} bytes", doc.len());

    // Start empty, size a realistic viewport, settle.
    let (editor, vcx) = cx.add_window_view(|_, cx| {
        MarkdownEditor::new("", EditorStyle::default_for_tests(), cx)
    });
    vcx.simulate_resize(size(px(1000.), px(800.)));
    vcx.run_until_parked();

    // OPEN: set the 10k content, time the first full layout+paint.
    let t0 = Instant::now();
    editor.update(vcx, |ed, cx| ed.set_content(&doc, cx));
    vcx.run_until_parked();
    let open_ms = t0.elapsed().as_secs_f64() * 1000.0;
    println!("[headless] open (set_content→parked): {:.2} ms", open_ms);

    // Place the caret a few lines down (inline decoration region).
    editor.update(vcx, |ed, cx| ed.set_selection(40, 40, cx));
    vcx.run_until_parked();

    // TYPING: 200 single-char inserts through the real IME/keystroke path,
    // each closed on the synchronous re-render.
    let mut typing = Vec::with_capacity(200);
    for _ in 0..200 {
        let t = Instant::now();
        vcx.update(|window, app| {
            editor.update(app, |ed, cx| ed.replace_text_in_range(None, "a", window, cx));
        });
        vcx.run_until_parked();
        typing.push(t.elapsed().as_secs_f64() * 1000.0);
    }
    report("typing (keystroke→re-render)", typing);

    // SCROLL: step the offset down/up across the document, timing each
    // re-render (the viewport slice + whole-doc height walk).
    let mut scroll = Vec::with_capacity(300);
    let mut y = 0.0f32;
    let mut dir = 1.0f32;
    for _ in 0..300 {
        y += dir * 800.0;
        if y < 0.0 {
            y = 0.0;
            dir = 1.0;
        }
        let t = Instant::now();
        editor.update(vcx, |ed, cx| ed.set_scroll_top(px(y), cx));
        vcx.run_until_parked();
        scroll.push(t.elapsed().as_secs_f64() * 1000.0);
        let actual = vcx.update(|_window, app| f32::from(editor.read(app).scroll_top()));
        if dir > 0.0 && (y - actual) > 1.0 {
            dir = -1.0;
            y = actual;
        }
    }
    report("scroll (set_scroll_top→re-render)", scroll);
}
