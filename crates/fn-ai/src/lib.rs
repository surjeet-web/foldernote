//! Phase 3 opt-in on-device AI draft assist with prompt-injection sanitization.
//! Reads ONLY sanitized filenames and extensions (never file contents).

pub mod gguf;
pub mod safety;

use fn_core::is_excluded_path;
use safety::{sanitize_model_output, sanitize_untrusted_name};
use std::collections::HashMap;
use std::path::Path;
use walkdir::WalkDir;

#[derive(Debug, Clone)]
pub struct DraftAssistResult {
    pub summary: String,
    pub model_used: String,
}

pub fn draft_summary_from_names(
    folder_path: &Path,
    extra_exclusions: &[String],
) -> DraftAssistResult {
    let mut count = 0usize;
    let mut exts: HashMap<String, usize> = HashMap::new();
    let mut sample_names = Vec::new();

    for entry in WalkDir::new(folder_path)
        .max_depth(2)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| e.path() == folder_path || !is_excluded_path(e.path(), extra_exclusions))
        .filter_map(Result::ok)
    {
        if entry.path() == folder_path {
            continue;
        }
        count += 1;
        if sample_names.len() < 3 {
            if let Some(name) = entry.file_name().to_str() {
                sample_names.push(sanitize_untrusted_name(name));
            }
        }
        if let Some(ext) = entry.path().extension().and_then(|e| e.to_str()) {
            *exts.entry(ext.to_lowercase()).or_insert(0) += 1;
        }
    }

    let mut top: Vec<(String, usize)> = exts.into_iter().collect();
    top.sort_by(|a, b| b.1.cmp(&a.1));
    let types = top
        .into_iter()
        .take(3)
        .map(|(ext, n)| format!("{n} .{ext}"))
        .collect::<Vec<_>>()
        .join(", ");

    let folder_name = sanitize_untrusted_name(
        folder_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("Folder"),
    );

    let raw_summary = if count == 0 {
        format!("{folder_name} (empty folder)")
    } else if types.is_empty() {
        format!(
            "{folder_name}: {count} items (e.g. {})",
            sample_names.join(", ")
        )
    } else {
        format!("{folder_name}: {count} items — mainly {types}")
    };

    DraftAssistResult {
        summary: sanitize_model_output(&raw_summary),
        model_used: "local-name-heuristic+safety-guard".into(),
    }
}
