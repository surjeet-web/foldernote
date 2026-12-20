//! Fast read-only file Quick View builder for the Finder hover speech-bubble tooltip.
//!
//! Supports:
//! - Images (PNG, JPG, JPEG, GIF, WebP, HEIC, HEIF, TIFF, BMP, ICO) via native `NSImage`
//! - PDF (`.pdf` — native PDFKit Page 1 thumbnail + page count + text snippet)
//! - SVG (native `NSImage` thumbnail + compact source preview)
//! - Markdown (`.md`, `.markdown`, `.mdx`)
//! - HTML (`.html`, `.htm` — extracted `<title>` + readable snippet + source)
//! - Plain text / logs / CSV / config
//! - `.zip` archives (`.zip`, `.ipa`, `.apk`, `.jar`, `.whl`, `.epub` — read-only listing via `zipinfo`)
//!
//! Note: programming/source code files (`.js`, `.jsx`, `.ts`, `.tsx`, `.rs`, `.py`, etc.)
//! are intentionally NOT auto-previewed as raw code — they work like folders and show
//! only the user's own FolderNote tooltip when a Quick Note is added to them.

use super::{format_bytes, format_family_lines};
use fn_core::scan_version_family;
use fn_hover::PeekCardPayload;
use std::fs::{self, File};
use std::io::Read;
use std::path::Path;
use std::process::Command;

const MAX_READ_BYTES: usize = 65_536;
const MAX_PREVIEW_CHARS: usize = 3_600;
const MAX_PREVIEW_LINES: usize = 120;
const MAX_ZIP_LISTED: usize = 70;

fn code_language(ext: &str, name_lower: &str) -> Option<&'static str> {
    if matches!(name_lower, "makefile" | "gnumakefile") {
        return Some("Makefile");
    }
    if name_lower == "dockerfile" || name_lower.starts_with("dockerfile.") {
        return Some("Dockerfile");
    }
    if name_lower == "cargo.lock" || name_lower == "podfile" || name_lower == "gemfile" {
        return Some("Config");
    }
    if name_lower == ".env" || name_lower.starts_with(".env.") {
        return Some("Env");
    }
    if matches!(
        name_lower,
        ".gitignore" | ".gitattributes" | ".editorconfig" | ".prettierrc" | ".eslintrc"
    ) {
        return Some("Config");
    }
    match ext {
        "rs" => Some("Rust"),
        "swift" => Some("Swift"),
        "ts" => Some("TypeScript"),
        "tsx" => Some("TSX"),
        "js" | "mjs" | "cjs" => Some("JavaScript"),
        "jsx" => Some("JSX"),
        "py" | "pyi" => Some("Python"),
        "go" => Some("Go"),
        "java" => Some("Java"),
        "kt" | "kts" => Some("Kotlin"),
        "c" => Some("C"),
        "h" => Some("C Header"),
        "cc" | "cpp" | "cxx" | "hpp" => Some("C++"),
        "m" | "mm" => Some("Objective-C"),
        "cs" => Some("C#"),
        "rb" => Some("Ruby"),
        "php" => Some("PHP"),
        "sql" => Some("SQL"),
        "sh" | "zsh" | "bash" | "fish" => Some("Shell"),
        "json" | "jsonc" => Some("JSON"),
        "toml" => Some("TOML"),
        "yaml" | "yml" => Some("YAML"),
        "xml" | "plist" => Some("XML"),
        "css" => Some("CSS"),
        "scss" | "sass" | "less" => Some("Style"),
        "vue" => Some("Vue"),
        "svelte" => Some("Svelte"),
        "astro" => Some("Astro"),
        "dart" => Some("Dart"),
        "lua" => Some("Lua"),
        "r" => Some("R"),
        "zig" => Some("Zig"),
        "nim" => Some("Nim"),
        "ex" | "exs" => Some("Elixir"),
        "erl" => Some("Erlang"),
        "hs" => Some("Haskell"),
        "clj" | "cljs" => Some("Clojure"),
        "scala" => Some("Scala"),
        "gradle" => Some("Gradle"),
        "prisma" => Some("Prisma"),
        "graphql" | "gql" => Some("GraphQL"),
        "proto" => Some("Protobuf"),
        "tf" | "hcl" => Some("Terraform"),
        "bat" | "ps1" => Some("Script"),
        "ftl" => Some("Fluent"),
        "sol" => Some("Solidity"),
        "asm" | "s" => Some("Assembly"),
        _ => None,
    }
}

