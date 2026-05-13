//! On-disk sparse retrieval index for SPLADE-style learned sparse vectors.
//!
//! Stores one sparse vector per note chunk. At query time, scores the query
//! sparse vector against every chunk (sparse-sparse dot product via two-pointer
//! merge over sorted indices), max-pools chunk scores per note, and returns
//! the top-K notes.
//!
//! Reference implementation: `scripts/splade-eval/eval.py::splade_topk` +
//! `chunk_scores_to_filename_ranking`.
//!
//! Binary format:
//!
//! ```text
//! magic (u32 LE)          'S','P','L','D' = 0x444C5053
//! version (u32 LE)        1
//! chunk_count (u32 LE)
//! for each chunk:
//!     note_id_len (u32 LE)
//!     note_id_bytes (utf-8, note_id_len bytes)
//!     nnz (u32 LE)
//!     indices (nnz × u32 LE)
//!     values (nnz × f32 LE)
//! ```
//!
//! Multibyte values are little-endian. Indices for each chunk must be sorted
//! ascending. The reader fails fast on a bad magic or unknown version.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::Path;

const MAGIC: u32 = 0x444C5053; // 'SPLD' little-endian on disk
const FORMAT_VERSION: u32 = 1;

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    BadMagic,
    UnsupportedVersion(u32),
    Truncated,
    InvalidUtf8,
    UnsortedIndices,
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Error::Io(e)
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Io(e) => write!(f, "io: {e}"),
            Error::BadMagic => write!(f, "not a SPLADE index file (bad magic)"),
            Error::UnsupportedVersion(v) => write!(f, "unsupported sparse index version: {v}"),
            Error::Truncated => write!(f, "sparse index file truncated"),
            Error::InvalidUtf8 => write!(f, "invalid utf-8 in note id"),
            Error::UnsortedIndices => write!(f, "chunk has unsorted indices"),
        }
    }
}

impl std::error::Error for Error {}

/// One chunk's sparse vector, owned by a note.
#[derive(Debug, Clone)]
pub struct Chunk {
    pub note_id: String,
    /// Vocab indices, strictly ascending.
    pub indices: Vec<u32>,
    /// Activation values, parallel to `indices`.
    pub values: Vec<f32>,
}

/// In-memory sparse index. Owns all chunk data plus a note→chunk-indices map
/// for fast upsert/remove. Score-side iterates the flat `chunks` Vec.
#[derive(Debug, Default)]
pub struct SparseIndex {
    chunks: Vec<Chunk>,
    /// note_id → indices into `chunks`
    by_note: HashMap<String, Vec<usize>>,
}

impl SparseIndex {
    pub fn new() -> Self {
        Self::default()
    }

    /// Total number of chunks across all notes.
    pub fn chunk_count(&self) -> usize {
        self.chunks.len()
    }

    /// Number of distinct notes with at least one chunk.
    pub fn note_count(&self) -> usize {
        self.by_note.len()
    }

    /// Whether the index has any chunks for the given note id.
    pub fn contains_note(&self, note_id: &str) -> bool {
        self.by_note.contains_key(note_id)
    }

    /// Replace every chunk belonging to `note_id` with the provided ones.
    /// Inserts if the note isn't yet indexed.
    pub fn upsert(&mut self, note_id: &str, chunks: Vec<(Vec<u32>, Vec<f32>)>) {
        // Tombstone existing rows, then compact at end of method.
        if let Some(rows) = self.by_note.remove(note_id) {
            // Swap-remove from `chunks` works only if we don't break the
            // remaining by_note indices. Simpler approach: mark rows as
            // belonging to a deleted note, then compact below.
            for r in rows {
                self.chunks[r].note_id.clear();
            }
        }

        // Compact: walk chunks, drop tombstoned, rebuild by_note pointers.
        // We do this once per upsert rather than maintaining a free list,
        // because upsert rate is low (debounced save) and the corpus is small.
        if self
            .chunks
            .iter()
            .any(|c| c.note_id.is_empty())
        {
            let mut new_chunks: Vec<Chunk> = Vec::with_capacity(self.chunks.len());
            let mut new_by_note: HashMap<String, Vec<usize>> = HashMap::with_capacity(self.by_note.len());
            for chunk in self.chunks.drain(..) {
                if chunk.note_id.is_empty() {
                    continue;
                }
                let row = new_chunks.len();
                new_by_note
                    .entry(chunk.note_id.clone())
                    .or_default()
                    .push(row);
                new_chunks.push(chunk);
            }
            self.chunks = new_chunks;
            self.by_note = new_by_note;
        }

        // Append new chunks.
        let mut rows = Vec::with_capacity(chunks.len());
        for (indices, values) in chunks {
            debug_assert_eq!(indices.len(), values.len(), "indices/values length mismatch");
            let row = self.chunks.len();
            rows.push(row);
            self.chunks.push(Chunk {
                note_id: note_id.to_string(),
                indices,
                values,
            });
        }
        if !rows.is_empty() {
            self.by_note.insert(note_id.to_string(), rows);
        }
    }

