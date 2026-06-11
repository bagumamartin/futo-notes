import Foundation
import FoundationModels

/// Digest experiment variants — different prompt/pipeline strategies fed the
/// SAME distillation items so outputs are directly comparable. UIKit-free:
/// shared by the iOS app (Labs → Digest experiments) and the macOS harness.
///
/// Variant matrix (each isolates one dimension against A):
///   A baseline        — current production prompt, recency-ordered bundle
///   B strict-template — exact markdown skeleton, per-section bullet caps
///   C guided          — @Generable structured digest, rendered in code
///   D recency-dated   — C2 blocks annotated "(edited N days ago)"
///   E two-pass        — three small per-section calls, assembled in code
///   F value-ranked    — bundle ordered by distillation richness, not recency

@available(iOS 26.0, macOS 26.0, *)
@Generable(description: "A daily briefing digest grounded in the provided notes")
struct GeneratedDigestSections {
    @Guide(description: "The 1 to 3 things that matter most today, most important first")
    var top_priorities: [GeneratedDigestPoint]

    @Guide(description: "Things that are blocked or waiting, and why. Empty if nothing is blocked")
    var blocked: [GeneratedDigestPoint]

    @Guide(description: "The 2 to 5 concrete next actions, as imperatives, most important first")
    var next_actions: [GeneratedDigestPoint]
}

@available(iOS 26.0, macOS 26.0, *)
@Generable(description: "One briefing point grounded in a single source note")
struct GeneratedDigestPoint {
    @Guide(description: "One concrete, specific sentence using facts from the note. No generic advice")
    var point: String

    @Guide(description: "The exact title of the source note this point came from")
    var source_note_title: String
}

/// Structured digest with model-chosen sections — keeps guided generation's
/// guarantees (citations by construction, no mid-sentence truncation) while
/// letting a user-described briefing style dictate the sections themselves.
@available(iOS 26.0, macOS 26.0, *)
@Generable(description: "A briefing fulfilling the user's requested style, grounded in the provided notes")
struct GeneratedFlexibleDigest {
    @Guide(description: "1 to 4 sections that together fulfill the user's requested briefing")
    var sections: [GeneratedFlexibleSection]
}

@available(iOS 26.0, macOS 26.0, *)
@Generable(description: "One section of the briefing")
struct GeneratedFlexibleSection {
    @Guide(description: "Short section heading matching the user's request")
    var heading: String

    var points: [GeneratedDigestPoint]
}

struct BriefingVariantResult: Codable, Identifiable, Sendable {
    var id: String
    var name: String
    var summary: String
    var digest: String
    var bundleNoteCount: Int
    var bundlePromptTokens: Int
    var outputTokens: Int
    var wallMs: Int
    var truncated: Bool
    var verificationFlags: [String]
    var error: String?
}

@available(iOS 26.0, macOS 26.0, *)
struct BriefingDigestVariant {
    let id: String
    let name: String
    /// One-line description shown in the experiments report.
    let summary: String
    /// Builds this variant's C2 bundle from the shared items.
    let buildBundle: (_ items: [BriefingC2Item], _ todayLine: String, _ now: Date) -> BriefingC2Result
    /// Generates the digest markdown for this variant.
    let generate: (_ todayLine: String, _ c2: BriefingC2Result) async throws -> String
    /// Response token cap used for truncation detection.
    let responseTokenCap: Int
}

@available(iOS 26.0, macOS 26.0, *)
enum BriefingExperimentVariants {
    // ── Pure helpers (deterministic, unit-testable) ──

    /// C2 block annotated with edit recency (variant D).
    static func datedBlockText(for item: BriefingC2Item, now: Date) -> String {
        let base = BriefingC2Builder.blockText(for: item)
        let days = max(0, Int(now.timeIntervalSince(item.note.modified) / 86_400))
        let age = days == 0 ? "edited today" : days == 1 ? "edited yesterday" : "edited \(days) days ago"
        guard let headerEnd = base.firstIndex(of: "\n") else { return base + " (\(age))" }
        return base[base.startIndex..<headerEnd] + " (\(age))" + base[headerEnd...]
    }

    /// Information-richness score for variant F's ordering. Decisions and
    /// open questions are what a chief-of-staff digest is made of; bare lists
    /// (groceries, packing) score ~0 and fall to the back of the bundle.
    static func valueScore(_ distillation: BriefingDistillation) -> Int {
        var score = 0
        score += 3 * distillation.decisions.count
        score += 2 * distillation.open_questions.count
        score += 2 * min(distillation.action_items.count, 4)
        score += distillation.people.isEmpty ? 0 : 1
        score += distillation.organizations.isEmpty ? 0 : 1
        if distillation.note_type == "meeting" { score += 2 }
        return score
    }