fn is_image_ext(ext: &str) -> bool {
    matches!(
        ext,
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "heic" | "heif" | "tiff" | "tif" | "bmp" | "ico"
    )
}

fn is_text_ext(ext: &str, name_lower: &str) -> bool {
    matches!(
        ext,
        "txt" | "log" | "csv" | "tsv" | "ini" | "cfg" | "conf" | "rtf"
    ) || matches!(
        name_lower,
        "readme" | "license" | "changelog" | "todo" | "notes" | "notice"
    )
}

fn is_zip_ext(ext: &str) -> bool {
    matches!(ext, "zip" | "ipa" | "apk" | "jar" | "whl" | "epub" | "cbz")
}

fn read_text_preview(path: &Path) -> Option<(String, usize, bool)> {
    let mut file = File::open(path).ok()?;
    let mut buf = vec![0u8; MAX_READ_BYTES];
    let n = file.read(&mut buf).ok()?;
    buf.truncate(n);
    // Reject obvious binary files (NUL bytes inside first chunk).
    if buf.contains(&0u8) {
        return None;
    }
    let text = String::from_utf8_lossy(&buf).into_owned();
    let total_lines = text.lines().count();
    let mut truncated = n == MAX_READ_BYTES;
    let mut out_lines = Vec::new();
    let mut chars_used = 0usize;
    for (i, line) in text.lines().enumerate() {
        if i >= MAX_PREVIEW_LINES || chars_used >= MAX_PREVIEW_CHARS {
            truncated = true;
            break;
        }
        let clipped_line = if line.chars().count() > 160 {
            let s: String = line.chars().take(160).collect();
            format!("{s}…")
        } else {
            line.to_string()
        };
        chars_used += clipped_line.len() + 1;
        out_lines.push(clipped_line);
    }
    let mut joined = out_lines.join("\n");
    if truncated {
        joined.push_str("\n… (truncated)");
    }
    Some((joined, total_lines, truncated))
}

