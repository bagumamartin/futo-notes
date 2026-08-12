//! The ENTIRE sync server: an append-only log of opaque frames (deduped by client
//! frame id), plus at most one opaque snapshot blob with a watermark. Read back by
//! offset; frames below the snapshot watermark are GC'd when a snapshot lands.
//!
//! Deliberately imports nothing from diamond_types and never inspects payload bytes —
//! the E2EE property ("server can order ops but never interpret them") is structural.

use std::collections::HashMap;

pub struct Frame {
    pub ciphertext: Vec<u8>,
}

#[derive(Default)]
pub struct Server {
    log: Vec<Frame>,
    /// Seq of log[0]; frames below this were GC'd after a snapshot covered them.
    first_seq: u64,
    /// frame_id -> seq. A retried append returns the original seq instead of duplicating.
    frame_index: HashMap<u64, u64>,
    /// (watermark seq, sealed blob): "this blob ≡ frames 1..watermark".
    snapshot: Option<(u64, Vec<u8>)>,
    pub dup_hits: u64,
    lifetime_bytes: usize,
}

impl Server {
    /// Returns (seq, was_new). Idempotent on frame_id.
    pub fn append(&mut self, frame_id: u64, ciphertext: Vec<u8>) -> (u64, bool) {
        if let Some(&seq) = self.frame_index.get(&frame_id) {
            self.dup_hits += 1;
            return (seq, false);
        }
        let seq = self.len();
        self.lifetime_bytes += ciphertext.len();
        self.frame_index.insert(frame_id, seq);
        self.log.push(Frame { ciphertext });
        (seq, true)
    }

    pub fn read_from(&self, offset: u64) -> &[Frame] {
        assert!(
            offset >= self.first_seq,
            "offset {offset} below first retained frame {} — bootstrap from snapshot first",
            self.first_seq
        );
        let start = ((offset - self.first_seq) as usize).min(self.log.len());
        &self.log[start..]
    }

    pub fn len(&self) -> u64 {
        self.first_seq + self.log.len() as u64
    }

    pub fn first_seq(&self) -> u64 {
        self.first_seq
    }

    pub fn snapshot(&self) -> Option<(u64, &[u8])> {
        self.snapshot.as_ref().map(|(w, b)| (*w, b.as_slice()))
    }

    pub fn snapshot_watermark(&self) -> u64 {
        self.snapshot.as_ref().map(|(w, _)| *w).unwrap_or(0)
    }

    /// Client-produced snapshot covering frames 1..watermark. Newest wins; frames the
    /// snapshot covers are GC'd (grace window = 0 for the PoC; production keeps a tail).
    pub fn put_snapshot(&mut self, watermark: u64, blob: Vec<u8>) -> bool {
        assert!(watermark <= self.len(), "snapshot claims frames the log doesn't have");
        if watermark <= self.snapshot_watermark() {
            return false; // stale or duplicate — harmless, keep newest
        }
        self.lifetime_bytes += blob.len();
        self.snapshot = Some((watermark, blob));
        if watermark > self.first_seq {
            self.log.drain(..(watermark - self.first_seq) as usize);
            self.first_seq = watermark;
        }
        true
    }

    pub fn retained_frame_bytes(&self) -> usize {
        self.log.iter().map(|f| f.ciphertext.len()).sum()
    }

    pub fn snapshot_bytes(&self) -> usize {
        self.snapshot.as_ref().map(|(_, b)| b.len()).unwrap_or(0)
    }

    pub fn total_bytes(&self) -> usize {
        self.retained_frame_bytes() + self.snapshot_bytes()
    }

    pub fn lifetime_bytes(&self) -> usize {
        self.lifetime_bytes
    }
}
