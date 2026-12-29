//! Lightweight, zero-allocation-bloat multi-language syntax highlighter for the file previewer.
//!
//! Produces per-line [`SyntaxToken`] spans and resolves them to theme-harmonized foreground colors
//! and monospace font faces (`TermRegular`, `TermBold`, `TermItalic`) for both dark and light themes.

use crate::glyphs::FontFace;
use rulo_core::{Rgba, Theme};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyntaxLang {
    Rust,
    TypeScript,
    Python,
    Go,
    Swift,
    CLike,
    Json,
    Toml,
    Yaml,
    Markdown,
    Shell,
    Html,
    Css,
    Sql,
    Diff,
    Shader,
    Plain,
}

impl SyntaxLang {
    pub fn from_path(path: &Path) -> Self {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        match name {
            "Makefile" | "Justfile" | "Dockerfile" | "Brewfile" | "Procfile" | ".zshrc"
            | ".bashrc" | ".zprofile" | ".bash_profile" | ".zshenv" => return Self::Shell,
            "Cargo.lock" => return Self::Toml,
            _ => {}
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .unwrap_or_default();
        match ext.as_str() {
            "rs" => Self::Rust,
            "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "vue" | "svelte" => Self::TypeScript,
            "py" | "pyi" | "rb" => Self::Python,
            "go" => Self::Go,
            "swift" => Self::Swift,
            "c" | "h" | "cc" | "cpp" | "cxx" | "hpp" | "m" | "mm" | "java" | "kt" | "kts"
            | "cs" | "dart" | "scala" | "proto" | "zig" => Self::CLike,
            "json" | "jsonl" | "jsonc" => Self::Json,
            "toml" | "ini" | "cfg" | "conf" => Self::Toml,
            "yaml" | "yml" => Self::Yaml,
            "md" | "markdown" | "mdx" | "rst" => Self::Markdown,
            "sh" | "bash" | "zsh" | "fish" | "env" => Self::Shell,
            "html" | "htm" | "xml" | "svg" | "plist" | "xhtml" => Self::Html,
            "css" | "scss" | "sass" | "less" => Self::Css,
            "sql" => Self::Sql,
            "diff" | "patch" => Self::Diff,
            "wgsl" | "glsl" | "hlsl" | "metal" | "msl" | "vert" | "frag" => Self::Shader,
            _ => Self::Plain,
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Rust => "Rust",
            Self::TypeScript => "JS/TS",
            Self::Python => "Python",
            Self::Go => "Go",
            Self::Swift => "Swift",
            Self::CLike => rulo_core::tr("Code", "Código"),
            Self::Json => "JSON",
            Self::Toml => "TOML",
            Self::Yaml => "YAML",
            Self::Markdown => "Markdown",
            Self::Shell => "Shell",
            Self::Html => rulo_core::tr("Markup", "Marcado"),
            Self::Css => "CSS",
            Self::Sql => "SQL",
            Self::Diff => "Diff",
            Self::Shader => "Shader",
            Self::Plain => rulo_core::tr("Text", "Texto"),
        }
    }

    /// Distinctive badge accent color per language family.
    pub fn accent(self, fallback: Rgba) -> Rgba {
        match self {
            Self::Rust => Rgba::new(0.93, 0.49, 0.31, 1.0),
            Self::TypeScript => Rgba::new(0.38, 0.67, 0.98, 1.0),
            Self::Python => Rgba::new(0.93, 0.77, 0.34, 1.0),
            Self::Go => Rgba::new(0.32, 0.80, 0.88, 1.0),
            Self::Swift => Rgba::new(0.97, 0.45, 0.30, 1.0),
            Self::CLike => Rgba::new(0.56, 0.68, 0.96, 1.0),
            Self::Json => Rgba::new(0.94, 0.73, 0.35, 1.0),
            Self::Toml => Rgba::new(0.84, 0.56, 0.42, 1.0),
            Self::Yaml => Rgba::new(0.88, 0.47, 0.63, 1.0),
            Self::Markdown => Rgba::new(0.68, 0.56, 0.96, 1.0),
            Self::Shell => Rgba::new(0.34, 0.82, 0.58, 1.0),
            Self::Html => Rgba::new(0.94, 0.53, 0.36, 1.0),
            Self::Css => Rgba::new(0.42, 0.68, 0.98, 1.0),
            Self::Sql => Rgba::new(0.38, 0.78, 0.84, 1.0),
            Self::Diff => Rgba::new(0.40, 0.82, 0.55, 1.0),
            Self::Shader => Rgba::new(0.76, 0.54, 0.96, 1.0),
            Self::Plain => fallback,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenKind {
    Plain,
    Keyword,
    Type,
    Function,
    String,
    Number,
    Comment,
    Attribute,
    Property,
    Operator,
    DiffAdd,
    DiffDel,
    DiffHunk,
    Heading,
    InlineCode,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyntaxToken {
    pub text: String,
    pub kind: TokenKind,
}

/// Resolves a token kind to its foreground color and monospace font face, adapting cleanly
/// between dark and light RULO themes.
pub fn token_style(kind: TokenKind, theme: &Theme) -> (Rgba, FontFace) {
    let light = is_light_surface(theme.terminal_bg);
    let color = if light {
        match kind {
            TokenKind::Plain => theme.text_primary,
            TokenKind::Keyword => Rgba::new(0.54, 0.16, 0.68, 1.0),
            TokenKind::Type => Rgba::new(0.08, 0.45, 0.50, 1.0),
            TokenKind::Function => Rgba::new(0.11, 0.36, 0.74, 1.0),
            TokenKind::String => Rgba::new(0.14, 0.50, 0.24, 1.0),
            TokenKind::Number => Rgba::new(0.76, 0.34, 0.08, 1.0),
            TokenKind::Comment => Rgba::new(0.45, 0.48, 0.54, 1.0),
            TokenKind::Attribute => Rgba::new(0.68, 0.40, 0.06, 1.0),
            TokenKind::Property => Rgba::new(0.13, 0.44, 0.62, 1.0),
            TokenKind::Operator => Rgba::new(0.36, 0.40, 0.48, 1.0),
            TokenKind::DiffAdd => Rgba::new(0.10, 0.52, 0.24, 1.0),
            TokenKind::DiffDel => Rgba::new(0.76, 0.16, 0.22, 1.0),
            TokenKind::DiffHunk => Rgba::new(0.46, 0.24, 0.72, 1.0),
            TokenKind::Heading => Rgba::new(0.11, 0.36, 0.74, 1.0),
            TokenKind::InlineCode => Rgba::new(0.70, 0.28, 0.12, 1.0),
        }
    } else {
        match kind {
            TokenKind::Plain => Rgba::new(0.89, 0.90, 0.94, 1.0),
            TokenKind::Keyword => Rgba::new(0.77, 0.58, 0.98, 1.0),
            TokenKind::Type => Rgba::new(0.46, 0.85, 0.78, 1.0),
            TokenKind::Function => Rgba::new(0.48, 0.73, 0.99, 1.0),
            TokenKind::String => Rgba::new(0.62, 0.85, 0.52, 1.0),
            TokenKind::Number => Rgba::new(0.97, 0.68, 0.43, 1.0),
            TokenKind::Comment => Rgba::new(0.48, 0.51, 0.59, 1.0),
            TokenKind::Attribute => Rgba::new(0.95, 0.80, 0.45, 1.0),
            TokenKind::Property => Rgba::new(0.56, 0.81, 0.96, 1.0),
            TokenKind::Operator => Rgba::new(0.66, 0.70, 0.78, 1.0),
            TokenKind::DiffAdd => Rgba::new(0.46, 0.87, 0.56, 1.0),
            TokenKind::DiffDel => Rgba::new(0.97, 0.48, 0.50, 1.0),
            TokenKind::DiffHunk => Rgba::new(0.76, 0.60, 0.98, 1.0),
            TokenKind::Heading => Rgba::new(0.50, 0.76, 1.0, 1.0),
            TokenKind::InlineCode => Rgba::new(0.96, 0.69, 0.48, 1.0),
        }
    };
    let face = match kind {
        TokenKind::Keyword | TokenKind::Heading | TokenKind::DiffHunk => FontFace::TermBold,
        TokenKind::Comment => FontFace::TermItalic,
        _ => FontFace::TermRegular,
    };
    (color, face)
}

pub fn is_light_surface(c: Rgba) -> bool {
    0.299 * c.r + 0.587 * c.g + 0.114 * c.b > 0.55
}

/// Tokenizes a slice of source lines with cross-line block-comment tracking.
pub fn highlight_lines(lang: SyntaxLang, lines: &[&str]) -> Vec<Vec<SyntaxToken>> {
    let mut in_block_comment = false;
    lines
        .iter()
        .map(|line| highlight_line(lang, line, &mut in_block_comment))
        .collect()
}

fn highlight_line(lang: SyntaxLang, line: &str, in_block_comment: &mut bool) -> Vec<SyntaxToken> {
    if line.is_empty() {
        return Vec::new();
    }
    match lang {
        SyntaxLang::Plain => vec![SyntaxToken {
            text: line.to_string(),
            kind: TokenKind::Plain,
        }],
        SyntaxLang::Diff => highlight_diff_line(line),
        SyntaxLang::Markdown => highlight_markdown_line(line),
        SyntaxLang::Toml => highlight_toml_line(line),
        SyntaxLang::Yaml => highlight_yaml_line(line),
        SyntaxLang::Json => highlight_json_line(line),
        SyntaxLang::Html => highlight_html_line(line, in_block_comment),
        SyntaxLang::Shell => highlight_shell_line(line),
        _ => highlight_code_line(lang, line, in_block_comment),
    }
}

fn push_tok(out: &mut Vec<SyntaxToken>, text: &str, kind: TokenKind) {
    if text.is_empty() {
        return;
    }
    if let Some(last) = out.last_mut()
        && last.kind == kind
    {
        last.text.push_str(text);
        return;
    }
    out.push(SyntaxToken {
        text: text.to_string(),
        kind,
    });
}

fn highlight_diff_line(line: &str) -> Vec<SyntaxToken> {
    let kind = if line.starts_with("+++") || line.starts_with("---") || line.starts_with("diff ") {
        TokenKind::Heading
    } else if line.starts_with("@@") {
        TokenKind::DiffHunk
    } else if line.starts_with('+') {
        TokenKind::DiffAdd
    } else if line.starts_with('-') {
        TokenKind::DiffDel
    } else {
        TokenKind::Plain
    };
    vec![SyntaxToken {
        text: line.to_string(),
        kind,
    }]
}

fn highlight_markdown_line(line: &str) -> Vec<SyntaxToken> {
    let trimmed = line.trim_start();
    if trimmed.starts_with('#') {
        return vec![SyntaxToken {
            text: line.to_string(),
            kind: TokenKind::Heading,
        }];
    }
    if trimmed.starts_with("```") {
        return vec![SyntaxToken {
            text: line.to_string(),
            kind: TokenKind::Attribute,
        }];
    }
    if trimmed.starts_with('>') {
        return vec![SyntaxToken {
            text: line.to_string(),
            kind: TokenKind::Comment,
        }];
    }

    let mut out = Vec::new();
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            if let Some(end_rel) = line[i + 1..].find('`') {
                let end = i + 1 + end_rel + 1;
                push_tok(&mut out, &line[i..end], TokenKind::InlineCode);
                i = end;
                continue;
            }
        }
        if line[i..].starts_with("**") {
            if let Some(end_rel) = line[i + 2..].find("**") {
                let end = i + 2 + end_rel + 2;
                push_tok(&mut out, &line[i..end], TokenKind::Keyword);
                i = end;
                continue;
            }
        }
        if bytes[i] == b'[' {
            if let Some(mid_rel) = line[i + 1..].find("](") {
                let mid = i + 1 + mid_rel;
                if let Some(close_rel) = line[mid + 2..].find(')') {
                    let close = mid + 2 + close_rel + 1;
                    push_tok(&mut out, &line[i..mid + 1], TokenKind::Function);
                    push_tok(&mut out, &line[mid + 1..close], TokenKind::String);
                    i = close;
                    continue;
                }
            }
        }
        let ch = line[i..].chars().next().unwrap();
        push_tok(&mut out, &line[i..i + ch.len_utf8()], TokenKind::Plain);
        i += ch.len_utf8();
    }
    out
}

fn highlight_toml_line(line: &str) -> Vec<SyntaxToken> {
    let trimmed = line.trim_start();
    if trimmed.starts_with('#') {
        return vec![SyntaxToken {
            text: line.to_string(),
            kind: TokenKind::Comment,
        }];
    }
    if trimmed.starts_with('[') {
        return vec![SyntaxToken {
            text: line.to_string(),
            kind: TokenKind::Heading,
        }];
    }
    let mut out = Vec::new();
    if let Some(eq) = line.find('=') {
        push_tok(&mut out, &line[..eq], TokenKind::Property);
        push_tok(&mut out, "=", TokenKind::Operator);
        highlight_value_fragment(&line[eq + 1..], true, &mut out);
    } else {
        highlight_value_fragment(line, true, &mut out);
    }
    out
}

fn highlight_yaml_line(line: &str) -> Vec<SyntaxToken> {
    let trimmed = line.trim_start();
    if trimmed.starts_with('#') {
        return vec![SyntaxToken {
            text: line.to_string(),
            kind: TokenKind::Comment,
        }];
    }
    let mut out = Vec::new();
    if let Some(colon) = find_yaml_key_colon(line) {
        push_tok(&mut out, &line[..colon], TokenKind::Property);
        push_tok(&mut out, ":", TokenKind::Operator);
        highlight_value_fragment(&line[colon + 1..], true, &mut out);
    } else {
        highlight_value_fragment(line, true, &mut out);
    }
    out
}

fn find_yaml_key_colon(line: &str) -> Option<usize> {
    let bytes = line.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'"' || b == b'\'' || b == b'#' {
            return None;
        }
        if b == b':' && (i + 1 == bytes.len() || bytes[i + 1] == b' ') {
            return (i > 0).then_some(i);
        }
    }
    None
}

fn highlight_json_line(line: &str) -> Vec<SyntaxToken> {
    let mut out = Vec::new();
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'"' {
            let end = scan_quoted(line, i, b'"');
            let rest = line[end..].trim_start();
            let kind = if rest.starts_with(':') {
                TokenKind::Property
            } else {
                TokenKind::String
            };
            push_tok(&mut out, &line[i..end], kind);
            i = end;
            continue;
        }
        if bytes[i].is_ascii_digit()
            || (bytes[i] == b'-' && i + 1 < bytes.len() && bytes[i + 1].is_ascii_digit())
        {
            let end = scan_number(line, i);
            push_tok(&mut out, &line[i..end], TokenKind::Number);
            i = end;
            continue;
        }
        if bytes[i].is_ascii_alphabetic() {
            let end = scan_ident(line, i);
            let word = &line[i..end];
            let kind = if matches!(word, "true" | "false" | "null") {
                TokenKind::Keyword
            } else {
                TokenKind::Plain
            };
            push_tok(&mut out, word, kind);
            i = end;
            continue;
        }
        let ch = line[i..].chars().next().unwrap();
        let kind = if matches!(ch, '{' | '}' | '[' | ']' | ':' | ',') {
            TokenKind::Operator
        } else {
            TokenKind::Plain
        };
        push_tok(&mut out, &line[i..i + ch.len_utf8()], kind);
        i += ch.len_utf8();
    }
    out
}

fn highlight_value_fragment(s: &str, hash_comments: bool, out: &mut Vec<SyntaxToken>) {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if hash_comments && bytes[i] == b'#' {
            push_tok(out, &s[i..], TokenKind::Comment);
            return;
        }
        if bytes[i] == b'"' || bytes[i] == b'\'' {
            let end = scan_quoted(s, i, bytes[i]);
            push_tok(out, &s[i..end], TokenKind::String);
            i = end;
            continue;
        }
        if bytes[i].is_ascii_digit() {
            let end = scan_number(s, i);
            push_tok(out, &s[i..end], TokenKind::Number);
            i = end;
            continue;
        }
        if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' {
            let end = scan_ident(s, i);
            let w = &s[i..end];
            let kind = if matches!(w, "true" | "false" | "null" | "yes" | "no" | "on" | "off") {
                TokenKind::Keyword
            } else {
                TokenKind::Plain
            };
            push_tok(out, w, kind);
            i = end;
            continue;
        }
        let ch = s[i..].chars().next().unwrap();
        let kind = if matches!(ch, '[' | ']' | '{' | '}' | ',' | '=') {
            TokenKind::Operator
        } else {
            TokenKind::Plain
        };
        push_tok(out, &s[i..i + ch.len_utf8()], kind);
        i += ch.len_utf8();
    }
}

