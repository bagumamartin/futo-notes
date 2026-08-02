// Generates the native shells' title-validation constants from the
// @futo-notes/editor title-rule manifest (packages/editor/src/filename.ts —
// the single source of truth for MAX_TITLE_LENGTH and the visible
// forbidden-title characters).
//
//   pnpm exec tsx scripts/gen-title-spec.ts --write   (just title-spec)
//   pnpm exec tsx scripts/gen-title-spec.ts --check   (just title-spec-check)
//
// Targets:
//   apps/ios/Sources/Editor/GeneratedContracts/TitleSpec.swift    (consumed by NoteEditorView.swift)
//   apps/android/app/src/main/java/com/futo/notes/ui/TitleSpec.kt (consumed by NoteEditorScreen.kt)
//
// What is generated: the visible forbidden characters and MAX_TITLE_LENGTH —
// the two pieces of data shared by every implementation. Control-character
// handling remains platform-specific in these templates to preserve shipped
// behavior: Kotlin matches the TS C0 + DEL fast path, while Swift matches
// Rust's wider Unicode control-character rule.

import { emitGeneratedSpecs, swiftString } from './generatedSpecs';
import {
  FORBIDDEN_TITLE_CHARS_VISIBLE,
  MAX_TITLE_LENGTH,
} from '../packages/editor/src/filename.ts';

function kotlinEscape(s: string): string {
  return s.replace(/\\/g, '\\\\').replace(/"/g, '\\"').replace(/\$/g, '\\$');
}

// The visible forbidden chars need TWO escaping passes for the generated
// Kotlin regex literal: first, double the literal backslash so the
// character class matches it (regex semantics); then Kotlin-escape the
// result (backslash + quote) so it round-trips through a Kotlin string
// literal unchanged.
function kotlinRegexVisibleChars(visible: string): string {
  return kotlinEscape(visible.replace(/\\/g, '\\\\'));
}

function renderSwiftFile(): string {
  return [
    '// GENERATED FILE — DO NOT EDIT.',
    '// Source of truth: packages/editor/src/filename.ts (@futo-notes/editor).',
    '// Regenerate: `just title-spec`. `just title-spec-check` (part of',
    '// `just check`) fails when this file drifts from the manifest.',
    '',
    'import Foundation',
    '',
    '/// Characters forbidden in a note title: `< > : " / \\ | ? *` plus Unicode',
    '/// control characters, matching the canonical Rust rule. Used only for live',
    '/// input filtering; authoritative validation + messages come from Rust FFI.',
    '///',
    '/// This is deliberately wider than the TS/Android live filter because Unicode',
    '/// `.controlCharacters` also covers the C1 range (0x80–0x9F).',
    'enum TitleSpec {',
    `    static let forbiddenScalars: CharacterSet =`,
    `        CharacterSet(charactersIn: ${swiftString(FORBIDDEN_TITLE_CHARS_VISIBLE)}).union(.controlCharacters)`,
    '',
    '    /// Max title length (chars) — matches the shared `MAX_TITLE_LENGTH`.',
    `    static let maxLength = ${MAX_TITLE_LENGTH}`,
    '}',
    '',
  ].join('\n');
}

function renderKotlinFile(): string {
  return [
    '// GENERATED FILE — DO NOT EDIT.',
    '// Source of truth: packages/editor/src/filename.ts (@futo-notes/editor).',
    '// Regenerate: `just title-spec`. `just title-spec-check` (part of',
    '// `just check`) fails when this file drifts from the manifest.',
    '',
    'package com.futo.notes.ui',
    '',
    '/**',
    ' * Characters stripped by the Android live title filter: `< > : " / \\ | ? *`,',
    ' * C0 control characters, and DEL, matching the shared TS fast path. The',
    ' * canonical Rust FFI validator supplies authoritative validation + messages.',
    ' */',
    'object TitleSpec {',
    `    val forbiddenChars = Regex("[${kotlinRegexVisibleChars(FORBIDDEN_TITLE_CHARS_VISIBLE)}\\\\x00-\\\\x1F\\\\x7F]")`,
    '',
    '    /** Max title length (chars) — matches the shared `MAX_TITLE_LENGTH`. */',
    `    const val maxLength = ${MAX_TITLE_LENGTH}`,
    '}',
    '',
  ].join('\n');
}

const TARGETS: Array<{ rel: string; render: () => string }> = [
  {
    rel: 'apps/ios/Sources/Editor/GeneratedContracts/TitleSpec.swift',
    render: renderSwiftFile,
  },
  {
    rel: 'apps/android/app/src/main/java/com/futo/notes/ui/TitleSpec.kt',
    render: renderKotlinFile,
  },
];

emitGeneratedSpecs(TARGETS, 'packages/editor/src/filename.ts', 'title-spec');
