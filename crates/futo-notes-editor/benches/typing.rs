//! Typing latency benchmark: replay keystrokes through the pure
//! edit → damage-recompute → visible-range decoration path on a ~500KB doc.
//!
//! This is the headless path (no gpui shaping — `MonoLayout` stands in for the
//! real text system; the `gpui_smoke` tier validates the fake against real
//! shaping). Per keystroke it does the work the entity does on every input:
//! a rope edit, an INCREMENTAL block reclassify (`BlockMap::update_after` —
//! the same O(damage) path `MarkdownEditor::apply_to_buffer` runs), then
//! decorate + wrap the visible window around the caret. The `#[test]` guard
//! for CI lives in `tests/typing_bench.rs`; this harness PRINTS p50/p95 and
//! asserts nothing.

use std::time::{Duration, Instant};

use criterion::{black_box, criterion_group, criterion_main, Criterion};

use futo_notes_editor::buffer::{Buffer, ChangeSet};
use futo_notes_editor::decor::reveal::RevealState;
use futo_notes_editor::display::map::DisplayMap;
use futo_notes_editor::display::wrap::MonoLayout;
use futo_notes_editor::parse::block::BlockMap;

/// Lines above/below the caret that a viewport decorates.
const VIEWPORT_MARGIN: usize = 25;
const KEYSTROKES: usize = 200;

/// A realistic markdown block: headings, paragraphs with inline constructs,
/// bullet/ordered/task lists, a blockquote, a GFM table, and a fenced code
/// block. Repeated to ~500KB.
fn build_doc() -> String {
    let unit = r#"# Heading One

A paragraph with **bold**, *italic*, `code`, a [[wikilink]], a [link](https://example.com), and some #tags scattered around to keep the inline parser busy.

## Heading Two

- bullet item one
- bullet item two
- [ ] an open task
- [x] a done task

1. ordered one
2. ordered two
3. ordered three

> a blockquote line
> > a nested quote line

| Name | Center | Right |
| --- | :---: | ---: |
| alpha | beta | gamma |
| one | two | three |

```rust
let x = 1;
let y = x + 1;
```

Another padding paragraph so each repeated block spans many lines of realistic content in a large note that stresses the whole-document block scan.

"#;
    let mut doc = String::with_capacity(520_000);
    while doc.len() < 500_000 {
        doc.push_str(unit);
    }
    doc
}

/// One keystroke's full latency: insert a char, repair the block map
/// INCREMENTALLY (O(damage), not a whole-doc rebuild), then decorate + wrap
/// the visible window. `blocks` persists across keystrokes exactly as it does
/// on the editor entity.
fn keystroke_step(buffer: &mut Buffer, blocks: &mut BlockMap, at: usize) {
    let cs = ChangeSet::single(at..at, "", "x");
    let pre = BlockMap::pre_edit_span(buffer, &cs).unwrap();
    buffer.apply(&cs);
    blocks.update_after(buffer, &cs, pre);
    let caret_line = buffer.byte_to_line(at);
    let reveal = RevealState::caret(at);
    let note_ids: Vec<String> = Vec::new();
    let layout = MonoLayout;
    let map = DisplayMap::decorated(buffer, &layout, 80.0, blocks, reveal, &note_ids);
    let last_line = map.line_count().saturating_sub(1);
    let first = caret_line.saturating_sub(VIEWPORT_MARGIN);
    let last = (caret_line + VIEWPORT_MARGIN).min(last_line);
    for line in first..=last {
        black_box(map.build_line(line));
    }
}

/// A varied insertion offset that stays on a line start (a char boundary) and
/// spreads across the document.
fn varied_offset(buffer: &Buffer, i: usize) -> usize {
    let lines = buffer.len_lines().max(1);
    let line = (i.wrapping_mul(37)) % lines;
    buffer.line_start_byte(line)
}

fn bench_typing(c: &mut Criterion) {
    let doc = build_doc();

    // p50/p95 print (assert nothing) — the deliverable's headline numbers.
    let mut buffer = Buffer::new(&doc);
    let mut blocks = BlockMap::build(&buffer);
    let mut samples: Vec<Duration> = Vec::with_capacity(KEYSTROKES);
    for i in 0..KEYSTROKES {
        let at = varied_offset(&buffer, i);
        let start = Instant::now();
        keystroke_step(&mut buffer, &mut blocks, at);
        samples.push(start.elapsed());
    }
    samples.sort_unstable();
    let p50 = samples[samples.len() / 2];
    let p95 = samples[samples.len() * 95 / 100];
    println!(
        "typing replay: {}KB doc, {} keystrokes → p50={:?} p95={:?}",
        doc.len() / 1024,
        KEYSTROKES,
        p50,
        p95
    );

    c.bench_function("keystroke_edit_decorate_500kb", |b| {
        let mut buffer = Buffer::new(&doc);
        let mut blocks = BlockMap::build(&buffer);
        let mut i = 0usize;
        b.iter(|| {
            let at = varied_offset(&buffer, i);
            keystroke_step(black_box(&mut buffer), &mut blocks, at);
            i += 1;
        });
    });
}

criterion_group!(benches, bench_typing);
criterion_main!(benches);