fn highlight_html_line(line: &str, in_block_comment: &mut bool) -> Vec<SyntaxToken> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < line.len() {
        if *in_block_comment {
            if let Some(end_rel) = line[i..].find("-->") {
                let end = i + end_rel + 3;
                push_tok(&mut out, &line[i..end], TokenKind::Comment);
                *in_block_comment = false;
                i = end;
            } else {
                push_tok(&mut out, &line[i..], TokenKind::Comment);
                return out;
            }
            continue;
        }
        if line[i..].starts_with("<!--") {
            *in_block_comment = true;
            push_tok(&mut out, "<!--", TokenKind::Comment);
            i += 4;
            continue;
        }
        if line.as_bytes()[i] == b'<' {
            let close = line[i..].find('>').map(|r| i + r + 1).unwrap_or(line.len());
            highlight_html_tag(&line[i..close], &mut out);
            i = close;
            continue;
        }
        let next_tag = line[i..].find('<').map(|r| i + r).unwrap_or(line.len());
        push_tok(&mut out, &line[i..next_tag], TokenKind::Plain);
        i = next_tag;
    }
    out
}

fn highlight_html_tag(tag: &str, out: &mut Vec<SyntaxToken>) {
    let bytes = tag.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'<' || bytes[i] == b'>' || bytes[i] == b'/' || bytes[i] == b'=' {
            push_tok(out, &tag[i..i + 1], TokenKind::Operator);
            i += 1;
            continue;
        }
        if bytes[i] == b'"' || bytes[i] == b'\'' {
            let end = scan_quoted(tag, i, bytes[i]);
            push_tok(out, &tag[i..end], TokenKind::String);
            i = end;
            continue;
        }
        if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' || bytes[i] == b':' {
            let mut end = i;
            while end < bytes.len()
                && (bytes[end].is_ascii_alphanumeric() || matches!(bytes[end], b'_' | b'-' | b':'))
            {
                end += 1;
            }
            let is_tag_name = i <= 2 && (tag.starts_with('<') || tag.starts_with("</"));
            let kind = if is_tag_name {
                TokenKind::Keyword
            } else {
                TokenKind::Property
            };
            push_tok(out, &tag[i..end], kind);
            i = end;
            continue;
        }
        let ch = tag[i..].chars().next().unwrap();
        push_tok(out, &tag[i..i + ch.len_utf8()], TokenKind::Plain);
        i += ch.len_utf8();
    }
}

