import CryptoKit
import Foundation
import FoundationModels
import UIKit

final class BriefingEngine {
    private let fileManager = FileManager.default
    private var forceLocalSimulatorFallback = false

    func run(
        store: NotesStore,
        progress: @escaping @MainActor (BriefingProgress) -> Void
    ) async -> BriefingRunStats {
        let notesRoot = await MainActor.run { store.notesRoot }
        let startedAt = Date()
        forceLocalSimulatorFallback = false
        var stats = await makeInitialStats(startedAt: startedAt)

        do {
            try Task.checkCancellation()
            await report("Checking model", "Checking Apple Foundation Models availability.",
                         completed: 0, total: 0, indeterminate: true, progress: progress)

            guard #available(iOS 26.0, *) else {
                let systemVersion = await MainActor.run { UIDevice.current.systemVersion }
                stats.modelAvailability = "unavailable: iOS \(systemVersion)"
                stats.error = "Daily briefing requires iOS 26 with Apple Intelligence."
                return await finish(stats, notesRoot: notesRoot, progress: progress)
            }

            stats = try await runAvailablePipeline(
                store: store,
                notesRoot: notesRoot,
                stats: stats,
                progress: progress
            )
        } catch is CancellationError {
            stats.canceled = true
            stats.error = "Canceled"
        } catch {
            stats.error = error.localizedDescription
        }

