//! Scripted runs of the cases that are tedious to drive by hand. Each builds a fresh
//! world, runs the story, asserts the outcome, and returns a transcript + the end state
//! (so the user can keep poking at it interactively).

use crate::replica::{Replica, SEPARATION_MIN_AGE};
use crate::server::Server;
use std::time::Duration;

/// Comfortably past the severity gate — scenarios run instantly, real offline doesn't.
const AGED: Duration = Duration::from_secs(SEPARATION_MIN_AGE.as_secs() + 5);

pub struct World {
    pub server: Server,
    pub a: Replica,
    pub b: Replica,
}

pub const KEY: u64 = 0xF0F0_1234_5678_ABCD;

impl World {
    pub fn new() -> Self {
        World {
            server: Server::default(),
            a: Replica::new("A", KEY),
            b: Replica::new("B", KEY),
        }
    }

    pub fn sync_all(&mut self) {
        let _ = self.a.flush(&mut self.server);
        let _ = self.b.flush(&mut self.server);
        let _ = self.a.pull(&self.server);
        let _ = self.b.pull(&self.server);
    }

    pub fn settle(&mut self, rounds: usize) {
        for _ in 0..rounds {
            self.sync_all();
        }
    }

    pub fn converged(&self) -> bool {
        self.a.file == self.b.file
            && !self.a.unflushed()
            && !self.b.unflushed()
            && self.a.pull_offset == self.server.len()
            && self.b.pull_offset == self.server.len()
    }
}

pub fn run(n: usize) -> Option<(Vec<String>, World)> {
    match n {
        1 => Some(same_position_inserts()),
        2 => Some(same_line_edits()),
        3 => Some(long_divergence()),
        4 => Some(duplicate_delivery()),
        5 => Some(crash_retry()),
        6 => Some(external_edits()),
        7 => Some(snapshot_cold_sync()),
        8 => Some(separation_matrix()),
        9 => Some(severity_gate()),
        _ => None,
    }
}

pub const MENU: &str = "1 same-position  2 same-line  3 long divergence  4 dup delivery  5 crash+retry  6 external edits  7 snapshot/cold-sync  8 separation matrix  9 severity gate";

fn seeded(text: &str) -> (World, Vec<String>) {
    let mut w = World::new();
    w.a.insert(0, text);
    w.sync_all();
    let t = vec![format!("seed via A, synced: {:?}", text)];
    (w, t)
}

fn verdict(t: &mut Vec<String>, w: &World, pass: bool, claim: &str) {
    t.push(format!("A: {:?}", w.a.file));
    t.push(format!("B: {:?}", w.b.file));
    t.push(format!(
        "{} — {}",
        if pass && w.converged() { "PASS" } else { "FAIL" },
        claim
    ));
}

/// Both replicas insert different words at the SAME position while offline.
/// Non-interleaving: both words must come through intact, one after the other.
/// (Same-line separation applies here too — they land on separate lines.)
fn same_position_inserts() -> (Vec<String>, World) {
    let (mut w, mut t) = seeded("The fox jumped.");
    w.a.online = false;
    w.b.online = false;
    w.a.insert(4, "quick ");
    w.b.insert(4, "brown ");
    w.a.backdate_divergence(AGED);
    w.b.backdate_divergence(AGED);
    t.push("offline: A inserts \"quick \" at 4, B inserts \"brown \" at 4".into());
    w.a.online = true;
    w.b.online = true;
    w.settle(5);
    let pass = w.a.file.contains("quick") && w.a.file.contains("brown");
    verdict(&mut t, &w, pass, "both words intact, deterministic order, no interleaving");
    (t, w)
}

