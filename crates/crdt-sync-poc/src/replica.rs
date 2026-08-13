//! One device. Wraps a diamond-types oplog + branch, a materialized "file", a durable
//! journal (for crash simulation), and the push/pull protocol against the opaque log.
//!
//! Protocol state, mirroring the real design:
//!   - `acked`         frontier the server has durably confirmed
//!   - `pending_frame` the journaled sealed frame awaiting append (stable frame_id, so a
//!                     crash-retry re-sends the SAME frame and the server dedupes it)
//!   - `pull_offset`   how far into the server log we've applied
//! Push = encode_from(acked) -> seal -> journal -> append -> ack. Pull = (bootstrap from
//! snapshot if below the server's retained tail) -> decode_and_add each frame (idempotent).
//!
//! Also implements the same-line separation policy: concurrent additions to the same
//! line, made during *offline* divergence, get a newline inserted between them at merge
//! time. Exactly-once via "first span repairs immediately; second span watches two sync
//! rounds and repairs only if no repair arrived". The junction is found by EVENT-GRAPH
//! ATTRIBUTION — replaying the transformed ops since the divergence frontier
//! (`iter_xf_operations_from`) tags every merged char as base/mine/theirs exactly, no
//! text diffing. A SEVERITY GATE (divergence must be ≥8s old) keeps a brief connection
//! blip during live co-typing from ever triggering separation; scenarios backdate to
//! cross it instantly.

use crate::crypto::{self, Key};
use crate::server::Server;
use diamond_types::Frontier;
use diamond_types::list::encoding::EncodeOptions;
use diamond_types::list::operation::ListOpKind;
use diamond_types::list::{ListBranch, ListOpLog};
use std::time::{Duration, Instant};

/// Divergence younger than this merges inline — the separation policy only fires on
/// real ships-in-the-night episodes, never a mid-co-typing connection blip.
pub const SEPARATION_MIN_AGE: Duration = Duration::from_secs(8);

pub struct PendingFrame {
    pub id: u64,
    pub sealed: Vec<u8>,
    covers: Frontier,
}

struct Divergence {
    /// The frontier everything since diverged from — the attribution replay's `from`.
    base_frontier: Frontier,
    started: Instant,
    offline: bool,
    edited: bool,
}

struct RepairWatch {
    junction: usize,
    expect: String,
    rounds: u8,
}

#[derive(Clone)]
struct Journal {
    oplog_bytes: Vec<u8>,
    pull_offset: u64,
    acked: Frontier,
    local_pending: bool,
    pending_frame: Option<(u64, Vec<u8>, Frontier)>,
    next_frame_ctr: u64,
}

pub struct Replica {
    pub name: String,
    key: Key,
    oplog: ListOpLog,
    branch: ListBranch,
    agent: u32,
    /// The materialized note "on disk".
    pub file: String,
    acked: Frontier,
    /// Local ops newer than the pending frame / last flush.
    local_pending: bool,
    pending_frame: Option<PendingFrame>,
    next_frame_ctr: u64,
    pub pull_offset: u64,
    pub online: bool,
    pub downloaded_bytes: u64,
    divergence: Option<Divergence>,
    watch: Option<RepairWatch>,
    journal: Journal,
    /// Journal as it stood when the pending frame was created, BEFORE the ack was
    /// recorded — what disk would hold if we died in the send->ack window.
    preack_journal: Option<Journal>,
    pub events: Vec<String>,
}

