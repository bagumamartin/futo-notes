//! CI catastrophic-regression guard for typing latency. Mirrors the replay in
//! `benches/typing.rs` (pure edit → INCREMENTAL block reclassify →
//! visible-range decoration on a ~500KB doc) but runs under `cargo test` with
//! a relaxed p95 threshold, so a pathological regression fails CI even without
//! `cargo bench`. The precise p50/p95 numbers come from the criterion harness.

use std::time::{Duration, Instant};

use futo_notes_editor::buffer::{Buffer, ChangeSet};
use futo_notes_editor::decor::reveal::RevealState;
use futo_notes_editor::display::map::DisplayMap;
use futo_notes_editor::display::wrap::MonoLayout;
use futo_notes_editor::parse::block::BlockMap;

const VIEWPORT_MARGIN: usize = 25;
const KEYSTROKES: usize = 40;
/// Catastrophic-regression budget (debug). Since M8 the per-keystroke block
/// reclassify is INCREMENTAL (`BlockMap::update_after`): a keystroke touches
/// only the damaged prefix plus the ripple to carry convergence, so the cost
/// is dominated by the ~1ms of visible-range decoration, NOT a whole-doc
/// scan (debug p50 fell from ~87ms to ~1ms on this 500KB doc). The budget is
/// held well above that floor so it only trips on a regression that
/// reintroduces an O(doc) per-keystroke pass — with ample headroom for a slow
/// CI box. The precise p50/p95 come from `cargo bench`.
const P95_BUDGET: Duration = Duration::from_millis(30);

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
        std::hint::black_box(map.build_line(line));
    }
}

fn varied_offset(buffer: &Buffer, i: usize) -> usize {
    let lines = buffer.len_lines().max(1);
    buffer.line_start_byte((i.wrapping_mul(37)) % lines)
}

#[test]
fn typing_p95_under_catastrophic_budget() {
    let doc = build_doc();
    assert!(doc.len() >= 500_000, "benchmark doc must be ~500KB");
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
    assert!(
        p95 < P95_BUDGET,
        "per-keystroke p95 {p95:?} exceeded the {P95_BUDGET:?} catastrophic-regression budget"
    );
}