/// Concurrent edits inside the SAME line, one side insert-only, other a rewrite —
/// the case where diff3 declares a conflict but character-level merge is clean.
/// (Not insert-vs-insert-adjacent, so the separation policy correctly stays out.)
fn same_line_edits() -> (Vec<String>, World) {
    let (mut w, mut t) = seeded("The fox jumped over the dog.");
    w.a.online = false;
    w.b.online = false;
    w.a.insert(4, "quick brown ");
    let start = w.b.file.find("jumped").unwrap();
    w.b.delete(start, start + "jumped".len());
    w.b.insert(start, "leapt");
    t.push("offline: A inserts \"quick brown \", B rewrites jumped->leapt, same line".into());
    w.a.online = true;
    w.b.online = true;
    w.settle(5);
    let pass = w.a.file == "The quick brown fox leapt over the dog.";
    verdict(&mut t, &w, pass, "clean char-level merge where diff3 would conflict");
    (t, w)
}

/// A week apart: many edits on both sides, then reconnect. Reports patch sizes.
fn long_divergence() -> (Vec<String>, World) {
    let (mut w, mut t) = seeded("notes:\n");
    w.a.online = false;
    w.b.online = false;
    for i in 0..40 {
        let len = w.a.doc_len();
        w.a.insert(len, &format!("A's line {i}\n"));
    }
    for i in 0..40 {
        w.b.insert(7, &format!("B's line {i}\n"));
    }
    t.push("offline week: 40 appends on A, 40 prepends on B".into());
    w.a.online = true;
    w.b.online = true;
    let sa = w.a.flush(&mut w.server).unwrap().unwrap_or(0);
    let sb = w.b.flush(&mut w.server).unwrap().unwrap_or(0);
    w.settle(3);
    t.push(format!(
        "catch-up: A's patch {sa} B, B's patch {sb} B ({} chars of merged text)",
        w.a.doc_len()
    ));
    let pass =
        w.a.file.matches("A's line").count() == 40 && w.a.file.matches("B's line").count() == 40;
    t.push(format!("A: <{} chars>", w.a.doc_len()));
    t.push(format!("B: <{} chars>", w.b.doc_len()));
    t.push(format!(
        "{} — all 80 edits present after a week apart",
        if pass && w.converged() { "PASS" } else { "FAIL" }
    ));
    (t, w)
}

/// The same frames delivered twice must change nothing (idempotency, client side).
fn duplicate_delivery() -> (Vec<String>, World) {
    let (mut w, mut t) = seeded("hello");
    w.a.insert(5, " world");
    let _ = w.a.flush(&mut w.server);
    let _ = w.a.pull(&w.server);
    let _ = w.b.pull(&w.server);
    let before = w.b.file.clone();
    w.b.pull_offset = w.server.first_seq(); // simulate a re-delivery of the retained log
    let n = w.b.pull(&w.server).unwrap();
    t.push(format!("re-delivered all {n} frames to B"));
    let pass = w.b.file == before;
    verdict(&mut t, &w, pass, "duplicate delivery is a no-op");
    (t, w)
}

/// Crash after the server accepted the frame but before the ack hit the journal.
/// The retry re-sends the SAME frame_id and the server dedupes it — no duplicate
/// frame on the log, no duplicated text.
fn crash_retry() -> (Vec<String>, World) {
    let (mut w, mut t) = seeded("draft: ");
    w.a.insert(7, "important paragraph");
    let _ = w.a.flush(&mut w.server);
    w.a.crash_and_restore(true); // ack lost: journal still holds the pending frame
    t.push("A flushed, then crashed losing the ack; journal holds the same frame".into());
    let _ = w.a.flush(&mut w.server); // retry sends the identical frame_id
    t.push(format!(
        "A retried; server frames: {} (dedup hits: {})",
        w.server.len(),
        w.server.dup_hits
    ));
    w.settle(2);
    let pass = w.a.file == "draft: important paragraph"
        && w.a.file.matches("important").count() == 1
        && w.server.len() == 2
        && w.server.dup_hits == 1;
    verdict(&mut t, &w, pass, "retry deduped server-side: no loss, no duplication, no extra frame");
    (t, w)
}

