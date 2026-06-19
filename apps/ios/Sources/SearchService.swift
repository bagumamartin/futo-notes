import Foundation

// `SearchHit` is a UniFFI value record returned by this actor's `query` to the
// @MainActor list. The generated binding carries no `Sendable` annotation, so
// assert it here — a pure value record is trivially safe to cross isolation.
extension SearchHit: @unchecked Sendable {}

/// Off-main owner of the Rust `SearchEngine` (UniFFI) — BM25 keyword search
/// over the vault (no SPLADE model on native). Mirrors the `NoteVault` pattern:
/// the engine is reached only through this actor's executor, so index opens,
/// rescans, and queries can never touch the main actor.
///
/// The engine is LAZY: nothing is constructed until the first query/notify, so
/// app start never pays the index-open cost. While `keywordReady()` is false
/// (engine still warming or failed), the list UI keeps its in-memory substring
/// fallback (NoteListView).
actor SearchService {
    private let notesRoot: String
    private var engine: SearchEngine?
    /// Set when the engine constructor failed — don't retry on every keystroke.
    private var engineFailed = false

    /// A single index mutation. Carries only `String`s, so it crosses the
    /// continuation boundary without any `Sendable` work.
    private enum IndexOp: Sendable {
        case changed(id: String)
        case removed(id: String)
        case renamed(old: String, new: String)
        case rescan
    }

    /// The ordered queue of pending index mutations. The `nonisolated` wrappers
    /// `yield` onto this continuation synchronously (no `Task` hop) so callers
    /// on the main actor never await, and a single long-lived consumer applies
    /// the ops to the engine in submission order — eliminating the inter-Task
    /// ordering hazard the old per-call fire-and-forget `Task {}`s had.
    ///
    /// `AsyncStream.Continuation` is `Sendable`, so it is reachable from the
    /// `nonisolated` wrappers as a `nonisolated let`. The stream + continuation
    /// are created in `init` (cheap, immortal — no engine work happens here; the
    /// engine itself stays lazy inside `apply(_:)`) rather than lazily, because a
    /// synchronous, non-awaiting `nonisolated` yield can't trigger lazy creation
    /// on the actor's executor.
    private nonisolated let opContinuation: AsyncStream<IndexOp>.Continuation

    init(notesRoot: String) {
        self.notesRoot = notesRoot
        let (stream, continuation) = AsyncStream.makeStream(of: IndexOp.self)
        self.opContinuation = continuation
        // One ordered consumer. Each `apply` hops onto this actor's executor, so
        // ops run serially in the exact order they were yielded. Weak `self` so
        // the loop's capture can't keep the actor alive past its owner. The task
        // is unstored: an unawaited `Task` stays alive on the runtime while it
        // awaits the stream, and `deinit`'s `opContinuation.finish()` ends it, so
        // no stored handle is needed — and storing one would mean assigning an
        // actor-isolated property *after* `self` escapes into this closure, which
        // a `nonisolated` actor `init` forbids under complete concurrency checking.
        Task { [weak self, stream] in
            for await op in stream {
                await self?.apply(op)
            }
        }
    }

    deinit {
        // Break the consumer out of its `for await`: finishing the stream ends
        // the loop, the task completes, and it drops its `stream` capture. Weak
        // `self` (above) is what lets `deinit` run at all.
        opContinuation.finish()
    }

    /// Apply one op to the engine, on the actor, in submission order.
    private func apply(_ op: IndexOp) {
        switch op {
        case .changed(let id):
            ensureEngine()?.notifyChanged(relPath: id)
        case .removed(let id):
            ensureEngine()?.notifyRemoved(relPath: id)
        case .renamed(let old, let new):
            ensureEngine()?.notifyRenamed(from: old, to: new)
        case .rescan:
            ensureEngine()?.rescan()
        }
    }

    /// Lazily construct the engine with its index under Application
    /// Support/search — a per-app container OUTSIDE the vault, so sync and the
    /// Settings full reset never touch (or upload) index files.
    private func ensureEngine() -> SearchEngine? {
        if let engine { return engine }
        guard !engineFailed else { return nil }
        let support = FileManager.default.urls(
            for: .applicationSupportDirectory, in: .userDomainMask)[0]
        let indexDir = support.appendingPathComponent("search", isDirectory: true)
        try? FileManager.default.createDirectory(
            at: indexDir, withIntermediateDirectories: true)
        do {
            let e = try SearchEngine(notesRoot: notesRoot, indexDir: indexDir.path)
            // First open: bring the index up to date with the vault (cheap when
            // it already is). Runs on this actor, never on main.
            e.rescan()
            engine = e
            return e
        } catch {
            print("SearchEngine init failed: \(error)")
            engineFailed = true
            return nil
        }
    }

    /// Whether the keyword index can serve queries. The first call constructs
    /// the engine (off-main); until it returns true the UI stays on substring.
    func keywordReady() -> Bool {
        ensureEngine()?.keywordReady() ?? false
    }

    /// BM25 query. Returns [] on engine failure — the caller falls back.
    func query(_ query: String, limit: UInt32) -> [SearchHit] {
        guard let engine = ensureEngine() else { return [] }
        return (try? engine.query(query: query, limit: limit)) ?? []
    }

    /// Full re-index of the vault (live pull / folder delete — many files
    /// changed at once).
    func rescan() {
        ensureEngine()?.rescan()
    }

    // ── Incremental notifications (NotesStore mutations) ──
    // nonisolated wrappers that synchronously yield onto the ordered op stream,
    // so main-actor callers never await the actor hop on hot paths (write fires
    // per autosave debounce). Unlike the old per-call `Task {}`s, these preserve
    // submission order: the single consumer applies them in `yield` order, so a
    // rename-then-edit or delete-then-rescan can't reorder against each other and
    // leave the index stale.

    nonisolated func noteChanged(_ id: String) {
        opContinuation.yield(.changed(id: id + ".md"))
    }

    nonisolated func noteRemoved(_ id: String) {
        opContinuation.yield(.removed(id: id + ".md"))
    }

    nonisolated func noteRenamed(from oldId: String, to newId: String) {
        opContinuation.yield(.renamed(old: oldId + ".md", new: newId + ".md"))
    }

    nonisolated func rescanAsync() {
        opContinuation.yield(.rescan)
    }
}