fn mask_env_secrets(text: &str) -> String {
    text.lines()
        .map(|line| {
            let t = line.trim_start();
            if t.is_empty() || t.starts_with('#') {
                return line.to_string();
            }
            if let Some((k, v)) = line.split_once('=') {
                if !v.trim().is_empty() {
                    return format!("{k}=••••••");
                }
            }
            line.to_string()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn starts_with_ignore_ascii_case(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.len() >= needle.len() && haystack[..needle.len()].eq_ignore_ascii_case(needle)
}

fn find_bytes_ignore_ascii_case(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    (0..=haystack.len() - needle.len())
        .find(|&i| haystack[i..i + needle.len()].eq_ignore_ascii_case(needle))
}

fn extract_html_title(html: &str) -> Option<String> {
    let bytes = html.as_bytes();
    let start = find_bytes_ignore_ascii_case(bytes, b"<title")?;
    let gt_rel = bytes[start..].iter().position(|&b| b == b'>')?;
    let gt = start + gt_rel + 1;
    let end_rel = find_bytes_ignore_ascii_case(&bytes[gt..], b"</title>")?;
    let end = gt + end_rel;
    let title = String::from_utf8_lossy(&bytes[gt..end])
        .trim()
        .replace('\n', " ");
    (!title.is_empty()).then_some(title)
}

/// Byte-safe HTML tag/script/style stripper — never slices `str` on non-char
/// boundaries even when `<script>`, `<style>`, or comments contain multi-byte UTF-8.
fn strip_html_tags(html: &str) -> String {
    let bytes = html.as_bytes();
    let mut out = String::with_capacity(html.len().min(2000));
    let mut in_tag = false;
    let mut in_skip = false;
    let mut i = 0;
    while i < bytes.len() && out.len() < 900 {
        let rest = &bytes[i..];
        if starts_with_ignore_ascii_case(rest, b"<script")
            || starts_with_ignore_ascii_case(rest, b"<style")
            || starts_with_ignore_ascii_case(rest, b"<!--")
        {
            in_skip = true;
            in_tag = true;
            i += 1;
            continue;
        }
        if in_skip {
            if starts_with_ignore_ascii_case(rest, b"</script")
                || starts_with_ignore_ascii_case(rest, b"</style")
                || rest.starts_with(b"-->")
            {
                in_skip = false;
                in_tag = !rest.starts_with(b"-->");
                i += if rest.starts_with(b"-->") { 3 } else { 1 };
                continue;
            }
            i += 1;
            continue;
        }
        if bytes[i] == b'<' {
            in_tag = true;
            i += 1;
            continue;
        }
        if bytes[i] == b'>' {
            in_tag = false;
            if !out.ends_with(' ') && !out.is_empty() {
                out.push(' ');
            }
            i += 1;
            continue;
        }
        if !in_tag {
            if html.is_char_boundary(i) {
                if let Some(c) = html[i..].chars().next() {
                    out.push(c);
                    i += c.len_utf8();
                    continue;
                }
            }
        }
        i += 1;
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn list_zip_entries(path: &Path) -> Option<(Vec<String>, usize)> {
    let out = Command::new("/usr/bin/zipinfo")
        .arg("-1")
        .arg(path)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let all: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("__MACOSX/"))
        .collect();
    let total = all.len();
    let shown: Vec<String> = all
        .into_iter()
        .take(MAX_ZIP_LISTED)
        .map(|line| {
            if line.ends_with('/') {
                format!("📁 {line}")
            } else {
                format!("  {line}")
            }
        })
        .collect();
    Some((shown, total))
}

/// Builds an instant read-only `PeekCardPayload` for supported file types.
/// Returns `None` for unsupported binary files so hovering random binaries stays quiet.
pub fn build_file_peek(path: &Path) -> Option<PeekCardPayload> {
    if !path.is_file() {
        return None;
    }
    let file_name = path.file_name()?.to_str()?.to_string();
    let name_lower = file_name.to_ascii_lowercase();
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    let size_bytes = fs::metadata(path).ok().map(|m| m.len()).unwrap_or(0);
    let size_str = format_bytes(size_bytes);
    let path_str = path.to_string_lossy().to_string();

    let (family_label, family_lines) = match scan_version_family(path) {
        Some(f) => (
            Some(format!("{} ({} items)", f.family_display, f.members.len())),
            format_family_lines(&f),
        ),
        None => (None, Vec::new()),
    };

    // 1. Images (PNG, JPG, GIF, WebP, HEIC, TIFF, BMP, ICO)
    if is_image_ext(&ext) {
        return Some(PeekCardPayload {
            title: file_name,
            summary: String::new(),
            body_preview: None,
            folder_path: Some(path_str.clone()),
            tags: Vec::new(),
            status: Some(ext.to_ascii_uppercase()),
            accent_color: None,
            task_progress: None,
            stats_line: Some(size_str),
            family_label,
            family_lines,
            extra_sections: Vec::new(),
            image_path: Some(path_str),
            is_code: false,
            header_prefix: Some("Image: ".to_string()),
        });
    }

    // 2. PDF (native PDFKit page 1 thumbnail + page count + text snippet)
    if ext == "pdf" {
        #[cfg(target_os = "macos")]
        let (page_count, snippet) =
            fn_hover::macos::pdf_preview_info(path).unwrap_or((0, String::new()));
        #[cfg(not(target_os = "macos"))]
        let (page_count, snippet) = (0usize, String::new());
        let status = if page_count > 0 {
            Some(if page_count == 1 {
                "1 page".to_string()
            } else {
                format!("{page_count} pages")
            })
        } else {
            Some("PDF".to_string())
        };
        let extra_sections = if snippet.trim().is_empty() {
            Vec::new()
        } else {
            vec![("Page 1 Excerpt".to_string(), snippet)]
        };
        return Some(PeekCardPayload {
            title: file_name,
            summary: String::new(),
            body_preview: None,
            folder_path: Some(path_str.clone()),
            tags: Vec::new(),
            status,
            accent_color: None,
            task_progress: None,
            stats_line: Some(size_str),
            family_label,
            family_lines,
            extra_sections,
            image_path: Some(path_str),
            is_code: false,
            header_prefix: Some("PDF: ".to_string()),
        });
    }

    // 3. SVG (real thumbnail + compact source preview)
    if ext == "svg" {
        let src = read_text_preview(path).map(|(t, _, _)| t);
        return Some(PeekCardPayload {
            title: file_name,
            summary: String::new(),
            body_preview: src,
            folder_path: Some(path_str.clone()),
            tags: Vec::new(),
            status: Some("SVG".to_string()),
            accent_color: None,
            task_progress: None,
            stats_line: Some(size_str),
            family_label,
            family_lines,
            extra_sections: Vec::new(),
            image_path: Some(path_str),
            is_code: true,
            header_prefix: Some("SVG: ".to_string()),
        });
    }

    // 3. ZIP & ZIP-based archives (list contents without extracting!)
    if is_zip_ext(&ext) {
        let (entries, total) = list_zip_entries(path)?;
        let mut body = entries.join("\n");
        if total > entries.len() {
            body.push_str(&format!("\n… +{} more items", total - entries.len()));
        }
        if body.is_empty() {
            body = "(empty archive)".to_string();
        }
        return Some(PeekCardPayload {
            title: file_name,
            summary: String::new(),
            body_preview: None,
            folder_path: Some(path_str),
            tags: Vec::new(),
            status: Some(format!("{total} items")),
            accent_color: None,
            task_progress: None,
            stats_line: Some(size_str),
            family_label,
            family_lines,
            extra_sections: vec![("Archive Contents".to_string(), body)],
            image_path: None,
            is_code: true,
            header_prefix: Some("ZIP: ".to_string()),
        });
    }

    // 4. Markdown
    if matches!(ext.as_str(), "md" | "markdown" | "mdx") {
        let (text, lines, _) = read_text_preview(path)?;
        return Some(PeekCardPayload {
            title: file_name,
            summary: String::new(),
            body_preview: Some(text),
            folder_path: Some(path_str),
            tags: Vec::new(),
            status: Some("Markdown".to_string()),
            accent_color: None,
            task_progress: None,
            stats_line: Some(format!("{lines} lines · {size_str}")),
            family_label,
            family_lines,
            extra_sections: Vec::new(),
            image_path: None,
            is_code: false,
            header_prefix: Some("MD: ".to_string()),
        });
    }

    // 5. HTML (show readable page title + text summary + source snippet)
    if matches!(ext.as_str(), "html" | "htm") {
        let (raw, lines, _) = read_text_preview(path)?;
        let page_title = extract_html_title(&raw).unwrap_or_default();
        let readable = strip_html_tags(&raw);
        let summary = if !page_title.is_empty() {
            page_title
        } else {
            readable.chars().take(180).collect()
        };
        let mut extra_sections = Vec::new();
        if !readable.trim().is_empty() && readable.trim() != summary.trim() {
            let snippet: String = readable.chars().take(360).collect();
            extra_sections.push(("Readable Text".to_string(), snippet));
        }
        extra_sections.push(("HTML Source".to_string(), raw));
        return Some(PeekCardPayload {
            title: file_name,
            summary,
            body_preview: None,
            folder_path: Some(path_str),
            tags: Vec::new(),
            status: Some("HTML".to_string()),
            accent_color: None,
            task_progress: None,
            stats_line: Some(format!("{lines} lines · {size_str}")),
            family_label,
            family_lines,
            extra_sections,
            image_path: None,
            is_code: true,
            header_prefix: Some("HTML: ".to_string()),
        });
    }

    // 6. Programming / code files intentionally do NOT auto-show raw source code.
    //    They behave like folders and display only the user's own FolderNote tooltip
    //    when a Quick Note is added to them.
    if code_language(&ext, &name_lower).is_some() {
        return None;
    }

    // 7. Plain text / logs / CSV / README
    if is_text_ext(&ext, &name_lower) {
        let (text, lines, _) = read_text_preview(path)?;
        return Some(PeekCardPayload {
            title: file_name,
            summary: String::new(),
            body_preview: None,
            folder_path: Some(path_str),
            tags: Vec::new(),
            status: Some(if ext.is_empty() {
                "TEXT".into()
            } else {
                ext.to_ascii_uppercase()
            }),
            accent_color: None,
            task_progress: None,
            stats_line: Some(format!("{lines} lines · {size_str}")),
            family_label,
            family_lines,
            extra_sections: vec![("Preview".to_string(), text)],
            image_path: None,
            is_code: false,
            header_prefix: Some("Text: ".to_string()),
        });
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_env_values_and_extracts_html_title() {
        assert_eq!(
            mask_env_secrets("PORT=3000\n# comment\nAPI_KEY=secret123"),
            "PORT=••••••\n# comment\nAPI_KEY=••••••"
        );
        assert_eq!(
            extract_html_title("<html><head><title>Hello App</title></head><body>Hi</body></html>"),
            Some("Hello App".to_string())
        );
    }

    #[test]
    fn detects_code_languages() {
        assert_eq!(code_language("rs", "main.rs"), Some("Rust"));
        assert_eq!(code_language("tsx", "app.tsx"), Some("TSX"));
        assert_eq!(code_language("py", "script.py"), Some("Python"));
        assert_eq!(code_language("swift", "findersync.swift"), Some("Swift"));
        assert_eq!(code_language("", "dockerfile"), Some("Dockerfile"));
        assert_eq!(code_language("", ".env"), Some("Env"));
    }

    #[test]
    fn strip_html_tags_handles_multibyte_utf8_in_script_and_style() {
        let html = "<!doctype html><html><head><title>Atlas — Test · 04</title><style>/* — · → */body{color:#fff}</style><script>const s='…✦▮—';</script></head><body><!-- — --><h1>Hello World</h1></body></html>";
        assert_eq!(
            extract_html_title(html).as_deref(),
            Some("Atlas — Test · 04")
        );
        assert_eq!(strip_html_tags(html), "Atlas — Test · 04 Hello World");
    }

    #[test]
    fn code_files_do_not_auto_preview_source() {
        for name in [
            "app.js",
            "App.jsx",
            "index.ts",
            "View.tsx",
            "main.rs",
            "script.py",
        ] {
            let p = std::env::temp_dir().join(format!("foldernote_no_code_{name}"));
            std::fs::write(&p, "const x = 1;\n").unwrap();
            assert!(
                build_file_peek(&p).is_none(),
                "expected code file {name} to NOT auto-preview raw source"
            );
            let _ = std::fs::remove_file(&p);
        }
    }

    #[test]
    fn builds_pdf_peek_payload() {
        let p = std::env::temp_dir().join("foldernote_qv_test.pdf");
        std::fs::write(&p, b"%PDF-1.4\n%%EOF\n").unwrap();
        let peek = build_file_peek(&p).unwrap();
        assert_eq!(peek.header_prefix.as_deref(), Some("PDF: "));
        assert_eq!(peek.image_path.as_deref(), p.to_str());
        assert!(!peek.is_code);
        let _ = std::fs::remove_file(&p);
    }
}