    static func valueRanked(_ items: [BriefingC2Item]) -> [BriefingC2Item] {
        items.enumerated().sorted { lhs, rhs in
            let l = valueScore(lhs.element.distillation)
            let r = valueScore(rhs.element.distillation)
            if l != r { return l > r }
            return lhs.offset < rhs.offset // stable: keep recency order within ties
        }.map { $0.element }
    }

    /// Structured-output source titles sometimes echo the bundle's "### "
    /// block headers — strip markdown heading markers so [[wikilinks]] match
    /// real note titles.
    static func cleanedSourceTitle(_ raw: String) -> String {
        raw.trimmingCharacters(in: .whitespacesAndNewlines)
            .replacingOccurrences(of: #"^#{1,6}\s*"#, with: "", options: .regularExpression)
            .trimmingCharacters(in: .whitespacesAndNewlines)
    }

    /// Markdown for variant C's structured output.
    static func renderGuidedDigest(
        topPriorities: [(point: String, title: String)],
        blocked: [(point: String, title: String)],
        nextActions: [(point: String, title: String)]
    ) -> String {
        func bullets(_ points: [(point: String, title: String)]) -> [String] {
            points.map { point in
                let text = point.point.trimmingCharacters(in: .whitespacesAndNewlines)
                let title = cleanedSourceTitle(point.title)
                return title.isEmpty ? "- \(text)" : "- \(text) [[\(title)]]"
            }
        }
        var lines = ["## Top priorities"]
        lines += bullets(topPriorities)
        lines += ["", "## Blocked"]
        lines += blocked.isEmpty ? ["- Nothing is blocked."] : bullets(blocked)
        lines += ["", "## Do next"]
        lines += bullets(nextActions)
        return lines.joined(separator: "\n")
    }

    /// Assembles variant E's three section responses.
    static func assembleSections(priorities: String, blocked: String, next: String) -> String {
        [
            "## Top priorities", priorities.trimmingCharacters(in: .whitespacesAndNewlines),
            "", "## Blocked", blocked.trimmingCharacters(in: .whitespacesAndNewlines),
            "", "## Do next", next.trimmingCharacters(in: .whitespacesAndNewlines)
        ].joined(separator: "\n")
    }

    // ── Instructions ──

    static let templateInstructions = """
    You are my chief of staff. From the provided notes, produce a daily briefing in EXACTLY this markdown structure, with nothing before or after it:

    ## Top priorities
    - <the most important thing today, one concrete sentence> [[Note title]]
    (1 to 3 bullets)

    ## Blocked
    - <what is blocked and why> [[Note title]]
    (or exactly "- Nothing is blocked." if the notes show no blockers)

    ## Do next
    - <imperative action> [[Note title]]
    (2 to 4 bullets, most important first)

    Every bullet must state a specific fact taken from the notes — never generic advice like "gather feedback" or "allocate resources". Cite the source note title in double square brackets exactly as given. Never invent anything not present in the notes. Do not cite the same note more than twice.
    """

    static let recencyInstructions = BriefingGeneration.digestInstructions + """


    Each note shows when it was last edited. Weight recently edited notes higher when deciding what matters today; an old untouched note rarely belongs in top priorities.
    """

    static let guidedInstructions = """
    You are my chief of staff. From the provided notes extract: the things that matter most today, anything blocked and why, and the concrete next actions. Every point must be specific and grounded in the notes — never generic advice. source_note_title must exactly match one of the note titles in the input.
    """

    static let sectionPrioritiesInstructions = """
    From the provided notes, name the 1 to 3 things that matter most today. One markdown bullet each, one concrete sentence per bullet, most important first. Cite the source note title in double square brackets exactly as given, like [[Note title]]. Never state anything not in the notes. Maximum 60 words. Output only the bullets.
    """

    static let sectionBlockedInstructions = """
    From the provided notes, list anything that is blocked or waiting, and why, as markdown bullets. Cite the source note title in double square brackets exactly as given. If the notes show nothing blocked, output exactly: - Nothing is blocked. Never state anything not in the notes. Maximum 50 words. Output only the bullets.
    """

    static let sectionNextInstructions = """
    From the provided notes, give the 2 to 5 concrete next actions as imperative markdown bullets, most important first. Cite the source note title in double square brackets exactly as given. Never state anything not in the notes. Maximum 70 words. Output only the bullets.
    """

    /// A variant generating with a user-described briefing style (Settings →
    /// Labs "briefing style") — used to validate custom styles on-device.
    static func customStyle(id: String, style: String) -> BriefingDigestVariant {
        BriefingDigestVariant(
            id: id,
            name: "custom-style",
            summary: "User-described briefing: \"\(String(style.prefix(100)))\"",
            buildBundle: { items, todayLine, _ in
                BriefingC2Builder.build(
                    items: items,
                    instructions: BriefingGeneration.composedDigestInstructions(custom: style),
                    todayLine: todayLine
                )
            },
            generate: { todayLine, c2 in
                try await BriefingGeneration.digest(todayLine: todayLine, bundle: c2.bundle, custom: style)
            },
            responseTokenCap: BriefingGeneration.digestResponseTokenCap
        )
    }

    static func renderFlexibleDigest(_ sections: [(heading: String, points: [(point: String, title: String)])]) -> String {
        var lines: [String] = []
        for section in sections {
            if !lines.isEmpty { lines.append("") }
            lines.append("## \(section.heading.trimmingCharacters(in: .whitespacesAndNewlines))")
            for point in section.points {
                let text = point.point.trimmingCharacters(in: .whitespacesAndNewlines)
                let title = cleanedSourceTitle(point.title)
                lines.append(title.isEmpty ? "- \(text)" : "- \(text) [[\(title)]]")
            }
        }
        return lines.joined(separator: "\n")
    }

    /// Style variant generating with greedy (deterministic) sampling.
    static func customStyleGreedy(id: String, style: String) -> BriefingDigestVariant {
        BriefingDigestVariant(
            id: id,
            name: "custom-style-greedy",
            summary: "Same style, greedy (deterministic) sampling instead of temperature 0.4.",
            buildBundle: { items, todayLine, _ in
                BriefingC2Builder.build(
                    items: items,
                    instructions: BriefingGeneration.composedDigestInstructions(custom: style),
                    todayLine: todayLine
                )
            },
            generate: { todayLine, c2 in
                try await BriefingGeneration.digest(todayLine: todayLine, bundle: c2.bundle, custom: style, greedy: true)
            },
            responseTokenCap: BriefingGeneration.digestResponseTokenCap
        )
    }

    /// Style variant with structured output whose sections the model chooses
    /// to fit the style — citations carried per point by construction.
    static func customStyleFlexibleGuided(id: String, style: String) -> BriefingDigestVariant {
        let instructions = BriefingGeneration.composedDigestInstructions(custom: style)
        return BriefingDigestVariant(
            id: id,
            name: "custom-style-guided",
            summary: "Same style via structured generation: model picks 1-4 sections fitting the style, every point carries a source note title; markdown rendered in code.",
            buildBundle: { items, todayLine, _ in
                BriefingC2Builder.build(items: items, instructions: instructions, todayLine: todayLine)
            },
            generate: { todayLine, c2 in
                let session = LanguageModelSession(instructions: instructions)
                let response = try await session.respond(
                    to: todayLine + "\n\n" + c2.bundle,
                    generating: GeneratedFlexibleDigest.self,
                    options: GenerationOptions(temperature: 0.3, maximumResponseTokens: 700)
                )
                return renderFlexibleDigest(response.content.sections.map { section in
                    (section.heading, section.points.map { ($0.point, $0.source_note_title) })
                })
            },
            responseTokenCap: 700
        )
    }

    /// Style variant that re-distills every note with a different distiller
    /// (contentTagging extractor model, or permissive guardrails) before the
    /// standard digest — isolates the distillation dimension. No cache writes.
    static func redistillingVariant(
        id: String,
        style: String,
        kind: BriefingGeneration.DistillerKind
    ) -> BriefingDigestVariant {
        let label = kind == .contentTagging
            ? "contentTagging extractor model"
            : "permissiveContentTransformations guardrails"
        return BriefingDigestVariant(
            id: id,
            name: "redistill-\(kind.rawValue)",
            summary: "Re-distills every note with the \(label), then the standard styled digest. Wall time includes the re-distillation.",
            buildBundle: { items, todayLine, _ in
                BriefingC2Builder.build(
                    items: items,
                    instructions: BriefingGeneration.composedDigestInstructions(custom: style),
                    todayLine: todayLine
                )
            },
            generate: { todayLine, c2 in
                var redistilled: [BriefingC2Item] = []
                var failures = 0
                for item in c2.included {
                    do {
                        let result = try await BriefingGeneration.distill(content: item.note.content, kind: kind)
                        redistilled.append(BriefingC2Item(note: item.note, distillation: result.distillation))
                    } catch {
                        failures += 1
                        continue
                    }
                }
                guard !redistilled.isEmpty else {
                    throw NSError(domain: "BriefingExperiments", code: 1, userInfo: [
                        NSLocalizedDescriptionKey: "all \(c2.included.count) re-distillations failed"
                    ])
                }
                let rebuilt = BriefingC2Builder.build(
                    items: redistilled,
                    instructions: BriefingGeneration.composedDigestInstructions(custom: style),
                    todayLine: todayLine
                )
                let digest = try await BriefingGeneration.digest(
                    todayLine: todayLine, bundle: rebuilt.bundle, custom: style
                )
                guard failures > 0 else { return digest }
                return digest + "\n\n_\(failures) of \(c2.included.count) notes failed re-distillation with this configuration._"
            },
            responseTokenCap: BriefingGeneration.digestResponseTokenCap
        )
    }

    /// The set used for "what would Justin actually get" runs: control +
    /// four strategies around one real user style.
    static func realPromptSet(style: String) -> [BriefingDigestVariant] {
        [
            all()[0], // A — default chief-of-staff brief, no style (control)
            customStyle(id: "R1", style: style),
            customStyleGreedy(id: "R2", style: style),
            customStyleFlexibleGuided(id: "R3", style: style),
            redistillingVariant(id: "R4", style: style, kind: .contentTagging),
            redistillingVariant(id: "R5", style: style, kind: .permissiveGuardrails)
        ]
    }

    // ── The variant set ──

    static func all() -> [BriefingDigestVariant] {
        let defaultBundle: ([BriefingC2Item], String, Date) -> BriefingC2Result = { items, todayLine, _ in
            BriefingC2Builder.build(
                items: items,
                instructions: BriefingGeneration.digestInstructions,
                todayLine: todayLine
            )
        }

        return [
            BriefingDigestVariant(
                id: "A",
                name: "baseline",
                summary: "Production prompt as shipped (chief of staff, 180 words, wikilink citations).",
                buildBundle: defaultBundle,
                generate: { todayLine, c2 in
                    try await BriefingGeneration.digest(todayLine: todayLine, bundle: c2.bundle)
                },
                responseTokenCap: BriefingGeneration.digestResponseTokenCap
            ),

            BriefingDigestVariant(
                id: "B",
                name: "strict-template",
                summary: "Exact markdown skeleton with per-section bullet caps and a no-generic-advice rule.",
                buildBundle: { items, todayLine, _ in
                    BriefingC2Builder.build(
                        items: items,
                        instructions: templateInstructions,
                        todayLine: todayLine
                    )
                },
                generate: { todayLine, c2 in
                    let session = LanguageModelSession(instructions: templateInstructions)
                    let response = try await session.respond(
                        to: todayLine + "\n\n" + c2.bundle,
                        options: GenerationOptions(temperature: 0.4, maximumResponseTokens: 600)
                    )
                    return response.content.trimmingCharacters(in: .whitespacesAndNewlines)
                },
                responseTokenCap: 600
            ),

            BriefingDigestVariant(
                id: "C",
                name: "guided",
                summary: "@Generable structured digest (points + source titles), markdown rendered in code — citations parse by construction, no mid-sentence truncation possible.",
                buildBundle: { items, todayLine, _ in
                    BriefingC2Builder.build(
                        items: items,
                        instructions: guidedInstructions,
                        todayLine: todayLine
                    )
                },
                generate: { todayLine, c2 in
                    let session = LanguageModelSession(instructions: guidedInstructions)
                    let response = try await session.respond(
                        to: todayLine + "\n\n" + c2.bundle,
                        generating: GeneratedDigestSections.self,
                        options: GenerationOptions(temperature: 0.3, maximumResponseTokens: 700)
                    )
                    let sections = response.content
                    return renderGuidedDigest(
                        topPriorities: sections.top_priorities.map { ($0.point, $0.source_note_title) },
                        blocked: sections.blocked.map { ($0.point, $0.source_note_title) },
                        nextActions: sections.next_actions.map { ($0.point, $0.source_note_title) }
                    )
                },
                responseTokenCap: 700
            ),

            BriefingDigestVariant(
                id: "D",
                name: "recency-dated",
                summary: "Baseline prompt, but every C2 block is annotated '(edited N days ago)' and the model is told to weight fresh notes higher.",
                buildBundle: { items, todayLine, now in
                    var lines: [String] = []
                    var included: [BriefingC2Item] = []
                    for item in items {
                        let block = datedBlockText(for: item, now: now)
                        let candidate = (lines + [block]).joined(separator: "\n\n")
                        let tokens = BriefingTextMetrics.estimatedTokenCount(
                            recencyInstructions + "\n" + todayLine + "\n\n" + candidate
                        )
                        if tokens > 2_800 { break }
                        lines.append(block)
                        included.append(item)
                    }
                    let bundle = lines.joined(separator: "\n\n")
                    return BriefingC2Result(
                        bundle: bundle,
                        included: included,
                        promptTokens: BriefingTextMetrics.estimatedTokenCount(
                            recencyInstructions + "\n" + todayLine + "\n\n" + bundle
                        )
                    )
                },
                generate: { todayLine, c2 in
                    let session = LanguageModelSession(instructions: recencyInstructions)
                    let response = try await session.respond(
                        to: todayLine + "\n\n" + c2.bundle,
                        options: GenerationOptions(temperature: 0.4, maximumResponseTokens: 600)
                    )
                    return response.content.trimmingCharacters(in: .whitespacesAndNewlines)
                },
                responseTokenCap: 600
            ),

            BriefingDigestVariant(
                id: "E",
                name: "two-pass-sections",
                summary: "Three small per-section calls (priorities / blocked / next) assembled in code — each completion short and focused.",
                buildBundle: { items, todayLine, _ in
                    BriefingC2Builder.build(
                        items: items,
                        instructions: sectionPrioritiesInstructions,
                        todayLine: todayLine
                    )
                },
                generate: { todayLine, c2 in
                    func section(_ instructions: String, cap: Int) async throws -> String {
                        let session = LanguageModelSession(instructions: instructions)
                        let response = try await session.respond(
                            to: todayLine + "\n\n" + c2.bundle,
                            options: GenerationOptions(temperature: 0.3, maximumResponseTokens: cap)
                        )
                        return response.content
                    }
                    let priorities = try await section(sectionPrioritiesInstructions, cap: 200)
                    let blocked = try await section(sectionBlockedInstructions, cap: 180)
                    let next = try await section(sectionNextInstructions, cap: 220)
                    return assembleSections(priorities: priorities, blocked: blocked, next: next)
                },
                responseTokenCap: 600
            ),

            BriefingDigestVariant(
                id: "F",
                name: "value-ranked",
                summary: "Baseline prompt, but the bundle is ordered by distillation richness (decisions/questions/actions) instead of recency — high-signal notes first, bare lists last.",
                buildBundle: { items, todayLine, _ in
                    BriefingC2Builder.build(
                        items: valueRanked(items),
                        instructions: BriefingGeneration.digestInstructions,
                        todayLine: todayLine
                    )
                },
                generate: { todayLine, c2 in
                    try await BriefingGeneration.digest(todayLine: todayLine, bundle: c2.bundle)
                },
                responseTokenCap: BriefingGeneration.digestResponseTokenCap
            )
        ]
    }
}

@available(iOS 26.0, macOS 26.0, *)
enum BriefingExperimentRunner {
    /// Runs every variant sequentially (the on-device model rejects concurrent
    /// requests) over the same distillation items.
    static func run(
        items: [BriefingC2Item],
        todayLine: String,
        now: Date = Date(),
        variants: [BriefingDigestVariant] = BriefingExperimentVariants.all(),
        progress: ((String) -> Void)? = nil
    ) async -> [BriefingVariantResult] {
        var results: [BriefingVariantResult] = []
        for variant in variants {
            progress?("Variant \(variant.id) — \(variant.name)")
            var c2 = variant.buildBundle(items, todayLine, now)
            var retryFlags: [String] = []
            let start = Date()
            do {
                var raw: String
                do {
                    raw = try await variant.generate(todayLine, c2)
                } catch {
                    // Heuristic distillations quote raw note lines; when the
                    // guardrails reject the bundle, retry without them so one
                    // edgy note can't zero out a whole variant.
                    let safeItems = items.filter { !$0.heuristic }
                    guard BriefingGeneration.isHeuristicFallbackWorthy(error),
                          safeItems.count < items.count, !safeItems.isEmpty else { throw error }
                    c2 = variant.buildBundle(safeItems, todayLine, now)
                    retryFlags.append(
                        "Guardrail rejected the full bundle; retried without \(items.count - safeItems.count) heuristic-fallback notes."
                    )
                    raw = try await variant.generate(todayLine, c2)
                }
                let repair = BriefingDigestRepair.repair(raw, responseTokenCap: variant.responseTokenCap)
                let flags = retryFlags + BriefingVerifier.verify(
                    digest: repair.text,
                    included: c2.included,
                    c2Bundle: c2.bundle
                )
                results.append(BriefingVariantResult(
                    id: variant.id,
                    name: variant.name,
                    summary: variant.summary,
                    digest: repair.text,
                    bundleNoteCount: c2.included.count,
                    bundlePromptTokens: c2.promptTokens,
                    outputTokens: BriefingTextMetrics.estimatedTokenCount(repair.text),
                    wallMs: Int(Date().timeIntervalSince(start) * 1000),
                    truncated: repair.truncated,
                    verificationFlags: flags,
                    error: nil
                ))
            } catch {
                results.append(BriefingVariantResult(
                    id: variant.id,
                    name: variant.name,
                    summary: variant.summary,
                    digest: "",
                    bundleNoteCount: c2.included.count,
                    bundlePromptTokens: c2.promptTokens,
                    outputTokens: 0,
                    wallMs: Int(Date().timeIntervalSince(start) * 1000),
                    truncated: false,
                    verificationFlags: [],
                    error: BriefingGeneration.errorDescription(error)
                ))
            }
        }
        return results
    }
}

/// Debug seeding support for automated device runs: `devicectl device copy`
/// resets file mtimes, which breaks recency-based selection and variant D's
/// "(edited N days ago)" annotations. The seeder drops a
/// `.seed-mtimes.json` manifest ({relative path: epoch seconds}) next to the
/// seeded notes; this applies it before the experiment run.
enum BriefingSeedMtimes {
    @discardableResult
    static func apply(notesRoot: URL) -> Int {
        let manifest = notesRoot.appendingPathComponent(".seed-mtimes.json")
        guard let data = try? Data(contentsOf: manifest),
              let map = try? JSONDecoder().decode([String: Double].self, from: data) else { return 0 }
        var applied = 0
        for (relativePath, epoch) in map {
            let url = notesRoot.appendingPathComponent(relativePath)
            do {
                try FileManager.default.setAttributes(
                    [.modificationDate: Date(timeIntervalSince1970: epoch)],
                    ofItemAtPath: url.path
                )
                applied += 1
            } catch {
                continue
            }
        }
        return applied
    }
}

/// Everything a later judging pass needs, persisted next to the run stats.
struct BriefingExperimentRunRecord: Codable, Sendable {
    var startedAt: Date
    var noteCount: Int
    var noteTitles: [String]
    /// The baseline-ordered C2 bundle the variants were (re)built from.
    var defaultBundle: String
    var results: [BriefingVariantResult]
}

enum BriefingExperimentReport {
    /// The visible comparison note ("Briefings/Digest Experiments YYYY-MM-DD").
    static func render(results: [BriefingVariantResult], date: Date, noteCount: Int) -> String {
        var lines = [
            "# Digest Experiments \(BriefingFormatting.outputDateFormatter.string(from: date))",
            "",
            "Each variant was fed the same \(noteCount) distilled notes. Compare and pick a winner.",
            ""
        ]
        for result in results {
            lines.append("## \(result.id) — \(result.name)")
            lines.append("")
            lines.append("_\(result.summary)_")
            lines.append("")
            if let error = result.error {
                lines.append("**Failed:** \(error)")
            } else {
                lines.append(result.digest)
            }
            lines.append("")
            var statsParts = [
                BriefingFormatting.milliseconds(result.wallMs),
                "~\(result.outputTokens) tok",
                "\(result.bundleNoteCount) notes in context",
                "flags: \(result.verificationFlags.count)"
            ]
            if result.truncated { statsParts.append("TRUNCATED (trimmed)") }
            lines.append("> \(statsParts.joined(separator: " · "))")
            if !result.verificationFlags.isEmpty {
                lines += result.verificationFlags.map { "> - \($0)" }
            }
            lines.append("")
        }
        return lines.joined(separator: "\n")
    }
}