fn highlight_shell_line(line: &str) -> Vec<SyntaxToken> {
    let mut out = Vec::new();
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'#' && (i == 0 || bytes[i - 1].is_ascii_whitespace()) {
            push_tok(&mut out, &line[i..], TokenKind::Comment);
            return out;
        }
        if bytes[i] == b'"' || bytes[i] == b'\'' {
            let end = scan_quoted(line, i, bytes[i]);
            push_tok(&mut out, &line[i..end], TokenKind::String);
            i = end;
            continue;
        }
        if bytes[i] == b'$' {
            let mut end = i + 1;
            if end < bytes.len() && bytes[end] == b'{' {
                end = line[end..]
                    .find('}')
                    .map(|r| end + r + 1)
                    .unwrap_or(bytes.len());
            } else {
                while end < bytes.len()
                    && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_')
                {
                    end += 1;
                }
            }
            push_tok(&mut out, &line[i..end], TokenKind::Attribute);
            i = end;
            continue;
        }
        if bytes[i] == b'-'
            && i > 0
            && bytes[i - 1].is_ascii_whitespace()
            && i + 1 < bytes.len()
            && (bytes[i + 1] == b'-' || bytes[i + 1].is_ascii_alphabetic())
        {
            let mut end = i + 1;
            while end < bytes.len() && !bytes[end].is_ascii_whitespace() && bytes[end] != b'=' {
                end += 1;
            }
            push_tok(&mut out, &line[i..end], TokenKind::Property);
            i = end;
            continue;
        }
        if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' {
            let end = scan_ident(line, i);
            let word = &line[i..end];
            let kind = if is_keyword(SyntaxLang::Shell, word) {
                TokenKind::Keyword
            } else {
                TokenKind::Plain
            };
            push_tok(&mut out, word, kind);
            i = end;
            continue;
        }
        let ch = line[i..].chars().next().unwrap();
        let kind = if matches!(ch, '|' | '&' | ';' | '>' | '<' | '=') {
            TokenKind::Operator
        } else {
            TokenKind::Plain
        };
        push_tok(&mut out, &line[i..i + ch.len_utf8()], kind);
        i += ch.len_utf8();
    }
    out
}

