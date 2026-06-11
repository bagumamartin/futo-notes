import CryptoKit
import Foundation
import FoundationModels

/// macOS CLI harness for the daily-briefing pipeline.
///
/// Compiles the REAL pipeline sources (BriefingModels.swift +
/// BriefingGeneration.swift) against the macOS Foundation Models runtime so
/// prompt/budget/verifier changes can be exercised on real notes without a
/// simulator or device. Reads the notes root READ-ONLY; all output (briefing
/// note, distillation cache, run log) goes to the --out directory.
///
/// Build + run:
///   cd apps/ios
///   xcrun swiftc -parse-as-library -O \
///     Sources/Models.swift Sources/BriefingModels.swift Sources/BriefingGeneration.swift \
///     Harness/BriefingHarness.swift -o /tmp/briefing-harness
///   /tmp/briefing-harness ~/Documents/futo-notes --out /tmp/briefing-harness-out
@main
struct BriefingHarness {
    static func main() async {
        guard #available(macOS 26.0, *) else {
            fputs("error: this harness needs macOS 26 (Foundation Models).\n", stderr)
            exit(1)
        }
        await run()
    }

    @available(macOS 26.0, *)
    static func run() async {
        var args = Array(CommandLine.arguments.dropFirst())
        var outDir = URL(fileURLWithPath: "/tmp/briefing-harness-out")
        var useCache = true
        var replayDigestPath: String?
        var localOnly = false
        var experiments = false
        var capOverride: Int?
        var customStyle: String?
        var notesRoot = FileManager.default.homeDirectoryForCurrentUser
            .appendingPathComponent("Documents/futo-notes")

        var positional: [String] = []
        var index = 0
        while index < args.count {
            switch args[index] {
            case "--out":
                index += 1
                outDir = URL(fileURLWithPath: args[index])
            case "--no-cache":
                useCache = false
            case "--local":
                // Distill + digest via BriefingLocalFallback (no model). Tests
                // selection/C2/verify plumbing when Apple Intelligence is off.
                localOnly = true
            case "--experiments":
                // Run every digest variant over the same distillation items
                // and write a side-by-side comparison (needs the model for
                // meaningful output; without it each variant records its error).
                experiments = true
            case "--replay":
                // Skip generation; read a digest (e.g. one a device produced)
                // from a file and run repair + verification against a C2
                // bundle built from local-fallback distillations.
                index += 1
                replayDigestPath = args[index]
            case "--style":
                // User-described briefing style (Settings → Labs equivalent).
                index += 1
                customStyle = args[index]
            case "--cap":
                // Response token cap to assume for truncation repair (use the
                // cap the replayed digest was generated with, e.g. 350).
                index += 1
                capOverride = Int(args[index])
            default:
                positional.append(args[index])
            }
            index += 1
        }
        if let path = positional.first {
            notesRoot = URL(fileURLWithPath: (path as NSString).expandingTildeInPath)
        }
        args = []

        let needsModel = replayDigestPath == nil && !localOnly
        let model = SystemLanguageModel.default
        print("notes root: \(notesRoot.path)")
        print("output dir: \(outDir.path)")
        print("model availability: \(availabilityDescription(model.availability))")
        if needsModel, case .available = model.availability {} else if needsModel {
            fputs("error: Foundation Models unavailable on this Mac — use --local/--replay or the simulator.\n", stderr)
            exit(2)
        }

        let fm = FileManager.default
        try? fm.createDirectory(at: outDir.appendingPathComponent("distilled"), withIntermediateDirectories: true)

        // ── Select ──
        let all = scanNotes(root: notesRoot)
        let selected = BriefingSelection.recentNotes(from: all)
        print("\nnotes scanned: \(all.count), selected (21d, cap 40): \(selected.count)")

        // ── Distill ──
        var c2Items: [BriefingC2Item] = []
        var failed: [(String, String)] = []
        var cached = 0
        var retried = 0
        let distillStart = Date()
        for (i, item) in selected.enumerated() {
            let content = (try? String(contentsOf: notesRoot.appendingPathComponent(item.id + ".md"), encoding: .utf8)) ?? ""
            let note = BriefingSelectedNote(id: item.id, title: item.title, modified: item.modified, content: content)
            let hash = sha256(content)
            let cacheURL = outDir.appendingPathComponent("distilled/\(sha256(item.id).prefix(24)).json")

            if localOnly || replayDigestPath != nil {
                c2Items.append(BriefingC2Item(
                    note: note,
                    distillation: BriefingLocalFallback.distill(note: note),
                    heuristic: true
                ))
                continue
            }

            if useCache,
               let data = try? Data(contentsOf: cacheURL),
               let entry = try? JSONDecoder().decode(BriefingDistillationCache.self, from: data),
               entry.contentHash == hash {
                cached += 1
                c2Items.append(BriefingC2Item(note: note, distillation: entry.distillation))
                print(String(format: "[%2d/%d] cached     %@", i + 1, selected.count, item.title))
                continue
            }

            let start = Date()
            do {
                let result = try await BriefingGeneration.distill(content: content)
                if result.retriedAfterContextOverflow { retried += 1 }
                c2Items.append(BriefingC2Item(note: note, distillation: result.distillation))
                let entry = BriefingDistillationCache(
                    version: 1, noteId: item.id, title: item.title,
                    contentHash: hash, distillation: result.distillation
                )
                if let data = try? JSONEncoder().encode(entry) {
                    try? data.write(to: cacheURL, options: .atomic)
                }
                print(String(
                    format: "[%2d/%d] distilled  %@ (%.1fs%@, ~%d prompt tok)",
                    i + 1, selected.count, item.title,
                    Date().timeIntervalSince(start),
                    result.retriedAfterContextOverflow ? ", RETRIED at half budget" : "",
                    result.promptTokens
                ))
            } catch {
                let description = BriefingGeneration.errorDescription(error)
                failed.append((item.title, description))
                print(String(
                    format: "[%2d/%d] FAILED     %@ (%.1fs): %@",
                    i + 1, selected.count, item.title,
                    Date().timeIntervalSince(start), description
                ))
            }
        }
        print(String(
            format: "\ndistill done in %.1fs: %d ok (%d cached, %d retried), %d failed",
            Date().timeIntervalSince(distillStart), c2Items.count, cached, retried, failed.count
        ))

        // ── Experiments mode: every variant over the same items ──
        if experiments {
            let todayLine = "Today is \(BriefingFormatting.outputDateFormatter.string(from: Date()))."
            let results = await BriefingExperimentRunner.run(
                items: c2Items,
                todayLine: todayLine
            ) { stage in print("  running \(stage)") }
            let report = BriefingExperimentReport.render(
                results: results, date: Date(), noteCount: c2Items.count
            )
            print("\n" + report)
            let outNote = outDir.appendingPathComponent("Digest Experiments harness.md")
            try? report.write(to: outNote, atomically: true, encoding: .utf8)
            let record = BriefingExperimentRunRecord(
                startedAt: Date(),
                noteCount: c2Items.count,
                noteTitles: c2Items.map { $0.note.title },
                defaultBundle: BriefingC2Builder.build(
                    items: c2Items,
                    instructions: BriefingGeneration.digestInstructions,
                    todayLine: todayLine
                ).bundle,
                results: results
            )
            let encoder = JSONEncoder()
            encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
            encoder.dateEncodingStrategy = .iso8601
            if let data = try? encoder.encode(record) {
                try? data.write(to: outDir.appendingPathComponent("experiments-last.json"), options: .atomic)
            }
            print("\nwrote \(outNote.path)")
            return
        }

        // ── Assemble + digest ──
        let todayLine = "Today is \(BriefingFormatting.outputDateFormatter.string(from: Date()))."
        if let customStyle { print("custom style: \(customStyle)") }
        let c2 = BriefingC2Builder.build(
            items: c2Items,
            instructions: BriefingGeneration.composedDigestInstructions(custom: customStyle),
            todayLine: todayLine
        )
        print("C2: \(c2.included.count)/\(c2Items.count) notes included, ~\(c2.promptTokens) prompt tokens")

        let digestStart = Date()
        do {
            let raw: String
            if let replayDigestPath {
                raw = try String(contentsOf: URL(fileURLWithPath: replayDigestPath), encoding: .utf8)
                print("replaying digest from \(replayDigestPath)")
            } else if localOnly {
                raw = BriefingLocalFallback.digest(todayLine: todayLine, included: c2.included)
            } else {
                raw = try await BriefingGeneration.digest(todayLine: todayLine, bundle: c2.bundle, custom: customStyle)
            }
            let repair = BriefingDigestRepair.repair(
                raw,
                responseTokenCap: capOverride ?? BriefingGeneration.digestResponseTokenCap
            )
            let elapsed = Date().timeIntervalSince(digestStart)
            print(String(
                format: "digest done in %.1fs, ~%d output tokens%@",
                elapsed,
                BriefingTextMetrics.estimatedTokenCount(repair.text),
                repair.truncated ? " — TRUNCATED at cap, trimmed to last sentence" : ""
            ))

            var flags = BriefingVerifier.verify(digest: repair.text, included: c2.included, c2Bundle: c2.bundle)
            if repair.truncated {
                flags.insert("Digest hit the response token cap; trailing incomplete sentence was trimmed.", at: 0)
            }

            print("\n──── digest ────\n\(repair.text)\n────────────────")
            print("\nverification flags: \(flags.count)")
            for flag in flags { print("  - \(flag)") }

            var noteLines = ["# Daily Briefing (harness)", "", repair.text, "", "## Flags", ""]
            if flags.isEmpty {
                noteLines.append("none")
            } else {
                noteLines += flags.map { "- \($0)" }
            }
            noteLines += ["", "## Failed distillations", ""]
            if failed.isEmpty {
                noteLines.append("none")
            } else {
                noteLines += failed.map { "- \($0.0): \($0.1)" }
            }
            let noteText = noteLines.joined(separator: "\n") + "\n"
            let outNote = outDir.appendingPathComponent("Daily Briefing harness.md")
            try? noteText.write(to: outNote, atomically: true, encoding: .utf8)
            print("\nwrote \(outNote.path)")
        } catch {
            fputs("digest FAILED: \(BriefingGeneration.errorDescription(error))\n", stderr)
            exit(3)
        }
    }

    static func scanNotes(root: URL) -> [NoteItem] {
        let fm = FileManager.default
        guard let enumerator = fm.enumerator(
            at: root,
            includingPropertiesForKeys: [.contentModificationDateKey, .isRegularFileKey],
            options: [.skipsHiddenFiles]
        ) else { return [] }

        var items: [NoteItem] = []
        for case let url as URL in enumerator {
            guard url.pathExtension == "md" else { continue }
            let values = try? url.resourceValues(forKeys: [.contentModificationDateKey, .isRegularFileKey])
            guard values?.isRegularFile == true else { continue }
            let rel = url.path.replacingOccurrences(of: root.path + "/", with: "")
            let id = String(rel.dropLast(3))
            let title = (id as NSString).lastPathComponent
            let folder = (id as NSString).deletingLastPathComponent
            items.append(NoteItem(
                id: id,
                title: title,
                folder: folder,
                modified: values?.contentModificationDate ?? .distantPast,
                preview: "",
                tags: []
            ))
        }
        return items
    }

    @available(macOS 26.0, *)
    static func availabilityDescription(_ availability: SystemLanguageModel.Availability) -> String {
        switch availability {
        case .available: return "available"
        case .unavailable(let reason): return "unavailable: \(reason)"
        }
    }

    static func sha256(_ value: String) -> String {
        SHA256.hash(data: Data(value.utf8)).map { String(format: "%02x", $0) }.joined()
    }
}