    /// Drop all chunks for a note. No-op if the note isn't indexed.
    pub fn remove(&mut self, note_id: &str) {
        if let Some(rows) = self.by_note.remove(note_id) {
            for r in rows {
                self.chunks[r].note_id.clear();
            }
            // Compact eagerly here too so chunk_count() stays honest.
            self.compact();
        }
    }

    fn compact(&mut self) {
        if !self.chunks.iter().any(|c| c.note_id.is_empty()) {
            return;
        }
        let mut new_chunks: Vec<Chunk> = Vec::with_capacity(self.chunks.len());
        let mut new_by_note: HashMap<String, Vec<usize>> = HashMap::with_capacity(self.by_note.len());
        for chunk in self.chunks.drain(..) {
            if chunk.note_id.is_empty() {
                continue;
            }
            let row = new_chunks.len();
            new_by_note.entry(chunk.note_id.clone()).or_default().push(row);
            new_chunks.push(chunk);
        }
        self.chunks = new_chunks;
        self.by_note = new_by_note;
    }

    /// Score the query against every chunk via sparse-sparse dot product,
    /// max-pool chunk scores within each note, and return the top-K notes
    /// sorted by score descending.
    ///
    /// `query_indices` must be sorted ascending. Behavior is undefined
    /// otherwise (the merge is two-pointer; out-of-order indices will produce
    /// missing matches rather than panic).
    pub fn top_k(
        &self,
        query_indices: &[u32],
        query_values: &[f32],
        k: usize,
    ) -> Vec<(String, f32)> {
        debug_assert_eq!(query_indices.len(), query_values.len());
        if k == 0 || self.chunks.is_empty() || query_indices.is_empty() {
            return Vec::new();
        }

        // Max-pool chunk scores per note id.
        let mut best: HashMap<&str, f32> = HashMap::with_capacity(self.by_note.len());
        for chunk in &self.chunks {
            if chunk.note_id.is_empty() {
                continue; // tombstoned
            }
            let score = sparse_dot(query_indices, query_values, &chunk.indices, &chunk.values);
            if score <= 0.0 {
                continue;
            }
            best.entry(chunk.note_id.as_str())
                .and_modify(|e| {
                    if score > *e {
                        *e = score;
                    }
                })
                .or_insert(score);
        }

        let mut ranked: Vec<(String, f32)> = best
            .into_iter()
            .map(|(id, s)| (id.to_string(), s))
            .collect();
        ranked.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        ranked.truncate(k);
        ranked
    }

    /// Write the index to a file in the binary format above. Atomic in the
    /// sense of "fully written or not at all" only if the caller writes to a
    /// `.tmp` file and renames — this method just writes.
    pub fn persist(&self, path: &Path) -> Result<(), Error> {
        let file = File::create(path)?;
        let mut w = BufWriter::new(file);
        w.write_all(&MAGIC.to_le_bytes())?;
        w.write_all(&FORMAT_VERSION.to_le_bytes())?;
        let chunk_count: u32 = self
            .chunks
            .iter()
            .filter(|c| !c.note_id.is_empty())
            .count()
            .try_into()
            .expect("chunk_count fits in u32");
        w.write_all(&chunk_count.to_le_bytes())?;
        for chunk in &self.chunks {
            if chunk.note_id.is_empty() {
                continue;
            }
            let id_bytes = chunk.note_id.as_bytes();
            w.write_all(&(id_bytes.len() as u32).to_le_bytes())?;
            w.write_all(id_bytes)?;
            w.write_all(&(chunk.indices.len() as u32).to_le_bytes())?;
            for &idx in &chunk.indices {
                w.write_all(&idx.to_le_bytes())?;
            }
            for &val in &chunk.values {
                w.write_all(&val.to_le_bytes())?;
            }
        }
        w.flush()?;
        Ok(())
    }