fn fnv(name: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in name.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

impl Replica {
    pub fn new(name: &str, key: Key) -> Self {
        let mut oplog = ListOpLog::new();
        let agent = oplog.get_or_create_agent_id(name);
        let branch = ListBranch::new_at_tip(&oplog);
        let journal = Journal {
            oplog_bytes: oplog.encode(&EncodeOptions::full()),
            pull_offset: 0,
            acked: Frontier::root(),
            local_pending: false,
            pending_frame: None,
            next_frame_ctr: 0,
        };
        Replica {
            name: name.to_string(),
            key,
            oplog,
            branch,
            agent,
            file: String::new(),
            acked: Frontier::root(),
            local_pending: false,
            pending_frame: None,
            next_frame_ctr: 0,
            pull_offset: 0,
            online: true,
            downloaded_bytes: 0,
            divergence: None,
            watch: None,
            journal,
            preack_journal: None,
            events: Vec::new(),
        }
    }

    fn note(&mut self, msg: String) {
        self.events.push(msg);
        if self.events.len() > 6 {
            self.events.remove(0);
        }
    }

    fn materialize(&mut self) {
        self.branch.merge(&self.oplog, self.oplog.local_frontier_ref());
        self.file = self.branch.content().to_string();
        assert_eq!(
            self.file,
            self.branch.content().to_string(),
            "{}: file diverged from CRDT text",
            self.name
        );
    }

    fn write_journal(&mut self) {
        self.journal = Journal {
            oplog_bytes: self.oplog.encode(&EncodeOptions::full()),
            pull_offset: self.pull_offset,
            acked: self.acked.clone(),
            local_pending: self.local_pending,
            pending_frame: self
                .pending_frame
                .as_ref()
                .map(|p| (p.id, p.sealed.clone(), p.covers.clone())),
            next_frame_ctr: self.next_frame_ctr,
        };
    }

    pub fn doc_len(&self) -> usize {
        self.file.chars().count()
    }

    // ---- local edits -------------------------------------------------------

    fn begin_divergence(&mut self) {
        if self.divergence.is_none() {
            self.divergence = Some(Divergence {
                base_frontier: self.oplog.local_frontier(),
                started: Instant::now(),
                offline: false,
                edited: false,
            });
        }
        if let Some(d) = &mut self.divergence {
            d.offline |= !self.online;
        }
    }

    fn after_local_edit(&mut self) {
        self.local_pending = true;
        self.materialize();
        if let Some(d) = &mut self.divergence {
            d.edited = true;
        }
        self.write_journal();
    }

    /// Test hook: scenarios run instantly, so they age the divergence to cross the
    /// severity gate the way real offline time would.
    pub fn backdate_divergence(&mut self, by: Duration) {
        if let Some(d) = &mut self.divergence {
            if let Some(earlier) = d.started.checked_sub(by) {
                d.started = earlier;
            }
        }
    }

    /// Raw op insert that bypasses divergence tracking (used by the repair pass).
    fn raw_insert(&mut self, pos: usize, text: &str) {
        let pos = pos.min(self.doc_len());
        self.oplog.add_insert(self.agent, pos, text);
        self.local_pending = true;
        self.materialize();
        self.write_journal();
    }

    pub fn insert(&mut self, pos: usize, text: &str) {
        let pos = pos.min(self.doc_len());
        self.begin_divergence();
        self.oplog.add_insert(self.agent, pos, text);
        self.after_local_edit();
        self.note(format!("insert {:?} at {pos}", text));
    }

    pub fn delete(&mut self, start: usize, end: usize) {
        let len = self.doc_len();
        let (start, end) = (start.min(len), end.min(len));
        if start >= end {
            return;
        }
        self.begin_divergence();
        self.oplog.add_delete_without_content(self.agent, start..end);
        self.after_local_edit();
        self.note(format!("delete {start}..{end}"));
    }

    /// "The file changed under us" — prefix/suffix diff, synthesized into ordinary ops.
    pub fn external_edit(&mut self, new_text: &str) {
        let pre = self.file.clone();
        let (pos, del, ins) = simple_diff(&pre, new_text);
        if del == 0 && ins.is_empty() {
            return;
        }
        self.begin_divergence();
        if del > 0 {
            self.oplog.add_delete_without_content(self.agent, pos..pos + del);
        }
        if !ins.is_empty() {
            self.oplog.add_insert(self.agent, pos, &ins);
        }
        self.after_local_edit();
        self.note(format!("external edit imported (~{} chars)", ins.len()));
    }

    pub fn unflushed(&self) -> bool {
        self.local_pending || self.pending_frame.is_some()
    }

    // ---- push --------------------------------------------------------------

    /// Two crash-safe steps: (1) capture ops past `acked` into a journaled frame with a
    /// stable frame_id; (2) append it. A crash between the two re-sends the SAME frame,
    /// which the server's frame_id index dedupes.
    pub fn flush(&mut self, server: &mut Server) -> Result<Option<usize>, &'static str> {
        if !self.online {
            return Err("offline");
        }
        if self.pending_frame.is_none() && self.local_pending {
            let patch = self.oplog.encode_from(&EncodeOptions::patch(), self.acked.as_ref());
            self.next_frame_ctr += 1;
            self.pending_frame = Some(PendingFrame {
                id: (fnv(&self.name) << 32) | self.next_frame_ctr,
                sealed: crypto::seal(self.key, &patch),
                covers: self.oplog.local_frontier(),
            });
            self.local_pending = false;
            self.write_journal(); // durable BEFORE the network send
            self.preack_journal = Some(self.journal.clone());
        }
        let Some(pf) = self.pending_frame.take() else {
            return Ok(None);
        };
        let size = pf.sealed.len();
        let (_, was_new) = server.append(pf.id, pf.sealed.clone());
        self.acked = pf.covers.clone();
        self.write_journal();
        self.note(if was_new {
            format!("flush: 1 frame, {size} B")
        } else {
            format!("flush retry: server already had frame (deduped)")
        });
        Ok(Some(size))
    }

    // ---- pull --------------------------------------------------------------

    /// Bootstrap from the snapshot if our offset predates the retained tail, then apply
    /// every frame past our offset. Duplicates and our own frames are no-ops. Runs the
    /// same-line repair policy when this pull merged an offline divergence.
    pub fn pull(&mut self, server: &Server) -> Result<usize, &'static str> {
        if !self.online {
            return Err("offline");
        }
        if self.pull_offset < server.first_seq() {
            let (watermark, blob) = server.snapshot().ok_or("log GC'd and no snapshot")?;
            let plaintext = crypto::open(self.key, blob);
            self.oplog.decode_and_add(&plaintext).map_err(|_| "bad snapshot")?;
            self.downloaded_bytes += blob.len() as u64;
            self.pull_offset = watermark;
            self.note(format!("bootstrap from snapshot @{watermark} ({} B)", blob.len()));
        }
        let frames = server.read_from(self.pull_offset);
        let n = frames.len();
        for frame in frames {
            let plaintext = crypto::open(self.key, &frame.ciphertext);
            self.oplog.decode_and_add(&plaintext).map_err(|_| "bad frame")?;
            self.downloaded_bytes += frame.ciphertext.len() as u64;
        }
        self.pull_offset = server.len();
        self.materialize();
        if !self.unflushed() {
            self.acked = self.oplog.local_frontier();
        }
        self.tick_repair_watch();
        if n > 0 {
            self.evaluate_repair();
            self.note(format!("pull: {n} frame(s)"));
        } else if !self.unflushed() {
            // Fully synced with nothing merged: any tracked divergence was ours alone.
            self.divergence = None;
        }
        self.write_journal();
        Ok(n)
    }

    // ---- same-line separation policy ----------------------------------------

    /// After a merge, if my offline-made insertion and the arriving insertion are
    /// adjacent on one line, separate them with a newline. First span repairs now;
    /// second span waits two rounds for the other side's repair before acting.
    ///
    /// The junction comes from event-graph attribution: replay the transformed ops
    /// since the divergence frontier and tag every merged char base/mine/theirs.
    /// Exact — shared whitespace can't shift it the way a text diff could.
    fn evaluate_repair(&mut self) {
        let Some(div) = self.divergence.take() else { return };
        if !div.offline || !div.edited {
            return;
        }
        // Severity gate: only a divergence that lived long enough to be a real
        // ships-in-the-night episode separates; a mid-co-typing blip merges inline.
        if div.started.elapsed() < SEPARATION_MIN_AGE {
            return;
        }
        #[derive(Clone, Copy, PartialEq)]
        enum Tag {
            Base,
            Mine,
            Theirs,
        }
        let base_len = self
            .oplog
            .checkout(div.base_frontier.as_ref())
            .content()
            .to_string()
            .chars()
            .count();
        let mut tags = vec![Tag::Base; base_len];
        for (lv_range, op) in self
            .oplog
            .iter_xf_operations_from(div.base_frontier.as_ref(), self.oplog.local_frontier_ref())
        {
            let Some(op) = op else { return }; // concurrent deletes — out of policy scope
            if op.kind == ListOpKind::Del {
                return; // insert-only policy (matches the previous scope)
            }
            let mut authors = self
                .oplog
                .iter_remote_mappings_range(lv_range)
                .map(|span| span.0 == self.name);
            let Some(mine) = authors.next() else { return };
            if authors.any(|m| m != mine) {
                return; // one transformed op spanning agents — bail rather than guess
            }
            let tag = if mine { Tag::Mine } else { Tag::Theirs };
            let pos = op.loc.span.start.min(tags.len());
            let len = op.loc.span.end - op.loc.span.start;
            tags.splice(pos..pos, std::iter::repeat(tag).take(len));
        }
        if tags.len() != self.file.chars().count() {
            return; // replay out of step with the doc — bail rather than guess
        }
        let runs = |want: Tag| -> Vec<(usize, usize)> {
            let mut out: Vec<(usize, usize)> = Vec::new();
            for (i, t) in tags.iter().enumerate() {
                if *t == want {
                    match out.last_mut() {
                        Some(r) if r.1 == i => r.1 = i + 1,
                        _ => out.push((i, i + 1)),
                    }
                }
            }
            out
        };
        let (mine_runs, theirs_runs) = (runs(Tag::Mine), runs(Tag::Theirs));
        if mine_runs.len() != 1 || theirs_runs.len() != 1 {
            return; // single-span-per-side scope
        }
        let ((m_start, m_end), (t_start, t_end)) = (mine_runs[0], theirs_runs[0]);
        let (junction, my_first) = if m_end == t_start {
            (m_end, true)
        } else if t_end == m_start {
            (t_end, false)
        } else {
            return; // not adjacent — nothing to separate
        };
        let chars: Vec<char> = self.file.chars().collect();
        let same_line = junction > 0
            && junction < chars.len()
            && chars[junction - 1] != '\n'
            && chars[junction] != '\n';
        if !same_line {
            return;
        }
        if my_first {
            self.raw_insert(junction, "\n");
            self.note("repair: separated concurrent same-line additions".into());
        } else {
            let expect = self.file.clone();
            self.watch = Some(RepairWatch { junction, expect, rounds: 2 });
        }
    }

    fn tick_repair_watch(&mut self) {
        let Some(mut w) = self.watch.take() else { return };
        if self.file != w.expect {
            // Something arrived. If it was the other side's newline at our junction,
            // the repair is done; anything else, bail rather than guess.
            return;
        }
        w.rounds -= 1;
        if w.rounds == 0 {
            self.raw_insert(w.junction, "\n");
            self.note("repair (fallback): separated concurrent same-line additions".into());
        } else {
            self.watch = Some(w);
        }
    }

    // ---- snapshots -----------------------------------------------------------

    /// Produce and upload a snapshot covering everything up to our offset. Requires
    /// being fully synced (flush-first rule). Self-checks the blob before upload.
    pub fn snapshot(&mut self, server: &mut Server) -> Result<usize, &'static str> {
        if !self.online {
            return Err("offline");
        }
        if self.unflushed() || self.pull_offset != server.len() {
            return Err("not fully synced — flush and pull first");
        }
        let blob = self.oplog.encode(&EncodeOptions::full());
        // Self-check: the bytes we're about to upload must decode to our exact text.
        let check = ListOpLog::load_from(&blob).map_err(|_| "snapshot self-check: decode failed")?;
        if ListBranch::new_at_tip(&check).content().to_string() != self.file {
            return Err("snapshot self-check: content mismatch");
        }
        let size = blob.len();
        let accepted = server.put_snapshot(self.pull_offset, crypto::seal(self.key, &blob));
        self.note(format!(
            "snapshot @{} ({size} B){}",
            self.pull_offset,
            if accepted { "" } else { " — server had newer, dropped" }
        ));
        Ok(size)
    }

    // ---- crash ---------------------------------------------------------------

    /// Throw away ALL in-memory state, restore from the journal. `lose_ack` simulates
    /// dying after the server append but before the ack was journaled: the journaled
    /// pending frame is re-sent with the same frame_id and the server dedupes it.
    pub fn crash_and_restore(&mut self, lose_ack: bool) {
        // lose_ack restores the journal as it stood BEFORE the ack write — the pending
        // frame is still in it, so the retry re-sends the same frame_id.
        let j = if lose_ack {
            self.preack_journal.clone().unwrap_or_else(|| self.journal.clone())
        } else {
            self.journal.clone()
        };
        let mut oplog = ListOpLog::load_from(&j.oplog_bytes).expect("journal corrupt");
        let agent = oplog.get_or_create_agent_id(&self.name);
        self.branch = ListBranch::new_at_tip(&oplog);
        self.file = self.branch.content().to_string();
        self.oplog = oplog;
        self.agent = agent;
        self.pull_offset = j.pull_offset;
        self.acked = j.acked.clone();
        self.local_pending = j.local_pending;
        self.next_frame_ctr = j.next_frame_ctr;
        self.pending_frame = j
            .pending_frame
            .as_ref()
            .map(|(id, sealed, covers)| PendingFrame {
                id: *id,
                sealed: sealed.clone(),
                covers: covers.clone(),
            });
        self.divergence = None;
        self.watch = None;
        self.journal = j;
        self.note(format!(
            "CRASHED + restored from journal{}",
            if lose_ack { " (ack lost)" } else { "" }
        ));
    }
}

/// Char-coordinate prefix/suffix diff: returns (pos, deleted_count, inserted_text).
pub fn simple_diff(old: &str, new: &str) -> (usize, usize, String) {
    let old: Vec<char> = old.chars().collect();
    let new: Vec<char> = new.chars().collect();
    let mut prefix = 0;
    while prefix < old.len() && prefix < new.len() && old[prefix] == new[prefix] {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < old.len() - prefix
        && suffix < new.len() - prefix
        && old[old.len() - 1 - suffix] == new[new.len() - 1 - suffix]
    {
        suffix += 1;
    }
    (
        prefix,
        old.len() - prefix - suffix,
        new[prefix..new.len() - suffix].iter().collect(),
    )
}