fn highlight_code_line(
    lang: SyntaxLang,
    line: &str,
    in_block_comment: &mut bool,
) -> Vec<SyntaxToken> {
    let mut out = Vec::new();
    let bytes = line.as_bytes();
    let mut i = 0;

    // Leading attribute / preprocessor line (`#[...]`, `#![...]`, `#include`, `@decorator`)
    let trimmed = line.trim_start();
    if matches!(lang, SyntaxLang::Rust) && (trimmed.starts_with("#[") || trimmed.starts_with("#!["))
    {
        return vec![SyntaxToken {
            text: line.to_string(),
            kind: TokenKind::Attribute,
        }];
    }
    if matches!(lang, SyntaxLang::CLike | SyntaxLang::Shader) && trimmed.starts_with('#') {
        return vec![SyntaxToken {
            text: line.to_string(),
            kind: TokenKind::Attribute,
        }];
    }

    while i < bytes.len() {
        if *in_block_comment {
            if let Some(end_rel) = line[i..].find("*/") {
                let end = i + end_rel + 2;
                push_tok(&mut out, &line[i..end], TokenKind::Comment);
                *in_block_comment = false;
                i = end;
            } else {
                push_tok(&mut out, &line[i..], TokenKind::Comment);
                return out;
            }
            continue;
        }

        // Line comments
        if (bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/')
            || (lang == SyntaxLang::Python && bytes[i] == b'#')
            || (lang == SyntaxLang::Sql
                && bytes[i] == b'-'
                && i + 1 < bytes.len()
                && bytes[i + 1] == b'-')
        {
            push_tok(&mut out, &line[i..], TokenKind::Comment);
            return out;
        }

        // Block comments (`/* ... */`)
        if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            if let Some(end_rel) = line[i + 2..].find("*/") {
                let end = i + 2 + end_rel + 2;
                push_tok(&mut out, &line[i..end], TokenKind::Comment);
                i = end;
            } else {
                *in_block_comment = true;
                push_tok(&mut out, &line[i..], TokenKind::Comment);
                return out;
            }
            continue;
        }

        // Decorators / attributes (`@derive`, `@vertex`, `@builtin`)
        if bytes[i] == b'@' && i + 1 < bytes.len() && bytes[i + 1].is_ascii_alphabetic() {
            let end = scan_ident(line, i + 1);
            push_tok(&mut out, &line[i..end], TokenKind::Attribute);
            i = end;
            continue;
        }

        // Strings (and Rust lifetimes `'a` vs char literals `'x'`)
        if bytes[i] == b'"' || bytes[i] == b'`' {
            let end = scan_quoted(line, i, bytes[i]);
            push_tok(&mut out, &line[i..end], TokenKind::String);
            i = end;
            continue;
        }
        if bytes[i] == b'\'' {
            if lang == SyntaxLang::Rust {
                // Lifetime `'a`, `'static`, `'_`
                if i + 1 < bytes.len()
                    && (bytes[i + 1].is_ascii_alphabetic() || bytes[i + 1] == b'_')
                    && !(i + 2 < bytes.len() && bytes[i + 2] == b'\'')
                {
                    let end = scan_ident(line, i + 1);
                    push_tok(&mut out, &line[i..end], TokenKind::Attribute);
                    i = end;
                    continue;
                }
            }
            let end = scan_quoted(line, i, b'\'');
            push_tok(&mut out, &line[i..end], TokenKind::String);
            i = end;
            continue;
        }

        // Numbers
        if bytes[i].is_ascii_digit()
            && (i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_'))
        {
            let end = scan_number(line, i);
            push_tok(&mut out, &line[i..end], TokenKind::Number);
            i = end;
            continue;
        }

        // Identifiers, keywords, types, functions, macros, CSS properties
        if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' {
            let end = scan_ident(line, i);
            let word = &line[i..end];
            let next_byte = bytes.get(end).copied();
            let kind = if lang == SyntaxLang::Css && next_byte == Some(b':') {
                TokenKind::Property
            } else if is_keyword(lang, word) {
                TokenKind::Keyword
            } else if is_builtin_type(lang, word) {
                TokenKind::Type
            } else if lang == SyntaxLang::Rust && next_byte == Some(b'!') {
                // Macro invocation like `format!`
                push_tok(&mut out, &line[i..end + 1], TokenKind::Attribute);
                i = end + 1;
                continue;
            } else if next_byte == Some(b'(') {
                TokenKind::Function
            } else if word.chars().next().is_some_and(|c| c.is_ascii_uppercase())
                && word.chars().any(|c| c.is_ascii_lowercase())
            {
                TokenKind::Type
            } else {
                TokenKind::Plain
            };
            push_tok(&mut out, word, kind);
            i = end;
            continue;
        }

        let ch = line[i..].chars().next().unwrap();
        let kind = if matches!(
            ch,
            '+' | '-' | '*' | '/' | '=' | '!' | '<' | '>' | '&' | '|' | ':' | '?' | '%' | '^'
        ) {
            TokenKind::Operator
        } else {
            TokenKind::Plain
        };
        push_tok(&mut out, &line[i..i + ch.len_utf8()], kind);
        i += ch.len_utf8();
    }
    out
}

