//! Compact, dependency-free syntax highlighting for fenced code blocks.
//!
//! This is a PURE layer (no gpui): [`highlight_line`] tokenizes ONE line of
//! code and returns line-local byte ranges tagged with a [`SyntaxClass`]; the
//! element layer maps each class to a theme color. Per-line by design —
//! multi-line strings / block comments are not tracked across lines, which is
//! an acceptable simplification for a notes app (code blocks are short and the
//! common cases — line comments, single-line strings — are covered).

use std::ops::Range;

/// A highlighted token class. The palette lives in the element layer (which
/// owns the theme); this layer stays gpui-free.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyntaxClass {
    Keyword,
    Type,
    Function,
    String,
    Number,
    Comment,
}

/// Normalize a fence language token (as written after ```` ``` ````) to a
/// canonical family key.
fn canon(lang: &str) -> &str {
    match lang {
        "rs" => "rust",
        "py" | "python3" => "python",
        "js" | "jsx" | "mjs" | "cjs" | "node" => "javascript",
        "ts" | "tsx" => "typescript",
        "sh" | "shell" | "zsh" | "console" => "bash",
        "c++" | "cc" | "cxx" | "hpp" | "hxx" => "cpp",
        "h" => "c",
        "yml" => "yaml",
        "golang" => "go",
        "rb" => "ruby",
        "kt" | "kts" => "kotlin",
        other => other,
    }
}

/// Line-comment prefixes for a language family (checked longest-first is not
/// needed — the sets never share a prefix).
fn line_comments(lang: &str) -> &'static [&'static str] {
    match lang {
        "python" | "bash" | "ruby" | "yaml" | "toml" | "r" | "perl" | "makefile" => &["#"],
        "sql" | "lua" | "haskell" => &["--"],
        "clojure" | "scheme" | "lisp" => &[";"],
        _ => &["//"],
    }
}

/// Keyword set for a language family (empty for unknown languages — strings,
/// numbers, comments and Type/Function heuristics still apply).
fn keywords(lang: &str) -> &'static [&'static str] {
    match lang {
        "rust" => &[
            "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum",
            "extern", "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod",
            "move", "mut", "pub", "ref", "return", "self", "Self", "static", "struct", "super",
            "trait", "true", "type", "unsafe", "use", "where", "while",
        ],
        "python" => &[
            "and", "as", "assert", "async", "await", "break", "class", "continue", "def", "del",
            "elif", "else", "except", "False", "finally", "for", "from", "global", "if", "import",
            "in", "is", "lambda", "None", "nonlocal", "not", "or", "pass", "raise", "return",
            "True", "try", "while", "with", "yield",
        ],
        "javascript" | "typescript" => &[
            "as", "async", "await", "break", "case", "catch", "class", "const", "continue",
            "debugger", "default", "delete", "do", "else", "enum", "export", "extends", "false",
            "finally", "for", "function", "if", "implements", "import", "in", "instanceof",
            "interface", "let", "new", "null", "of", "private", "protected", "public", "readonly",
            "return", "super", "switch", "this", "throw", "true", "try", "type", "typeof", "var",
            "void", "while", "with", "yield",
        ],
        "go" => &[
            "break", "case", "chan", "const", "continue", "default", "defer", "else",
            "fallthrough", "false", "for", "func", "go", "goto", "if", "import", "interface",
            "map", "nil", "package", "range", "return", "select", "struct", "switch", "true",
            "type", "var",
        ],
        "c" | "cpp" => &[
            "auto", "bool", "break", "case", "char", "class", "const", "continue", "default",
            "delete", "do", "double", "else", "enum", "extern", "false", "float", "for", "goto",
            "if", "int", "long", "namespace", "new", "nullptr", "private", "protected", "public",
            "register", "return", "short", "signed", "sizeof", "static", "struct", "switch",
            "template", "true", "typedef", "union", "unsigned", "using", "virtual", "void",
            "volatile", "while",
        ],
        "java" | "kotlin" => &[
            "abstract", "boolean", "break", "byte", "case", "catch", "char", "class", "const",
            "continue", "default", "do", "double", "else", "enum", "extends", "false", "final",
            "finally", "float", "for", "fun", "if", "implements", "import", "instanceof", "int",
            "interface", "is", "long", "new", "null", "object", "package", "private", "protected",
            "public", "return", "short", "static", "super", "switch", "this", "throw", "throws",
            "true", "try", "val", "var", "void", "when", "while",
        ],
        "bash" => &[
            "case", "declare", "do", "done", "elif", "else", "esac", "export", "fi", "for",
            "function", "if", "in", "local", "readonly", "return", "then", "while",
        ],
        "json" => &["true", "false", "null"],
        _ => &[],
    }
}

