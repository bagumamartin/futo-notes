import XCTest
@testable import FutoNotesNative

@available(iOS 26.0, *)
final class BriefingExperimentsTests: XCTestCase {
    func testStructuredDigestInstructionsCarryQualityRules() {
        let instructions = BriefingGeneration.structuredDigestInstructions
        XCTAssertTrue(instructions.contains("never generic advice"))
        XCTAssertTrue(instructions.contains("more than two points from the same note"))
        XCTAssertTrue(instructions.contains("exactly match one of the note titles"))
        XCTAssertTrue(instructions.contains("open questions or blockers"))
    }

    func testCleanedSourceTitleStripsEchoedHeadingMarkers() {
        XCTAssertEqual(BriefingGeneration.cleanedSourceTitle("### android bugs"), "android bugs")
        XCTAssertEqual(BriefingGeneration.cleanedSourceTitle("  Mason takehome "), "Mason takehome")

        let markdown = BriefingGeneration.renderFlexibleDigest([
            ("Today", [("Fix the sync message", "### android bugs")])
        ])
        XCTAssertTrue(markdown.contains("- Fix the sync message [[android bugs]]"))
    }

    func testDatedBlockTextAnnotatesHeaderOnly() {
        let item = item(title: "Mason takehome", daysAgo: 3, actions: ["Prep demo"])
        let block = BriefingExperimentVariants.datedBlockText(
            for: item,
            now: Date(timeIntervalSince1970: 2_000_000_000)
        )

        XCTAssertTrue(block.hasPrefix("### Mason takehome (edited 3 days ago)"))
        // Annotation must not leak into the body lines.
        XCTAssertEqual(block.components(separatedBy: "edited 3 days ago").count, 2)
        XCTAssertTrue(block.contains("Prep demo"))
    }

    func testValueRankedPutsRichNotesFirstAndKeepsOrderWithinTies() {
        let groceries = item(title: "Groceries", daysAgo: 0)
        let meeting = item(title: "Mason takehome", daysAgo: 5, actions: ["Prep"], decisions: ["Use Tauri"])
        let packList = item(title: "Pack list", daysAgo: 1)

        let ranked = BriefingExperimentVariants.valueRanked([groceries, meeting, packList])

        XCTAssertEqual(ranked.map { $0.note.title }, ["Mason takehome", "Groceries", "Pack list"])
    }

    func testRenderGuidedDigestEmitsSectionsAndWikilinks() {
        let markdown = BriefingGeneration.renderGuidedDigest(
            topPriorities: [("Ship the takehome demo", "Mason takehome")],
            openQuestions: [],
            nextActions: [("Fix sync complete message", "android bugs"), ("Review plan", "")]
        )

        XCTAssertTrue(markdown.contains("## Top priorities"))
        XCTAssertTrue(markdown.contains("- Ship the takehome demo [[Mason takehome]]"))
        XCTAssertTrue(markdown.contains("## Open questions"))
        XCTAssertTrue(markdown.contains("- No open questions in the notes."))
        XCTAssertTrue(markdown.contains("- Fix sync complete message [[android bugs]]"))
        // An empty source title renders without a dangling wikilink.
        XCTAssertTrue(markdown.contains("- Review plan\n") || markdown.hasSuffix("- Review plan"))
        XCTAssertFalse(markdown.contains("[[]]"))
    }

    func testReportRendersEveryVariantWithStatsAndErrors() {
        let ok = BriefingVariantResult(
            id: "A", name: "baseline", summary: "Production prompt.",
            digest: "## Top priorities\n- Do the thing [[Note]]",
            bundleNoteCount: 5, bundlePromptTokens: 900, outputTokens: 120,
            wallMs: 7_000, truncated: true,
            verificationFlags: ["some flag"], error: nil
        )
        let failed = BriefingVariantResult(
            id: "C", name: "guided", summary: "Structured.",
            digest: "", bundleNoteCount: 5, bundlePromptTokens: 900,
            outputTokens: 0, wallMs: 100, truncated: false,
            verificationFlags: [], error: "guardrailViolation: nope"
        )

        let report = BriefingExperimentReport.render(
            results: [ok, failed],
            date: Date(timeIntervalSince1970: 1_780_000_000),
            noteCount: 5
        )

        XCTAssertTrue(report.contains("## A — baseline"))
        XCTAssertTrue(report.contains("- Do the thing [[Note]]"))
        XCTAssertTrue(report.contains("TRUNCATED"))
        XCTAssertTrue(report.contains("> - some flag"))
        XCTAssertTrue(report.contains("## C — guided"))
        XCTAssertTrue(report.contains("**Failed:** guardrailViolation: nope"))
    }

    func testAllVariantsHaveUniqueIdsAndBuildBundlesFromSameItems() {
        let variants = BriefingExperimentVariants.all()
        XCTAssertEqual(variants.count, 6)
        XCTAssertEqual(Set(variants.map { $0.id }).count, 6)

        let items = [
            item(title: "Mason takehome", daysAgo: 1, actions: ["Prep"], decisions: ["Use Tauri"]),
            item(title: "Groceries", daysAgo: 0)
        ]
        for variant in variants {
            let c2 = variant.buildBundle(items, "Today is 2026-06-11.", Date())
            XCTAssertEqual(c2.included.count, 2, "variant \(variant.id) dropped items it had budget for")
            XCTAssertTrue(c2.bundle.contains("Mason takehome"), "variant \(variant.id) bundle missing note")
        }
    }

