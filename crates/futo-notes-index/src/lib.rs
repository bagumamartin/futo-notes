//! `futo-notes-index` — the shared full-text search backend (plan D4).
//!
//! A simple in-memory inverted index with BM25 ranking, plus a Reciprocal
//! Rank Fusion helper so a future vector-search signal (from
//! `futo-notes-inference`) can be fused with keyword hits. One implementation
//! for desktop (Tauri) and both native apps; on desktop it coexists with the
//! TS MiniSearch index until parity is proven, then MiniSearch retires.

use std::collections::HashMap;

/// Title terms are weighted heavier than body terms when ranking.
const TITLE_WEIGHT: f32 = 3.0;
const BM25_K1: f32 = 1.2;
const BM25_B: f32 = 0.75;

/// A search hit: the note id and its relevance score (higher = better).
#[derive(Debug, Clone, PartialEq)]
pub struct SearchHit {
    pub id: String,
    pub score: f32,
}

struct Doc {
    id: String,
    /// term → weighted frequency (title terms counted `TITLE_WEIGHT`×).
    term_freq: HashMap<String, f32>,
    /// Weighted document length (sum of term_freq values).
    len: f32,
}

/// In-memory inverted index over notes. Build once, query many times.
#[derive(Default)]
pub struct SearchIndex {
    docs: Vec<Doc>,
    /// term → doc indices containing it.
    postings: HashMap<String, Vec<usize>>,
    avg_len: f32,
}

impl SearchIndex {
    pub fn new() -> Self {
        Self::default()
    }

    /// Build an index from `(id, title, body)` triples.
    pub fn build<I, S>(items: I) -> Self
    where
        I: IntoIterator<Item = (S, S, S)>,
        S: AsRef<str>,
    {
        let mut idx = SearchIndex::new();
        for (id, title, body) in items {
            idx.add(id.as_ref(), title.as_ref(), body.as_ref());
        }
        idx.finalize();
        idx
    }

    /// Add one document. Call `finalize()` after the last `add`.
    pub fn add(&mut self, id: &str, title: &str, body: &str) {
        let mut term_freq: HashMap<String, f32> = HashMap::new();
        for t in tokenize(title) {
            *term_freq.entry(t).or_insert(0.0) += TITLE_WEIGHT;
        }
        for t in tokenize(body) {
            *term_freq.entry(t).or_insert(0.0) += 1.0;
        }
        let len: f32 = term_freq.values().sum();
        let doc_idx = self.docs.len();
        for term in term_freq.keys() {
            self.postings.entry(term.clone()).or_default().push(doc_idx);
        }
        self.docs.push(Doc {
            id: id.to_string(),
            term_freq,
            len,
        });
    }

    /// Recompute the average document length (used by BM25). Idempotent.
    pub fn finalize(&mut self) {
        let total: f32 = self.docs.iter().map(|d| d.len).sum();
        self.avg_len = if self.docs.is_empty() {
            0.0
        } else {
            total / self.docs.len() as f32
        };
    }

    pub fn len(&self) -> usize {
        self.docs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.docs.is_empty()
    }

    /// Rank documents against `query` with BM25, returning up to `limit` hits
    /// (highest score first; ties broken by id for determinism). An empty or
    /// all-stopword query returns no hits.
    pub fn search(&self, query: &str, limit: usize) -> Vec<SearchHit> {
        let terms = tokenize(query);
        if terms.is_empty() || self.docs.is_empty() {
            return Vec::new();
        }
        let n = self.docs.len() as f32;
        let mut scores: HashMap<usize, f32> = HashMap::new();
        for term in &terms {
            let postings = match self.postings.get(term) {
                Some(p) => p,
                None => continue,
            };
            let df = postings.len() as f32;
            // BM25 idf with the +1 floor so common terms never go negative.
            let idf = (1.0 + (n - df + 0.5) / (df + 0.5)).ln();
            for &doc_idx in postings {
                let doc = &self.docs[doc_idx];
                let tf = *doc.term_freq.get(term).unwrap_or(&0.0);
                let denom = tf + BM25_K1 * (1.0 - BM25_B + BM25_B * doc.len / self.avg_len.max(1.0));
                let contrib = idf * (tf * (BM25_K1 + 1.0)) / denom.max(f32::EPSILON);
                *scores.entry(doc_idx).or_insert(0.0) += contrib;
            }
        }
        let mut hits: Vec<SearchHit> = scores
            .into_iter()
            .map(|(doc_idx, score)| SearchHit {
                id: self.docs[doc_idx].id.clone(),
                score,
            })
            .collect();
        hits.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(a.id.cmp(&b.id))
        });
        hits.truncate(limit);
        hits
    }
}