/// Built-in / common type names for a language family — colored as `Type`
/// even when lowercase (`i32`, `str`, `int`, `bool`). Capitalized identifiers
/// are additionally treated as types by heuristic in [`highlight_line`].
fn types(lang: &str) -> &'static [&'static str] {
    match lang {
        "rust" => &[
            "bool", "char", "str", "String", "Vec", "Option", "Result", "Box", "Rc", "Arc",
            "Some", "None", "Ok", "Err", "i8", "i16", "i32", "i64", "i128", "isize", "u8", "u16",
            "u32", "u64", "u128", "usize", "f32", "f64",
        ],
        "python" => &[
            "int", "float", "str", "bool", "list", "dict", "set", "tuple", "bytes", "object",
        ],
        "javascript" | "typescript" => &[
            "string", "number", "boolean", "any", "unknown", "never", "object", "bigint",
            "symbol", "undefined",
        ],
        "go" => &[
            "bool", "string", "int", "int8", "int16", "int32", "int64", "uint", "uint8", "uint16",
            "uint32", "uint64", "uintptr", "byte", "rune", "float32", "float64", "error",
        ],
        "c" | "cpp" => &[
            "char", "double", "float", "int", "long", "short", "signed", "unsigned", "void",
            "bool", "size_t", "int8_t", "int16_t", "int32_t", "int64_t", "uint8_t", "uint16_t",
            "uint32_t", "uint64_t",
        ],
        _ => &[],
    }
}

/// UTF-8 byte length of a leading byte (defensive; code is mostly ASCII).
fn leading_len(b: u8) -> usize {
    match b {
        _ if b < 0x80 => 1,
        _ if b >> 5 == 0b110 => 2,
        _ if b >> 4 == 0b1110 => 3,
        _ if b >> 3 == 0b11110 => 4,
        _ => 1,
    }
}