    func testComposedDigestInstructionsKeepsContractLastAndClipsLongStyles() {
        // Empty/whitespace → unchanged default.
        XCTAssertEqual(
            BriefingGeneration.composedDigestInstructions(custom: nil),
            BriefingGeneration.digestInstructions
        )
        XCTAssertEqual(
            BriefingGeneration.composedDigestInstructions(custom: "  \n "),
            BriefingGeneration.digestInstructions
        )

        let style = "Brief me like a dungeon master's session prep: open plot threads, what to prep next."
        let composed = BriefingGeneration.composedDigestInstructions(custom: style)
        XCTAssertTrue(composed.contains(style))
        // The grounding contract must be present and come AFTER the user
        // style — trailing instructions dominate at this model size.
        let contract = "Rules that always apply"
        XCTAssertTrue(composed.contains(contract))
        XCTAssertTrue(composed.contains("double square brackets"))
        let styleIndex = composed.range(of: style)!.lowerBound
        let contractIndex = composed.range(of: contract)!.lowerBound
        XCTAssertLessThan(styleIndex, contractIndex)

        // Over-long styles are clipped to the budget cap.
        let long = String(repeating: "x", count: 5_000)
        let clipped = BriefingGeneration.composedDigestInstructions(custom: long)
        XCTAssertFalse(clipped.contains(long))
        XCTAssertTrue(clipped.contains(String(repeating: "x", count: BriefingGeneration.briefingStyleMaxLength)))
    }

    func testCustomStyleVariantUsesComposedInstructionsForBundleBudget() {
        let style = "Academic weekly review, formal tone."
        let variant = BriefingExperimentVariants.customStyle(id: "P1", style: style)
        let items = [item(title: "Mason takehome", daysAgo: 1, actions: ["Prep"])]
        let c2 = variant.buildBundle(items, "Today is 2026-06-11.", Date())

        XCTAssertEqual(variant.id, "P1")
        XCTAssertTrue(variant.summary.contains("Academic weekly review"))
        XCTAssertEqual(c2.included.count, 1)
        // Budget must be estimated against the COMPOSED instructions (longer
        // than the default), so promptTokens reflects the style overhead.
        let defaultC2 = BriefingC2Builder.build(
            items: items,
            instructions: BriefingGeneration.digestInstructions,
            todayLine: "Today is 2026-06-11."
        )
        XCTAssertGreaterThan(c2.promptTokens, defaultC2.promptTokens)
    }

    func testRenderFlexibleDigestEmitsModelChosenSections() {
        let markdown = BriefingGeneration.renderFlexibleDigest([
            ("Most important today", [("Ship the takehome demo", "Mason takehome")]),
            ("Don't forget", [("Reply about the boys trip", "Boys trip pack list"), ("No source", "")])
        ])

        XCTAssertTrue(markdown.contains("## Most important today"))
        XCTAssertTrue(markdown.contains("- Ship the takehome demo [[Mason takehome]]"))
        XCTAssertTrue(markdown.contains("## Don't forget"))
        XCTAssertTrue(markdown.contains("- No source"))
        XCTAssertFalse(markdown.contains("[[]]"))
    }

    func testRealPromptSetHasControlPlusFiveStrategiesWithUniqueIds() {
        let style = "Make a suggestion for the most important thing for me to accomplish today."
        let variants = BriefingExperimentVariants.realPromptSet(style: style)

        XCTAssertEqual(variants.map { $0.id }, ["A", "R1", "R2", "R3", "R4", "R5"])
        XCTAssertEqual(Set(variants.map { $0.id }).count, 6)

        let items = [item(title: "Mason takehome", daysAgo: 1, actions: ["Prep"])]
        for variant in variants {
            let c2 = variant.buildBundle(items, "Today is 2026-06-11.", Date())
            XCTAssertEqual(c2.included.count, 1, "variant \(variant.id) dropped items")
        }
        XCTAssertTrue(variants[4].summary.contains("contentTagging"))
        XCTAssertTrue(variants[5].summary.contains("permissive"))
    }

    private func item(
        title: String,
        daysAgo: Int,
        actions: [String] = [],
        decisions: [String] = []
    ) -> BriefingC2Item {
        BriefingC2Item(
            note: BriefingSelectedNote(
                id: title,
                title: title,
                modified: Date(timeIntervalSince1970: 2_000_000_000 - Double(daysAgo) * 86_400),
                content: "body"
            ),
            distillation: BriefingDistillation(
                note_type: decisions.isEmpty && actions.isEmpty ? "task-list" : "meeting",
                one_line_summary: "\(title) summary.",
                people: [],
                organizations: [],
                dates_mentioned: [],
                action_items: actions,
                decisions: decisions,
                open_questions: []
            )
        )
    }
}