fn scan_quoted(s: &str, start: usize, quote: u8) -> usize {
    let bytes = s.as_bytes();
    let mut i = start + 1;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            i += 2;
            continue;
        }
        if bytes[i] == quote {
            return i + 1;
        }
        i += 1;
    }
    bytes.len()
}

fn scan_ident(s: &str, start: usize) -> usize {
    let bytes = s.as_bytes();
    let mut i = start;
    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
        i += 1;
    }
    i
}

fn scan_number(s: &str, start: usize) -> usize {
    let bytes = s.as_bytes();
    let mut i = start;
    if bytes[i] == b'-' {
        i += 1;
    }
    while i < bytes.len()
        && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'.')
    {
        i += 1;
    }
    i
}

fn is_keyword(lang: SyntaxLang, word: &str) -> bool {
    match lang {
        SyntaxLang::Rust => matches!(
            word,
            "fn" | "let"
                | "mut"
                | "pub"
                | "struct"
                | "enum"
                | "impl"
                | "trait"
                | "for"
                | "in"
                | "while"
                | "loop"
                | "if"
                | "else"
                | "match"
                | "return"
                | "break"
                | "continue"
                | "use"
                | "mod"
                | "crate"
                | "super"
                | "self"
                | "where"
                | "const"
                | "static"
                | "type"
                | "as"
                | "ref"
                | "move"
                | "async"
                | "await"
                | "unsafe"
                | "extern"
                | "dyn"
                | "true"
                | "false"
        ),
        SyntaxLang::TypeScript => matches!(
            word,
            "function"
                | "const"
                | "let"
                | "var"
                | "return"
                | "if"
                | "else"
                | "for"
                | "while"
                | "switch"
                | "case"
                | "break"
                | "continue"
                | "import"
                | "export"
                | "from"
                | "default"
                | "class"
                | "extends"
                | "implements"
                | "interface"
                | "type"
                | "enum"
                | "new"
                | "async"
                | "await"
                | "try"
                | "catch"
                | "finally"
                | "throw"
                | "typeof"
                | "keyof"
                | "readonly"
                | "as"
                | "in"
                | "of"
                | "true"
                | "false"
                | "null"
                | "undefined"
                | "this"
        ),
        SyntaxLang::Python => matches!(
            word,
            "def"
                | "class"
                | "return"
                | "if"
                | "elif"
                | "else"
                | "for"
                | "in"
                | "while"
                | "import"
                | "from"
                | "as"
                | "with"
                | "try"
                | "except"
                | "finally"
                | "raise"
                | "pass"
                | "break"
                | "continue"
                | "lambda"
                | "yield"
                | "async"
                | "await"
                | "and"
                | "or"
                | "not"
                | "is"
                | "True"
                | "False"
                | "None"
                | "self"
        ),
        SyntaxLang::Go => matches!(
            word,
            "func"
                | "package"
                | "import"
                | "var"
                | "const"
                | "type"
                | "struct"
                | "interface"
                | "return"
                | "if"
                | "else"
                | "for"
                | "range"
                | "switch"
                | "case"
                | "default"
                | "defer"
                | "go"
                | "chan"
                | "select"
                | "map"
                | "true"
                | "false"
                | "nil"
        ),
        SyntaxLang::Swift => matches!(
            word,
            "func"
                | "let"
                | "var"
                | "struct"
                | "class"
                | "enum"
                | "protocol"
                | "extension"
                | "import"
                | "return"
                | "if"
                | "else"
                | "guard"
                | "switch"
                | "case"
                | "for"
                | "in"
                | "while"
                | "public"
                | "private"
                | "internal"
                | "async"
                | "await"
                | "throws"
                | "try"
                | "true"
                | "false"
                | "nil"
                | "self"
        ),
        SyntaxLang::CLike => matches!(
            word,
            "if" | "else"
                | "for"
                | "while"
                | "do"
                | "switch"
                | "case"
                | "default"
                | "return"
                | "break"
                | "continue"
                | "struct"
                | "class"
                | "enum"
                | "union"
                | "typedef"
                | "const"
                | "static"
                | "inline"
                | "extern"
                | "public"
                | "private"
                | "protected"
                | "virtual"
                | "override"
                | "namespace"
                | "using"
                | "template"
                | "typename"
                | "new"
                | "delete"
                | "sizeof"
                | "true"
                | "false"
                | "nullptr"
                | "NULL"
                | "void"
                | "auto"
                | "final"
                | "import"
                | "package"
        ),
        SyntaxLang::Shell => matches!(
            word,
            "if" | "then"
                | "else"
                | "elif"
                | "fi"
                | "for"
                | "in"
                | "do"
                | "done"
                | "while"
                | "case"
                | "esac"
                | "function"
                | "export"
                | "local"
                | "return"
                | "exit"
                | "set"
                | "echo"
                | "printf"
                | "true"
                | "false"
        ),
        SyntaxLang::Sql => {
            let up = word.to_ascii_uppercase();
            matches!(
                up.as_str(),
                "SELECT"
                    | "FROM"
                    | "WHERE"
                    | "JOIN"
                    | "LEFT"
                    | "RIGHT"
                    | "INNER"
                    | "OUTER"
                    | "ON"
                    | "GROUP"
                    | "BY"
                    | "ORDER"
                    | "LIMIT"
                    | "OFFSET"
                    | "INSERT"
                    | "INTO"
                    | "VALUES"
                    | "UPDATE"
                    | "SET"
                    | "DELETE"
                    | "CREATE"
                    | "TABLE"
                    | "ALTER"
                    | "DROP"
                    | "INDEX"
                    | "AS"
                    | "AND"
                    | "OR"
                    | "NOT"
                    | "NULL"
                    | "IS"
                    | "IN"
                    | "DISTINCT"
                    | "UNION"
                    | "HAVING"
                    | "PRIMARY"
                    | "KEY"
                    | "FOREIGN"
                    | "REFERENCES"
            )
        }
        SyntaxLang::Shader => matches!(
            word,
            "fn" | "var"
                | "let"
                | "const"
                | "struct"
                | "return"
                | "if"
                | "else"
                | "for"
                | "while"
                | "discard"
                | "uniform"
                | "storage"
                | "read"
                | "true"
                | "false"
        ),
        _ => false,
    }
}