    /// Load an index from the binary format. Returns an empty index for a
    /// missing file (callers can also check existence first); returns an
    /// error for malformed content.
    pub fn load(path: &Path) -> Result<Self, Error> {
        let file = match File::open(path) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::new()),
            Err(e) => return Err(Error::Io(e)),
        };
        let mut r = BufReader::new(file);

        let magic = read_u32(&mut r)?;
        if magic != MAGIC {
            return Err(Error::BadMagic);
        }
        let version = read_u32(&mut r)?;
        if version != FORMAT_VERSION {
            return Err(Error::UnsupportedVersion(version));
        }
        let chunk_count = read_u32(&mut r)? as usize;

        let mut idx = SparseIndex {
            chunks: Vec::with_capacity(chunk_count),
            by_note: HashMap::new(),
        };

        for _ in 0..chunk_count {
            let id_len = read_u32(&mut r)? as usize;
            let mut id_bytes = vec![0u8; id_len];
            r.read_exact(&mut id_bytes).map_err(|_| Error::Truncated)?;
            let note_id = String::from_utf8(id_bytes).map_err(|_| Error::InvalidUtf8)?;
            let nnz = read_u32(&mut r)? as usize;
            let mut indices = Vec::with_capacity(nnz);
            for _ in 0..nnz {
                indices.push(read_u32(&mut r)?);
            }
            // Validate ascending order (cheap; guards against scoring bugs later).
            if indices.windows(2).any(|w| w[0] >= w[1]) {
                return Err(Error::UnsortedIndices);
            }
            let mut values = Vec::with_capacity(nnz);
            for _ in 0..nnz {
                values.push(read_f32(&mut r)?);
            }
            let row = idx.chunks.len();
            idx.by_note.entry(note_id.clone()).or_default().push(row);
            idx.chunks.push(Chunk {
                note_id,
                indices,
                values,
            });
        }

        Ok(idx)
    }
}

/// Sparse-sparse dot product via two-pointer merge over sorted index arrays.
/// Both inputs must have ascending indices; values run parallel.
fn sparse_dot(qi: &[u32], qv: &[f32], di: &[u32], dv: &[f32]) -> f32 {
    let mut a = 0;
    let mut b = 0;
    let mut acc = 0f32;
    while a < qi.len() && b < di.len() {
        match qi[a].cmp(&di[b]) {
            std::cmp::Ordering::Less => a += 1,
            std::cmp::Ordering::Greater => b += 1,
            std::cmp::Ordering::Equal => {
                acc += qv[a] * dv[b];
                a += 1;
                b += 1;
            }
        }
    }
    acc
}

fn read_u32<R: Read>(r: &mut R) -> Result<u32, Error> {
    let mut buf = [0u8; 4];
    r.read_exact(&mut buf).map_err(|_| Error::Truncated)?;
    Ok(u32::from_le_bytes(buf))
}