        return await finish(stats, notesRoot: notesRoot, progress: progress)
    }

    @available(iOS 26.0, *)
    private func runAvailablePipeline(
        store: NotesStore,
        notesRoot: URL,
        stats initialStats: BriefingRunStats,
        progress: @escaping @MainActor (BriefingProgress) -> Void
    ) async throws -> BriefingRunStats {
        var stats = initialStats
        let model = SystemLanguageModel.default

        let availabilityStart = Date()
        switch model.availability {
        case .available:
            stats.modelAvailability = "available"
        case .unavailable(let reason):
            let (label, message) = Self.unavailableDescription(reason)
            stats.modelAvailability = "unavailable: \(label)"
            if canUseLocalSimulatorFallback {
                // Simulators often can't reach the host model (e.g. Apple
                // Intelligence disabled on the Mac). Run the heuristic
                // fallback so the pipeline stays testable end-to-end.
                forceLocalSimulatorFallback = true
                stats.generationSource = "Simulator local fallback"
            } else {
                stats.error = message
                stats.stageTimings.append(timing("availability", since: availabilityStart))
                return stats
            }
        }
        stats.stageTimings.append(timing("availability", since: availabilityStart))

        let selected = try await selectNotes(store: store, progress: progress, stats: &stats)
        if selected.isEmpty {
            let digest = "No notes were modified in the last 21 days."
            stats.outputNoteId = await writeBriefingNote(
                digest: digest,
                stats: stats,
                store: store,
                date: stats.startedAt
            )
            return stats
        }

        let distillStart = Date()
        var c2Items: [BriefingC2Item] = []
        distillLoop: for (index, note) in selected.enumerated() {
            try Task.checkCancellation()
            await report(
                "Distilling \(index + 1)/\(selected.count)",
                note.title,
                completed: index,
                total: selected.count,
                indeterminate: false,
                progress: progress
            )

            let result = await distill(note: note, notesRoot: notesRoot)
            stats.distillationStats.append(result.stats)
            switch result.outcome {
            case .cached(let distillation, let heuristic):
                stats.skippedCached += 1
                c2Items.append(BriefingC2Item(note: note, distillation: distillation, heuristic: heuristic))
            case .distilled(let distillation, let heuristic):
                stats.distilledNotes += 1
                c2Items.append(BriefingC2Item(note: note, distillation: distillation, heuristic: heuristic))
            case .failed(let shouldStop):
                stats.failedDistillations += 1
                if shouldStop {
                    // A plain `break` here would only exit the switch; the
                    // label is what actually stops distilling on rate limit.
                    stats.error = result.stats.error
                    break distillLoop
                }
            }
        }
        stats.stageTimings.append(timing("distill", since: distillStart))

        try Task.checkCancellation()
        let assembleStart = Date()
        await report("Assembling context", "Building compact briefing context.",
                     completed: selected.count, total: selected.count,
                     indeterminate: true, progress: progress)
        let style = Self.currentBriefingStyle()
        stats.customStyle = style
        let digestInstructions = BriefingGeneration.composedDigestInstructions(custom: style)
        let todayLine = "Today is \(BriefingFormatting.outputDateFormatter.string(from: stats.startedAt))."
        // Value-ranked ordering (decisions/questions/actions first): the only
        // experiment variant whose top priority was the genuinely most
        // important decision. Recency stays the tiebreak.
        let rankedItems = BriefingExperimentVariants.valueRanked(c2Items)
        var c2 = BriefingC2Builder.build(
            items: rankedItems,
            instructions: digestInstructions,
            todayLine: todayLine,
            maxPromptTokens: BriefingGeneration.digestPromptTokenBudget
        )
        stats.notesIncludedInC2 = c2.included.count
        stats.digestPromptTokens = c2.promptTokens
        stats.stageTimings.append(timing("assemble", since: assembleStart))

        var digest: String
        var digestTruncated = false
        if c2.included.isEmpty {
            digest = "No recent notes could be distilled into a briefing."
        } else if forceLocalSimulatorFallback {
            digest = BriefingLocalFallback.digest(todayLine: todayLine, included: c2.included)
            stats.generationSource = "Simulator local fallback"
            stats.digestWallMs = 0
            stats.digestOutputTokens = BriefingTextMetrics.estimatedTokenCount(digest)
            stats.digestEffectiveTokensPerSecond = nil
        } else {
            let digestStart = Date()
            await report("Writing briefing", "Generating the final digest.",
                         completed: selected.count, total: selected.count,
                         indeterminate: true, progress: progress)
            do {
                do {
                    // Production digest: structured generation (citations by
                    // construction, no truncation, ~10x faster). Free-form is
                    // the fallback when the structured pass throws.
                    do {
                        digest = try await BriefingGeneration.structuredDigest(
                            todayLine: todayLine, bundle: c2.bundle, custom: style
                        )
                        stats.generationSource = "Apple Foundation Models (structured digest)"
                    } catch is CancellationError {
                        throw CancellationError()
                    } catch {
                        stats.verificationFlags.append(
                            "Structured digest failed (\(BriefingGeneration.errorDescription(error))); used free-form fallback."
                        )
                        stats.generationSource = "Apple Foundation Models (free-form fallback)"
                        digest = try await BriefingGeneration.digest(todayLine: todayLine, bundle: c2.bundle, custom: style)
                    }
                } catch {
                    let retryItems: [BriefingC2Item]
                    var retryBudget = BriefingGeneration.digestPromptTokenBudget
                    if BriefingGeneration.isContextOverflow(error) {
                        // The token estimate can undercount — and on a device
                        // whose model window is smaller than the version gate
                        // assumed, this halving is what makes the 8k budget
                        // safe to attempt. Rebuild at half budget.
                        retryItems = rankedItems
                        retryBudget = BriefingGeneration.digestPromptTokenBudget / 2
                    } else if BriefingGeneration.isHeuristicFallbackWorthy(error),
                              c2Items.contains(where: { $0.heuristic }) {
                        // Heuristic distillations quote raw note lines; if the
                        // digest guardrails reject the bundle, retry without them.
                        retryItems = rankedItems.filter { !$0.heuristic }
                        stats.verificationFlags.append(
                            "Digest guardrail rejected the bundle; retried without \(rankedItems.count - retryItems.count) heuristic-fallback notes."
                        )
                    } else {
                        throw error
                    }
                    guard !retryItems.isEmpty else { throw error }
                    c2 = BriefingC2Builder.build(
                        items: retryItems,
                        instructions: digestInstructions,
                        todayLine: todayLine,
                        maxPromptTokens: retryBudget
                    )
                    stats.notesIncludedInC2 = c2.included.count
                    stats.digestPromptTokens = c2.promptTokens
                    do {
                        digest = try await BriefingGeneration.structuredDigest(
                            todayLine: todayLine, bundle: c2.bundle, custom: style
                        )
                        stats.generationSource = "Apple Foundation Models (structured digest)"
                    } catch {
                        stats.generationSource = "Apple Foundation Models (free-form fallback)"
                        digest = try await BriefingGeneration.digest(todayLine: todayLine, bundle: c2.bundle, custom: style)
                    }
                }
                let repair = BriefingDigestRepair.repair(
                    digest,
                    responseTokenCap: BriefingGeneration.digestResponseTokenCap
                )
                digest = repair.text
                digestTruncated = repair.truncated
                stats.digestWallMs = elapsedMs(since: digestStart)
                stats.digestOutputTokens = BriefingTextMetrics.estimatedTokenCount(digest)
                stats.digestEffectiveTokensPerSecond = tokensPerSecond(
                    stats.digestOutputTokens,
                    wallMs: stats.digestWallMs
                )
            } catch {
                stats.digestWallMs = elapsedMs(since: digestStart)
                if canUseLocalSimulatorFallback {
                    forceLocalSimulatorFallback = true
                    stats.generationSource = "Simulator local fallback"
                    digest = BriefingLocalFallback.digest(todayLine: todayLine, included: c2.included)
                    stats.digestOutputTokens = BriefingTextMetrics.estimatedTokenCount(digest)
                    stats.digestEffectiveTokensPerSecond = nil
                } else {
                    stats.error = "Digest failed: \(BriefingGeneration.errorDescription(error))"
                    stats.stageTimings.append(timing("digest", since: digestStart))
                    return stats
                }
            }
            stats.stageTimings.append(timing("digest", since: digestStart))
        }

        let verifyStart = Date()
        await report("Verifying", "Checking citations and obvious entity drift.",
                     completed: selected.count, total: selected.count,
                     indeterminate: true, progress: progress)
        if digestTruncated {
            stats.verificationFlags.append(
                "Digest hit the response token cap; trailing incomplete sentence was trimmed."
            )
        }
        stats.verificationFlags += BriefingVerifier.verify(
            digest: digest,
            included: c2.included,
            c2Bundle: c2.bundle
        )
        if let banner = BriefingVerifier.cautionBanner(for: stats.verificationFlags) {
            digest = banner + "\n\n" + digest
        }
        stats.stageTimings.append(timing("verify", since: verifyStart))

        let writeStart = Date()
        await report("Saving briefing", "Writing the generated note.",
                     completed: selected.count, total: selected.count,
                     indeterminate: true, progress: progress)
        stats.outputNoteId = await writeBriefingNote(
            digest: digest,
            stats: stats,
            store: store,
            date: stats.startedAt
        )
        stats.stageTimings.append(timing("write", since: writeStart))
        return stats
    }

    /// Labs digest experiments: select + distill ONCE (reusing the normal
    /// distillation cache), then feed the same items to every digest variant
    /// and write a side-by-side comparison note.
    /// `personas` (optional) replaces the standard variant set with one
    /// baseline + one custom-style variant per description. `realPromptStyle`
    /// (optional, wins over personas) runs the real-prompt strategy set:
    /// control + style-standard/greedy/flexible-guided + the two alternative
    /// distillers (contentTagging, permissive guardrails).
    func runExperiments(
        store: NotesStore,
        personas: [String]? = nil,
        realPromptStyle: String? = nil,
        progress: @escaping @MainActor (BriefingProgress) -> Void
    ) async -> (noteId: String?, error: String?) {
        guard #available(iOS 26.0, *) else {
            return (nil, "Digest experiments require iOS 26 with Apple Intelligence.")
        }
        let notesRoot = await MainActor.run { store.notesRoot }
        let startedAt = Date()
        forceLocalSimulatorFallback = false

        await report("Selecting notes", "Reading notes modified in the last 21 days.",
                     completed: 0, total: 0, indeterminate: true, progress: progress)
        let noteItems = await MainActor.run {
            BriefingSelection.recentNotes(from: store.notes)
        }
        guard !noteItems.isEmpty else {
            return (nil, "No notes were modified in the last 21 days.")
        }

        var c2Items: [BriefingC2Item] = []
        for (index, item) in noteItems.enumerated() {
            if Task.isCancelled { return (nil, "Canceled") }
            await report("Distilling \(index + 1)/\(noteItems.count)", item.title,
                         completed: index, total: noteItems.count,
                         indeterminate: false, progress: progress)
            let content = await store.read(item.id)
            let note = BriefingSelectedNote(
                id: item.id, title: item.title, modified: item.modified, content: content
            )
            let result = await distill(note: note, notesRoot: notesRoot)
            switch result.outcome {
            case .cached(let distillation, let heuristic), .distilled(let distillation, let heuristic):
                c2Items.append(BriefingC2Item(note: note, distillation: distillation, heuristic: heuristic))
            case .failed:
                continue
            }
        }
        guard !c2Items.isEmpty else {
            return (nil, "No notes could be distilled.")
        }

        let todayLine = "Today is \(BriefingFormatting.outputDateFormatter.string(from: startedAt))."
        var variants = BriefingExperimentVariants.all()
        if let realPromptStyle, !realPromptStyle.isEmpty {
            variants = BriefingExperimentVariants.realPromptSet(style: realPromptStyle)
        } else if let personas, !personas.isEmpty {
            variants = [variants[0]] + personas.enumerated().map { index, style in
                BriefingExperimentVariants.customStyle(id: "P\(index + 1)", style: style)
            }
        }
        let results = await BriefingExperimentRunner.run(
            items: c2Items,
            todayLine: todayLine,
            now: startedAt,
            variants: variants
        ) { stage in
            Task { @MainActor in
                progress(BriefingProgress(
                    stage: stage, detail: "Generating variant digest.",
                    completed: 0, total: 0, indeterminate: true
                ))
            }
        }

        let noteId = "Briefings/Digest Experiments \(BriefingFormatting.outputDateFormatter.string(from: startedAt))"
        let content = BriefingExperimentReport.render(
            results: results, date: startedAt, noteCount: c2Items.count
        )
        await store.write(noteId, content: content)
        persistExperimentRecord(
            BriefingExperimentRunRecord(
                startedAt: startedAt,
                noteCount: c2Items.count,
                noteTitles: c2Items.map { $0.note.title },
                defaultBundle: BriefingC2Builder.build(
                    items: c2Items,
                    instructions: BriefingGeneration.digestInstructions,
                    todayLine: todayLine
                ).bundle,
                results: results
            ),
            notesRoot: notesRoot
        )
        await report("Done", "Wrote \(results.count) variant digests.",
                     completed: noteItems.count, total: noteItems.count,
                     indeterminate: false, progress: progress)
        NSLog("[BriefingExperiments] wrote %@", noteId)
        return (noteId, nil)
    }

    private func persistExperimentRecord(_ record: BriefingExperimentRunRecord, notesRoot: URL) {
        do {
            let dir = notesRoot.appendingPathComponent(".generated/briefing", isDirectory: true)
            try fileManager.createDirectory(at: dir, withIntermediateDirectories: true)
            let encoder = JSONEncoder()
            encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
            encoder.dateEncodingStrategy = .iso8601
            let data = try encoder.encode(record)
            try data.write(to: dir.appendingPathComponent("experiments-last.json"), options: .atomic)
        } catch {
            NSLog("[BriefingEngine] failed to persist experiment record: \(error.localizedDescription)")
        }
    }

    private func selectNotes(
        store: NotesStore,
        progress: @escaping @MainActor (BriefingProgress) -> Void,
        stats: inout BriefingRunStats
    ) async throws -> [BriefingSelectedNote] {
        let selectStart = Date()
        await report("Selecting notes", "Reading notes modified in the last 21 days.",
                     completed: 0, total: 0, indeterminate: true, progress: progress)
        let noteItems = await MainActor.run {
            BriefingSelection.recentNotes(from: store.notes)
        }
        stats.selectedNotes = noteItems.count

        var selected: [BriefingSelectedNote] = []
        selected.reserveCapacity(noteItems.count)
        for item in noteItems {
            try Task.checkCancellation()
            let content = await store.read(item.id)
            selected.append(BriefingSelectedNote(
                id: item.id,
                title: item.title,
                modified: item.modified,
                content: content
            ))
        }
        stats.stageTimings.append(timing("select", since: selectStart))
        return selected
    }

    private enum DistillOutcome {
        case cached(BriefingDistillation, heuristic: Bool)
        case distilled(BriefingDistillation, heuristic: Bool)
        case failed(shouldStop: Bool)
    }

    private struct DistillResult {
        var outcome: DistillOutcome
        var stats: BriefingDistillationNoteStats
    }

    private func distill(note: BriefingSelectedNote, notesRoot: URL) async -> DistillResult {
        let contentHash = sha256(note.content)
        let cacheURL = cacheFileURL(for: note.id, notesRoot: notesRoot)

        if let cached = loadCache(cacheURL), cached.contentHash == contentHash {
            let outputTokens = estimatedOutputTokens(cached.distillation)
            return DistillResult(
                // Cache version 2 = written by the heuristic fallback.
                outcome: .cached(cached.distillation, heuristic: cached.version >= 2),
                stats: BriefingDistillationNoteStats(
                    noteId: note.id,
                    title: note.title,
                    status: "cached",
                    promptTokens: 0,
                    outputTokens: outputTokens,
                    wallMs: 0,
                    effectiveTokensPerSecond: nil,
                    error: nil
                )
            )
        }

        if forceLocalSimulatorFallback {
            return localFallbackDistill(note: note, contentHash: contentHash, cacheURL: cacheURL, wallMs: 0)
        }

        guard #available(iOS 26.0, *) else {
            return failedDistill(note: note, error: "iOS 26 required", wallMs: 0, shouldStop: true)
        }

        let start = Date()

        do {
            // Permissive content-transformation guardrails: Apple's sanctioned
            // mode for summarizing/extracting the user's OWN content. On-device
            // comparison (2026-06-11) cut distillation refusals from 4/23 to
            // 1/23 on real notes with edgy-but-personal content.
            let result = try await BriefingGeneration.distill(
                content: note.content,
                kind: .permissiveGuardrails
            )
            let distillation = result.distillation
            let wallMs = elapsedMs(since: start)
            let outputTokens = estimatedOutputTokens(distillation)
            writeCache(
                BriefingDistillationCache(
                    version: 1,
                    noteId: note.id,
                    title: note.title,
                    contentHash: contentHash,
                    distillation: distillation
                ),
                to: cacheURL
            )
            return DistillResult(
                outcome: .distilled(distillation, heuristic: false),
                stats: BriefingDistillationNoteStats(
                    noteId: note.id,
                    title: note.title,
                    status: result.retriedAfterContextOverflow
                        ? "distilled (retried at half prompt budget)"
                        : "distilled",
                    promptTokens: result.promptTokens,
                    outputTokens: outputTokens,
                    wallMs: wallMs,
                    effectiveTokensPerSecond: tokensPerSecond(outputTokens, wallMs: wallMs),
                    error: nil
                )
            )
        } catch {
            let description = BriefingGeneration.errorDescription(error)
            if canUseLocalSimulatorFallback {
                forceLocalSimulatorFallback = true
                return localFallbackDistill(
                    note: note,
                    contentHash: contentHash,
                    cacheURL: cacheURL,
                    wallMs: elapsedMs(since: start)
                )
            }
            if BriefingGeneration.isHeuristicFallbackWorthy(error) {
                // Guardrail/refusal/decoding failures won't succeed on retry;
                // a heuristic distillation keeps the note in the briefing
                // instead of silently dropping it.
                return localFallbackDistill(
                    note: note,
                    contentHash: contentHash,
                    cacheURL: cacheURL,
                    wallMs: elapsedMs(since: start),
                    status: "heuristic fallback (\(description.split(separator: ":").first.map(String.init) ?? "model error"))"
                )
            }
            let shouldStop = BriefingGeneration.isRateLimited(error)
            return failedDistill(
                note: note,
                error: "Distillation failed: \(description)",
                wallMs: elapsedMs(since: start),
                shouldStop: shouldStop
            )
        }
    }

    private func localFallbackDistill(
        note: BriefingSelectedNote,
        contentHash: String,
        cacheURL: URL,
        wallMs: Int,
        status: String = "simulator fallback"
    ) -> DistillResult {
        let distillation = BriefingLocalFallback.distill(note: note)
        let outputTokens = estimatedOutputTokens(distillation)
        writeCache(
            BriefingDistillationCache(
                version: 2,
                noteId: note.id,
                title: note.title,
                contentHash: contentHash,
                distillation: distillation
            ),
            to: cacheURL
        )
        return DistillResult(
            outcome: .distilled(distillation, heuristic: true),
            stats: BriefingDistillationNoteStats(
                noteId: note.id,
                title: note.title,
                status: status,
                promptTokens: 0,
                outputTokens: outputTokens,
                wallMs: wallMs,
                effectiveTokensPerSecond: tokensPerSecond(outputTokens, wallMs: wallMs),
                error: nil
            )
        )
    }

    private func failedDistill(
        note: BriefingSelectedNote,
        error: String,
        wallMs: Int,
        shouldStop: Bool
    ) -> DistillResult {
        DistillResult(
            outcome: .failed(shouldStop: shouldStop),
            stats: BriefingDistillationNoteStats(
                noteId: note.id,
                title: note.title,
                status: shouldStop ? "stopped" : "failed",
                promptTokens: 0,
                outputTokens: 0,
                wallMs: wallMs,
                effectiveTokensPerSecond: nil,
                error: error
            )
        )
    }

    private func writeBriefingNote(
        digest: String,
        stats: BriefingRunStats,
        store: NotesStore,
        date: Date
    ) async -> String {
        let noteId = BriefingFormatting.outputNoteId(for: date)
        var noteStats = stats
        if noteStats.finishedAt == nil {
            noteStats.finishedAt = Date()
            noteStats.environment = await finishEnvironment(noteStats.environment)
        }
        let content = briefingNoteContent(digest: digest, stats: noteStats, date: date)
        await store.write(noteId, content: content)
        return noteId
    }

    private func briefingNoteContent(digest: String, stats: BriefingRunStats, date: Date) -> String {
        let title = "Daily Briefing \(BriefingFormatting.outputDateFormatter.string(from: date))"
        var lines = [
            "# \(title)",
            "",
            digest.isEmpty ? "No briefing text was generated." : digest,
            "",
            "*Generated on-device by \(stats.generationSource) · \(BriefingFormatting.timestampFormatter.string(from: Date())) · model may make mistakes*",
            "",
            "## Run stats",
            "",
            "- Total: \(BriefingFormatting.milliseconds(stats.totalWallMs))",
            "- Availability: \(stats.modelAvailability)",
            "- Source: \(stats.generationSource)",
            "- Style: \(stats.customStyle.map { "custom — \"\($0.prefix(120))\"" } ?? "default chief-of-staff brief")",
            "- Notes selected: \(stats.selectedNotes)",
            "- Notes included in context: \(stats.notesIncludedInC2)",
            "- Distilled: \(stats.distilledNotes)",
            "- Skipped cached: \(stats.skippedCached)",
            "- Failed distillations: \(stats.failedDistillations)",
            "- Digest prompt tokens: \(stats.digestPromptTokens) (\(stats.tokenCountSource))",
            "- Digest output tokens: \(stats.digestOutputTokens) (\(BriefingFormatting.rate(stats.digestEffectiveTokensPerSecond)))",
            "- Citation/entity flags: \(stats.verificationFlags.count)",
            "- Thermal: \(stats.environment.thermalStateStart) → \(stats.environment.thermalStateEnd)",
            "- Battery: \(stats.environment.batteryLevelStart) \(stats.environment.batteryStateStart) → \(stats.environment.batteryLevelEnd) \(stats.environment.batteryStateEnd)"
        ]

        if !stats.verificationFlags.isEmpty {
            lines += ["", "### Verification flags", ""]
            lines += stats.verificationFlags.map { "- \($0)" }
        }
        if let error = stats.error {
            lines += ["", "### Error", "", error]
        }
        return lines.joined(separator: "\n") + "\n"
    }

    private func finish(
        _ initialStats: BriefingRunStats,
        notesRoot: URL,
        progress: @escaping @MainActor (BriefingProgress) -> Void
    ) async -> BriefingRunStats {
        var stats = initialStats
        stats.finishedAt = Date()
        stats.environment = await finishEnvironment(stats.environment)
        await persist(stats: stats, notesRoot: notesRoot)
        await report(
            stats.canceled ? "Canceled" : stats.error == nil ? "Done" : "Stopped",
            stats.error ?? "Daily briefing run complete.",
            completed: stats.selectedNotes,
            total: stats.selectedNotes,
            indeterminate: false,
            progress: progress
        )
        return stats
    }

    private func makeInitialStats(startedAt: Date) async -> BriefingRunStats {
        BriefingRunStats(
            startedAt: startedAt,
            finishedAt: nil,
            modelAvailability: "unchecked",
            generationSource: "Apple Foundation Models",
            tokenCountSource: BriefingTextMetrics.tokenCountSource,
            selectedNotes: 0,
            distilledNotes: 0,
            skippedCached: 0,
            failedDistillations: 0,
            notesIncludedInC2: 0,
            digestPromptTokens: 0,
            digestOutputTokens: 0,
            digestWallMs: 0,
            digestEffectiveTokensPerSecond: nil,
            stageTimings: [],
            distillationStats: [],
            verificationFlags: [],
            outputNoteId: nil,
            environment: await captureEnvironment(),
            error: nil,
            canceled: false,
            customStyle: nil
        )
    }

    @MainActor
    private func captureEnvironment() -> BriefingEnvironmentStats {
        UIDevice.current.isBatteryMonitoringEnabled = true
        return BriefingEnvironmentStats(
            foregroundState: UIApplication.shared.applicationState.description,
            thermalStateStart: ProcessInfo.processInfo.thermalState.description,
            thermalStateEnd: ProcessInfo.processInfo.thermalState.description,
            batteryLevelStart: batteryLevelDescription(UIDevice.current.batteryLevel),
            batteryLevelEnd: batteryLevelDescription(UIDevice.current.batteryLevel),
            batteryStateStart: UIDevice.current.batteryState.description,
            batteryStateEnd: UIDevice.current.batteryState.description,
            iOSVersion: UIDevice.current.systemVersion,
            deviceModel: deviceModel()
        )
    }

    @MainActor
    private func finishEnvironment(_ environment: BriefingEnvironmentStats) -> BriefingEnvironmentStats {
        UIDevice.current.isBatteryMonitoringEnabled = true
        var out = environment
        out.thermalStateEnd = ProcessInfo.processInfo.thermalState.description
        out.batteryLevelEnd = batteryLevelDescription(UIDevice.current.batteryLevel)
        out.batteryStateEnd = UIDevice.current.batteryState.description
        return out
    }

    @MainActor
    private func report(
        _ stage: String,
        _ detail: String,
        completed: Int,
        total: Int,
        indeterminate: Bool,
        progress: @escaping @MainActor (BriefingProgress) -> Void
    ) {
        progress(BriefingProgress(
            stage: stage,
            detail: detail,
            completed: completed,
            total: total,
            indeterminate: indeterminate
        ))
    }

    private func persist(stats: BriefingRunStats, notesRoot: URL) async {
        await Task.detached(priority: .utility) { [fileManager] in
            do {
                let root = notesRoot.appendingPathComponent(".generated/briefing", isDirectory: true)
                let runs = root.appendingPathComponent("runs", isDirectory: true)
                try fileManager.createDirectory(at: runs, withIntermediateDirectories: true)
                let encoder = JSONEncoder()
                encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
                encoder.dateEncodingStrategy = .iso8601
                let data = try encoder.encode(stats)
                try data.write(to: root.appendingPathComponent("last-run.json"), options: .atomic)
                let stamp = BriefingFormatting.outputDateFormatter.string(from: stats.startedAt)
                    + "-"
                    + String(Int(stats.startedAt.timeIntervalSince1970))
                try data.write(to: runs.appendingPathComponent("\(stamp).json"), options: .atomic)
                self.pruneRuns(in: runs, keeping: 20, fileManager: fileManager)
            } catch {
                NSLog("[BriefingEngine] failed to persist stats: \(error.localizedDescription)")
            }
        }.value
    }

    private func cacheFileURL(for noteId: String, notesRoot: URL) -> URL {
        notesRoot
            .appendingPathComponent(".generated/briefing/distilled", isDirectory: true)
            .appendingPathComponent("\(sha256(noteId).prefix(24)).json")
    }

    private func loadCache(_ url: URL) -> BriefingDistillationCache? {
        guard let data = try? Data(contentsOf: url) else { return nil }
        return try? JSONDecoder().decode(BriefingDistillationCache.self, from: data)
    }

    private func writeCache(_ cache: BriefingDistillationCache, to url: URL) {
        do {
            try fileManager.createDirectory(
                at: url.deletingLastPathComponent(),
                withIntermediateDirectories: true
            )
            let encoder = JSONEncoder()
            encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
            let data = try encoder.encode(cache)
            try data.write(to: url, options: .atomic)
        } catch {
            NSLog("[BriefingEngine] failed to write distillation cache: \(error.localizedDescription)")
        }
    }

    private func estimatedOutputTokens(_ distillation: BriefingDistillation) -> Int {
        let data = (try? JSONEncoder().encode(distillation)) ?? Data()
        return BriefingTextMetrics.estimatedTokenCount(String(data: data, encoding: .utf8) ?? "")
    }

    private func sha256(_ value: String) -> String {
        SHA256.hash(data: Data(value.utf8)).map { String(format: "%02x", $0) }.joined()
    }

    private func timing(_ name: String, since start: Date) -> BriefingStageTiming {
        BriefingStageTiming(name: name, wallMs: elapsedMs(since: start))
    }

    private func elapsedMs(since start: Date) -> Int {
        Int(Date().timeIntervalSince(start) * 1000)
    }

    private func tokensPerSecond(_ tokens: Int, wallMs: Int) -> Double? {
        guard wallMs > 0 else { return nil }
        return Double(tokens) / (Double(wallMs) / 1000.0)
    }

    /// The user's briefing style description (Settings → Labs). The env var
    /// override exists for automated device runs (devicectl launch -e).
    static func currentBriefingStyle() -> String? {
        let env = ProcessInfo.processInfo.environment["FUTO_BRIEFING_STYLE"]
        let raw = (env?.isEmpty == false ? env : UserDefaults.standard.string(forKey: "futo.briefingStyle")) ?? ""
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }

    @available(iOS 26.0, *)
    private static func unavailableDescription(
        _ reason: SystemLanguageModel.Availability.UnavailableReason
    ) -> (label: String, message: String) {
        switch reason {
        case .deviceNotEligible:
            return ("deviceNotEligible", "This device is not eligible for Apple Intelligence.")
        case .appleIntelligenceNotEnabled:
            return ("appleIntelligenceNotEnabled", "Apple Intelligence is not enabled. Enable it in Settings and try again.")
        case .modelNotReady:
            return ("modelNotReady", "The system model is not ready yet. Try again after it finishes downloading.")
        @unknown default:
            return ("unknown", "The system model is unavailable.")
        }
    }

    private var canUseLocalSimulatorFallback: Bool {
        #if targetEnvironment(simulator)
        true
        #else
        false
        #endif
    }

    private func deviceModel() -> String {
        var systemInfo = utsname()
        uname(&systemInfo)
        let mirror = Mirror(reflecting: systemInfo.machine)
        return mirror.children.reduce("") { identifier, element in
            guard let value = element.value as? Int8, value != 0 else { return identifier }
            return identifier + String(UnicodeScalar(UInt8(value)))
        }
    }

    private func batteryLevelDescription(_ level: Float) -> String {
        guard level >= 0 else { return "unknown" }
        return String(format: "%.0f%%", level * 100.0)
    }

    private func pruneRuns(in runs: URL, keeping count: Int, fileManager: FileManager) {
        guard let urls = try? fileManager.contentsOfDirectory(
            at: runs,
            includingPropertiesForKeys: [.contentModificationDateKey]
        ) else { return }
        let sorted = urls.sorted { lhs, rhs in
            let leftValues = try? lhs.resourceValues(forKeys: [.contentModificationDateKey])
            let rightValues = try? rhs.resourceValues(forKeys: [.contentModificationDateKey])
            let left = leftValues?.contentModificationDate ?? .distantPast
            let right = rightValues?.contentModificationDate ?? .distantPast
            return left > right
        }
        for stale in sorted.dropFirst(count) {
            try? fileManager.removeItem(at: stale)
        }
    }
}

private extension UIApplication.State {
    var description: String {
        switch self {
        case .active: return "active"
        case .inactive: return "inactive"
        case .background: return "background"
        @unknown default: return "unknown"
        }
    }
}

private extension ProcessInfo.ThermalState {
    var description: String {
        switch self {
        case .nominal: return "nominal"
        case .fair: return "fair"
        case .serious: return "serious"
        case .critical: return "critical"
        @unknown default: return "unknown"
        }
    }
}

private extension UIDevice.BatteryState {
    var description: String {
        switch self {
        case .unknown: return "unknown"
        case .unplugged: return "unplugged"
        case .charging: return "charging"
        case .full: return "full"
        @unknown default: return "unknown"
        }
    }
}