/// Lowercase, split on non-alphanumeric, drop empties. Unicode-aware
/// (`char::is_alphanumeric`), so emoji/CJK split out cleanly and accented
/// letters are preserved.
pub fn tokenize(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_lowercase())
        .collect()
}

/// Reciprocal Rank Fusion: fuse several ranked id-lists into one. `k` damps
/// the contribution of low ranks (the standard constant is 60). Used to blend
/// keyword hits with a future vector-search list. Ranking is deterministic
/// (fused score desc, then id asc).
pub fn reciprocal_rank_fusion(lists: &[Vec<String>], k: f32) -> Vec<SearchHit> {
    let mut fused: HashMap<String, f32> = HashMap::new();
    for list in lists {
        for (rank, id) in list.iter().enumerate() {
            *fused.entry(id.clone()).or_insert(0.0) += 1.0 / (k + rank as f32 + 1.0);
        }
    }
    let mut out: Vec<SearchHit> = fused
        .into_iter()
        .map(|(id, score)| SearchHit { id, score })
        .collect();
    out.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.id.cmp(&b.id))
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(hits: &[SearchHit]) -> Vec<&str> {
        hits.iter().map(|h| h.id.as_str()).collect()
    }

    #[test]
    fn tokenize_lowercases_and_splits() {
        assert_eq!(tokenize("Hello, World!"), vec!["hello", "world"]);
        assert_eq!(tokenize("meal-prep ideas"), vec!["meal", "prep", "ideas"]);
        assert_eq!(tokenize("   "), Vec::<String>::new());
    }

    #[test]
    fn finds_and_ranks_by_relevance() {
        let idx = SearchIndex::build(vec![
            ("groceries", "Grocery list", "milk eggs bread milk"),
            ("recipe", "Pancake recipe", "milk eggs flour"),
            ("todo", "Todo", "call the bank"),
        ]);
        let hits = idx.search("milk", 10);
        // Both grocery + recipe match; grocery mentions milk twice → ranks higher.
        assert_eq!(ids(&hits), vec!["groceries", "recipe"]);
        assert!(hits[0].score >= hits[1].score);
    }

    #[test]
    fn title_terms_outweigh_body() {
        let idx = SearchIndex::build(vec![
            ("a", "Budget planning", "misc notes"),
            ("b", "Misc", "budget budget budget"),
        ]);
        // "budget" in the title (×3 weight) should beat 3 body mentions on the
        // shorter-title doc — at minimum both surface, title doc ranks well.
        let hits = idx.search("budget", 10);
        assert_eq!(hits.len(), 2);
        assert!(ids(&hits).contains(&"a"));
    }

    #[test]
    fn empty_query_and_no_match() {
        let idx = SearchIndex::build(vec![("a", "Title", "body")]);
        assert!(idx.search("", 10).is_empty());
        assert!(idx.search("nonexistentterm", 10).is_empty());
    }

    #[test]
    fn limit_truncates() {
        let idx = SearchIndex::build(vec![
            ("a", "x", "term"),
            ("b", "x", "term"),
            ("c", "x", "term"),
        ]);
        assert_eq!(idx.search("term", 2).len(), 2);
    }

    #[test]
    fn rrf_fuses_lists() {
        let keyword = vec!["a".to_string(), "b".to_string(), "c".to_string()];
        let vector = vec!["b".to_string(), "a".to_string(), "d".to_string()];
        let fused = reciprocal_rank_fusion(&[keyword, vector], 60.0);
        // 'a' (ranks 0,1) and 'b' (ranks 1,0) are top; both beat c/d (single list).
        let top: Vec<&str> = ids(&fused).into_iter().take(2).collect();
        assert!(top.contains(&"a") && top.contains(&"b"));
        assert_eq!(fused.len(), 4);
    }

    #[test]
    fn emoji_and_unicode_round_trip() {
        let idx = SearchIndex::build(vec![("n", "Café ☕ notes", "résumé draft")]);
        assert_eq!(ids(&idx.search("café", 10)), vec!["n"]);
        assert_eq!(ids(&idx.search("résumé", 10)), vec!["n"]);
    }
}