/// Both devices' note files were edited OUTSIDE the app while offline; the import
/// path (diff -> synthesized ops) reconciles them like any other edits.
fn external_edits() -> (Vec<String>, World) {
    let (mut w, mut t) = seeded("shopping: milk, bread, eggs\n");
    w.a.online = false;
    w.b.online = false;
    w.a.external_edit("shopping: oat milk, bread, eggs\n");
    w.b.external_edit("shopping: milk, bread, eggs, coffee\n");
    t.push("offline: A's file edited externally (milk->oat milk), B's too (+coffee)".into());
    w.a.online = true;
    w.b.online = true;
    w.settle(5);
    let pass = w.a.file == "shopping: oat milk, bread, eggs, coffee\n";
    verdict(&mut t, &w, pass, "external edits imported as ops and merged cleanly");
    (t, w)
}

/// 30 flushed edits, then a snapshot: a cold-syncing client downloads the compact
/// snapshot instead of replaying every frame, and the server GC's the covered frames.
fn snapshot_cold_sync() -> (Vec<String>, World) {
    let (mut w, mut t) = seeded("journal:\n");
    for i in 0..30 {
        let len = w.a.doc_len();
        w.a.insert(len, &format!("entry {i}: wrote some words today\n"));
        let _ = w.a.flush(&mut w.server);
    }
    let _ = w.b.pull(&w.server);
    let _ = w.a.pull(&w.server);
    t.push(format!(
        "30 edit+flush rounds: {} frames, {} B on the wire",
        w.server.len(),
        w.server.retained_frame_bytes()
    ));

    let mut c1 = Replica::new("C1", KEY);
    let _ = c1.pull(&w.server);
    t.push(format!("cold sync BEFORE snapshot: C1 downloaded {} B (all frames)", c1.downloaded_bytes));

    let snap = w.a.snapshot(&mut w.server).unwrap();
    t.push(format!(
        "A snapshots @{}: {snap} B; server GC'd to {} retained frames",
        w.server.snapshot_watermark(),
        w.server.len() - w.server.first_seq()
    ));

    let mut c2 = Replica::new("C2", KEY);
    let _ = c2.pull(&w.server);
    t.push(format!("cold sync AFTER snapshot: C2 downloaded {} B (snapshot only)", c2.downloaded_bytes));

    let pass = c1.file == w.a.file
        && c2.file == w.a.file
        && w.server.len() == w.server.first_seq() // all frames GC'd
        && c2.downloaded_bytes < c1.downloaded_bytes;
    t.push(format!("A: <{} chars>", w.a.doc_len()));
    t.push(format!(
        "{} — cold sync converges both ways; snapshot smaller than the frame log",
        if pass && w.converged() { "PASS" } else { "FAIL" }
    ));
    (t, w)
}