/// Tokenize one line. Returned ranges are sorted, non-overlapping, and land on
/// char boundaries. Plain identifiers produce no token (they render in the
/// base code color).
pub fn highlight_line(lang: &str, text: &str) -> Vec<(Range<usize>, SyntaxClass)> {
    let lang = canon(lang);
    let comments = line_comments(lang);
    let kw = keywords(lang);
    let ty = types(lang);
    let bytes = text.as_bytes();
    let n = text.len();
    let mut out: Vec<(Range<usize>, SyntaxClass)> = Vec::new();
    let mut i = 0usize;

    while i < n {
        let c = bytes[i];

        // Whitespace: skip (no token).
        if c == b' ' || c == b'\t' {
            i += 1;
            continue;
        }

        // Line comment → rest of line.
        let mut is_comment = false;
        for &p in comments {
            if text[i..].starts_with(p) {
                is_comment = true;
                break;
            }
        }
        if is_comment {
            out.push((i..n, SyntaxClass::Comment));
            break;
        }

        // String / char literal (", ', or ` template).
        if c == b'"' || c == b'\'' || c == b'`' {
            let quote = c;
            let start = i;
            i += 1;
            while i < n {
                let d = bytes[i];
                if d == b'\\' {
                    i = (i + 2).min(n);
                    continue;
                }
                i += 1;
                if d == quote {
                    break;
                }
            }
            out.push((start..i, SyntaxClass::String));
            continue;
        }

        // Number.
        if c.is_ascii_digit() {
            let start = i;
            i += 1;
            while i < n {
                let d = bytes[i];
                if d.is_ascii_alphanumeric() || d == b'.' || d == b'_' {
                    i += 1;
                } else {
                    break;
                }
            }
            out.push((start..i, SyntaxClass::Number));
            continue;
        }

        // Identifier / keyword.
        if c == b'_' || c.is_ascii_alphabetic() {
            let start = i;
            i += 1;
            while i < n {
                let d = bytes[i];
                if d == b'_' || d.is_ascii_alphanumeric() {
                    i += 1;
                } else {
                    break;
                }
            }
            let word = &text[start..i];
            if kw.contains(&word) {
                out.push((start..i, SyntaxClass::Keyword));
            } else if ty.contains(&word) {
                out.push((start..i, SyntaxClass::Type));
            } else {
                // Function call: next non-space byte is '('.
                let mut j = i;
                while j < n && (bytes[j] == b' ' || bytes[j] == b'\t') {
                    j += 1;
                }
                if j < n && bytes[j] == b'(' {
                    out.push((start..i, SyntaxClass::Function));
                } else if word.chars().next().is_some_and(|ch| ch.is_ascii_uppercase()) {
                    // Capitalized identifier → Type (heuristic).
                    out.push((start..i, SyntaxClass::Type));
                }
                // else: plain identifier — no token (base color).
            }
            continue;
        }

        // Punctuation / other: advance one char, no token.
        i += leading_len(c);
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn classes(lang: &str, text: &str) -> Vec<(String, SyntaxClass)> {
        highlight_line(lang, text)
            .into_iter()
            .map(|(r, c)| (text[r].to_string(), c))
            .collect()
    }

    #[test]
    fn rust_keyword_string_number_comment() {
        let got = classes("rust", "let x = 42; // note");
        assert!(got.contains(&("let".into(), SyntaxClass::Keyword)));
        assert!(got.contains(&("42".into(), SyntaxClass::Number)));
        assert!(got.iter().any(|(t, c)| *c == SyntaxClass::Comment && t.contains("// note")));
    }

    #[test]
    fn function_and_type_heuristics() {
        let got = classes("rust", "let v = Vec::with_capacity(4);");
        assert!(got.contains(&("Vec".into(), SyntaxClass::Type)));
        assert!(got.contains(&("with_capacity".into(), SyntaxClass::Function)));
    }

    #[test]
    fn python_hash_comment_and_string() {
        let got = classes("python", "name = \"ok\"  # hi");
        assert!(got.contains(&("\"ok\"".into(), SyntaxClass::String)));
        assert!(got.iter().any(|(t, c)| *c == SyntaxClass::Comment && t.contains("# hi")));
        // `//` is NOT a python comment — nothing spurious.
        assert!(classes("python", "a // b").iter().all(|(_, c)| *c != SyntaxClass::Comment));
    }

    #[test]
    fn ranges_are_sorted_nonoverlapping_and_valid() {
        let text = "fn f() -> &'static str { \"héllo\" }";
        let toks = highlight_line("rust", text);
        let mut prev_end = 0;
        for (r, _) in &toks {
            assert!(r.start >= prev_end, "overlap/unsorted at {r:?}");
            assert!(text.is_char_boundary(r.start) && text.is_char_boundary(r.end));
            prev_end = r.end;
        }
    }

    #[test]
    fn unknown_language_still_finds_strings_numbers() {
        let got = classes("brainfuck", "x = \"s\" + 3");
        assert!(got.contains(&("\"s\"".into(), SyntaxClass::String)));
        assert!(got.contains(&("3".into(), SyntaxClass::Number)));
    }
}