fn is_builtin_type(lang: SyntaxLang, word: &str) -> bool {
    match lang {
        SyntaxLang::Rust => matches!(
            word,
            "bool"
                | "char"
                | "str"
                | "u8"
                | "u16"
                | "u32"
                | "u64"
                | "u128"
                | "usize"
                | "i8"
                | "i16"
                | "i32"
                | "i64"
                | "i128"
                | "isize"
                | "f32"
                | "f64"
                | "Self"
                | "String"
                | "Vec"
                | "Option"
                | "Result"
                | "Box"
                | "Arc"
                | "Path"
                | "PathBuf"
        ),
        SyntaxLang::TypeScript => matches!(
            word,
            "string"
                | "number"
                | "boolean"
                | "void"
                | "any"
                | "unknown"
                | "never"
                | "object"
                | "Promise"
                | "Array"
                | "Record"
                | "Map"
                | "Set"
        ),
        SyntaxLang::Go => matches!(
            word,
            "string"
                | "bool"
                | "int"
                | "int32"
                | "int64"
                | "uint"
                | "uint32"
                | "uint64"
                | "byte"
                | "rune"
                | "float32"
                | "float64"
                | "error"
                | "any"
        ),
        SyntaxLang::Shader => matches!(
            word,
            "f32"
                | "i32"
                | "u32"
                | "bool"
                | "vec2"
                | "vec3"
                | "vec4"
                | "mat4x4"
                | "texture_2d"
                | "sampler"
                | "array"
        ),
        SyntaxLang::CLike => matches!(
            word,
            "int"
                | "long"
                | "short"
                | "char"
                | "float"
                | "double"
                | "bool"
                | "size_t"
                | "uint8_t"
                | "uint16_t"
                | "uint32_t"
                | "uint64_t"
                | "int32_t"
                | "int64_t"
        ),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlights_rust_keywords_types_strings_and_comments() {
        let lines = &[
            "pub fn demo(x: usize) -> String { // hi",
            "    \"ok\".into()",
            "}",
        ];
        let toks = highlight_lines(SyntaxLang::Rust, lines);
        assert!(
            toks[0]
                .iter()
                .any(|t| t.text == "pub" && t.kind == TokenKind::Keyword)
        );
        assert!(
            toks[0]
                .iter()
                .any(|t| t.text == "demo" && t.kind == TokenKind::Function)
        );
        assert!(
            toks[0]
                .iter()
                .any(|t| t.text == "usize" && t.kind == TokenKind::Type)
        );
        assert!(
            toks[0]
                .iter()
                .any(|t| t.text == "// hi" && t.kind == TokenKind::Comment)
        );
        assert!(
            toks[1]
                .iter()
                .any(|t| t.text == "\"ok\"" && t.kind == TokenKind::String)
        );
    }

    #[test]
    fn highlights_json_keys_vs_string_values() {
        let toks = highlight_lines(SyntaxLang::Json, &["  \"name\": \"RULO\", \"port\": 8080"]);
        assert!(
            toks[0]
                .iter()
                .any(|t| t.text == "\"name\"" && t.kind == TokenKind::Property)
        );
        assert!(
            toks[0]
                .iter()
                .any(|t| t.text == "\"RULO\"" && t.kind == TokenKind::String)
        );
        assert!(
            toks[0]
                .iter()
                .any(|t| t.text == "8080" && t.kind == TokenKind::Number)
        );
    }

    #[test]
    fn tracks_multiline_block_comments() {
        let toks = highlight_lines(
            SyntaxLang::Rust,
            &["/* start", "still comment", "end */ let x = 1;"],
        );
        assert!(toks[0].iter().all(|t| t.kind == TokenKind::Comment));
        assert!(toks[1].iter().all(|t| t.kind == TokenKind::Comment));
        assert!(
            toks[2]
                .iter()
                .any(|t| t.text == "let" && t.kind == TokenKind::Keyword)
        );
    }
}