/// The user-reported matrix: concurrent additions to the same line must land on
/// DIFFERENT lines in every offline lineup; sequential (online) additions stay inline.
fn separation_matrix() -> (Vec<String>, World) {
    let mut t: Vec<String> = Vec::new();
    let mut pass = true;

    let separated = |w: &World| -> bool {
        w.a.file == w.b.file
            && w.a.file.contains("alpha")
            && w.a.file.contains("beta")
            && w.a.file.lines().count() >= 2
            && !w.a.file.lines().any(|l| l.contains("alpha") && l.contains("beta"))
    };

    // (a) both offline, A edits first
    let (mut w, _) = seeded("The fox");
    w.a.online = false;
    w.b.online = false;
    w.a.insert(7, " alpha");
    w.b.insert(7, " beta");
    w.a.backdate_divergence(AGED);
    w.b.backdate_divergence(AGED);
    w.a.online = true;
    w.b.online = true;
    w.settle(6);
    let ok = separated(&w) && w.converged();
    pass &= ok;
    t.push(format!("(a) both offline, A first : {:?} {}", w.a.file, if ok { "ok" } else { "FAIL" }));

    // (b) both offline, reversed flush order
    let (mut w, _) = seeded("The fox");
    w.a.online = false;
    w.b.online = false;
    w.b.insert(7, " beta");
    w.a.insert(7, " alpha");
    w.a.backdate_divergence(AGED);
    w.b.backdate_divergence(AGED);
    w.a.online = true;
    w.b.online = true;
    for _ in 0..6 {
        let _ = w.b.flush(&mut w.server);
        let _ = w.a.flush(&mut w.server);
        let _ = w.b.pull(&w.server);
        let _ = w.a.pull(&w.server);
    }
    let ok = separated(&w) && w.converged();
    pass &= ok;
    t.push(format!("(b) both offline, B flushes first: {:?} {}", w.a.file, if ok { "ok" } else { "FAIL" }));

    // (c) asymmetric: B online (flushes immediately), A offline — still concurrent
    let (mut w, _) = seeded("The fox");
    w.a.online = false;
    w.b.insert(7, " beta");
    let _ = w.b.flush(&mut w.server);
    w.a.insert(7, " alpha");
    w.a.backdate_divergence(AGED);
    w.a.online = true;
    w.settle(6);
    let ok = separated(&w) && w.converged();
    pass &= ok;
    t.push(format!("(c) A offline, B online : {:?} {}", w.a.file, if ok { "ok" } else { "FAIL" }));

    // (d) control: sequential edits (A syncs before B edits) stay on ONE line
    let (mut w, _) = seeded("The fox");
    w.a.insert(7, " alpha");
    w.settle(2);
    w.b.insert(w.b.doc_len(), " beta");
    w.settle(2);
    let ok = w.a.file == w.b.file && w.a.file.lines().count() == 1 && w.converged();
    pass &= ok;
    t.push(format!("(d) sequential (control) : {:?} {}", w.a.file, if ok { "ok, stays inline" } else { "FAIL" }));

    let w_last = {
        let (w, _) = seeded("The fox");
        w
    };
    t.push(format!(
        "{} — concurrent same-line additions separate onto different lines in every lineup; sequential stays inline",
        if pass { "PASS" } else { "FAIL" }
    ));
    (t, w_last)
}

/// The severity gate: the IDENTICAL concurrent lineup merges inline when the
/// divergence is fresh (a mid-co-typing connection blip), and separates only once
/// it's old enough to be a real ships-in-the-night episode.
fn severity_gate() -> (Vec<String>, World) {
    let mut t: Vec<String> = Vec::new();
    let mut pass = true;

    // Fresh divergence (a blip): must converge INLINE, no separation.
    let (mut w, _) = seeded("The fox");
    w.a.online = false;
    w.b.online = false;
    w.a.insert(7, " alpha");
    w.b.insert(7, " beta");
    w.a.online = true;
    w.b.online = true;
    w.settle(6);
    let ok = w.converged()
        && w.a.file.contains("alpha")
        && w.a.file.contains("beta")
        && w.a.file.lines().count() == 1;
    pass &= ok;
    t.push(format!(
        "blip (below gate) : {:?} {}",
        w.a.file,
        if ok { "ok, merged inline" } else { "FAIL" }
    ));

    // Same lineup aged past the gate: must separate.
    let (mut w, _) = seeded("The fox");
    w.a.online = false;
    w.b.online = false;
    w.a.insert(7, " alpha");
    w.b.insert(7, " beta");
    w.a.backdate_divergence(AGED);
    w.b.backdate_divergence(AGED);
    w.a.online = true;
    w.b.online = true;
    w.settle(6);
    let ok = w.converged()
        && w.a.file.lines().count() >= 2
        && !w.a.file.lines().any(|l| l.contains("alpha") && l.contains("beta"));
    pass &= ok;
    t.push(format!(
        "aged  (past gate) : {:?} {}",
        w.a.file,
        if ok { "ok, separated" } else { "FAIL" }
    ));

    t.push(format!(
        "{} — separation fires only on aged divergence; co-typing blips merge inline",
        if pass { "PASS" } else { "FAIL" }
    ));
    (t, w)
}