fn read_f32<R: Read>(r: &mut R) -> Result<f32, Error> {
    let mut buf = [0u8; 4];
    r.read_exact(&mut buf).map_err(|_| Error::Truncated)?;
    Ok(f32::from_le_bytes(buf))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn chunk(indices: Vec<u32>, values: Vec<f32>) -> (Vec<u32>, Vec<f32>) {
        (indices, values)
    }

    #[test]
    fn upsert_and_count() {
        let mut idx = SparseIndex::new();
        idx.upsert("a.md", vec![chunk(vec![1, 5], vec![0.5, 0.7])]);
        idx.upsert("b.md", vec![chunk(vec![5, 9], vec![0.3, 0.2])]);
        assert_eq!(idx.chunk_count(), 2);
        assert_eq!(idx.note_count(), 2);
        assert!(idx.contains_note("a.md"));
    }

    #[test]
    fn upsert_replaces_existing_chunks() {
        let mut idx = SparseIndex::new();
        idx.upsert(
            "a.md",
            vec![
                chunk(vec![1], vec![1.0]),
                chunk(vec![2], vec![1.0]),
            ],
        );
        assert_eq!(idx.chunk_count(), 2);
        // Replace with a single chunk.
        idx.upsert("a.md", vec![chunk(vec![3], vec![1.0])]);
        assert_eq!(idx.chunk_count(), 1);
        assert_eq!(idx.note_count(), 1);
    }

    #[test]
    fn remove_drops_chunks() {
        let mut idx = SparseIndex::new();
        idx.upsert("a.md", vec![chunk(vec![1], vec![1.0])]);
        idx.upsert("b.md", vec![chunk(vec![2], vec![1.0])]);
        idx.remove("a.md");
        assert_eq!(idx.chunk_count(), 1);
        assert!(!idx.contains_note("a.md"));
        assert!(idx.contains_note("b.md"));
    }

    #[test]
    fn sparse_dot_matches_naive() {
        // Query: dims {1: 1.0, 4: 1.0, 7: 1.0}
        // Doc:   dims {2: 0.5, 4: 2.0, 7: 3.0, 9: 0.1}
        // Dot = 1*2.0 + 1*3.0 = 5.0
        let qi = vec![1, 4, 7];
        let qv = vec![1.0, 1.0, 1.0];
        let di = vec![2, 4, 7, 9];
        let dv = vec![0.5, 2.0, 3.0, 0.1];
        assert!((sparse_dot(&qi, &qv, &di, &dv) - 5.0).abs() < 1e-6);
    }

    #[test]
    fn top_k_max_pools_chunks() {
        let mut idx = SparseIndex::new();
        // Two chunks for a.md: one with high overlap, one weak.
        idx.upsert(
            "a.md",
            vec![
                chunk(vec![1], vec![0.2]),
                chunk(vec![1], vec![0.9]), // higher
            ],
        );
        idx.upsert("b.md", vec![chunk(vec![1], vec![0.5])]);
        let ranked = idx.top_k(&[1], &[1.0], 5);
        // a.md uses its max chunk score (0.9), beating b.md (0.5).
        assert_eq!(ranked[0].0, "a.md");
        assert!((ranked[0].1 - 0.9).abs() < 1e-6);
        assert_eq!(ranked[1].0, "b.md");
    }

    #[test]
    fn top_k_returns_at_most_k() {
        let mut idx = SparseIndex::new();
        for i in 0..10u32 {
            let name = format!("n{i}.md");
            idx.upsert(&name, vec![chunk(vec![1], vec![1.0 - i as f32 * 0.05])]);
        }
        let ranked = idx.top_k(&[1], &[1.0], 3);
        assert_eq!(ranked.len(), 3);
        // First three should be n0, n1, n2 (highest scores).
        assert_eq!(ranked[0].0, "n0.md");
        assert_eq!(ranked[1].0, "n1.md");
        assert_eq!(ranked[2].0, "n2.md");
    }

    #[test]
    fn top_k_empty_for_empty_query_or_index() {
        let mut idx = SparseIndex::new();
        assert!(idx.top_k(&[1], &[1.0], 5).is_empty());
        idx.upsert("a.md", vec![chunk(vec![1], vec![1.0])]);
        assert!(idx.top_k(&[], &[], 5).is_empty());
        assert!(idx.top_k(&[1], &[1.0], 0).is_empty());
    }

    #[test]
    fn persist_load_roundtrip() {
        let tmp = std::env::temp_dir().join("sparse_index_roundtrip.bin");
        let _ = std::fs::remove_file(&tmp);

        let mut idx = SparseIndex::new();
        idx.upsert(
            "alpha.md",
            vec![
                chunk(vec![1, 5, 100], vec![0.1, 0.2, 0.3]),
                chunk(vec![5, 7], vec![0.5, 0.6]),
            ],
        );
        idx.upsert("β.md", vec![chunk(vec![3], vec![0.7])]); // utf-8 in id
        idx.persist(&tmp).unwrap();

        let loaded = SparseIndex::load(&tmp).unwrap();
        assert_eq!(loaded.chunk_count(), 3);
        assert_eq!(loaded.note_count(), 2);
        assert!(loaded.contains_note("alpha.md"));
        assert!(loaded.contains_note("β.md"));

        // Scoring identical between original and loaded.
        let orig_top = idx.top_k(&[5], &[1.0], 5);
        let loaded_top = loaded.top_k(&[5], &[1.0], 5);
        assert_eq!(orig_top, loaded_top);

        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn load_missing_file_returns_empty() {
        let path = std::env::temp_dir().join("does-not-exist-sparse-index.bin");
        let _ = std::fs::remove_file(&path);
        let idx = SparseIndex::load(&path).unwrap();
        assert_eq!(idx.chunk_count(), 0);
        assert_eq!(idx.note_count(), 0);
    }

    #[test]
    fn load_bad_magic_errors() {
        let tmp = std::env::temp_dir().join("sparse_index_bad_magic.bin");
        std::fs::write(&tmp, b"\xDE\xAD\xBE\xEF\x01\x00\x00\x00\x00\x00\x00\x00").unwrap();
        match SparseIndex::load(&tmp) {
            Err(Error::BadMagic) => {}
            other => panic!("expected BadMagic, got {other:?}"),
        }
        let _ = std::fs::remove_file(&tmp);
    }

    // Avoid lint warning about Cursor — keep one explicit reference so an
    // unused import doesn't slip in during refactors.
    #[allow(dead_code)]
    fn _cursor_ref() -> Cursor<Vec<u8>> {
        Cursor::new(Vec::new())
    }
}
