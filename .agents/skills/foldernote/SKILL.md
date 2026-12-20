---
name: foldernote
description: Use FolderNote's local UTCP API (http://127.0.0.1:47810/utcp), Finder Quick View previews, Version Family grouping, custom tooltip widgets, and personal iCloud Drive backup/sync safely and effectively.
---

# FolderNote Agent Skill

FolderNote is a local-first macOS app that attaches rich Markdown notes to Finder folders, shows instant speech-bubble Quick View previews on hover (even without a note), groups versioned folders/zips into families, renders custom tooltip widgets, and backs up to each user's own iCloud Drive.

## Local Endpoints

- **UTCP Discovery Manual:** `GET http://127.0.0.1:47810/utcp`
- **Tool Call Endpoint:** `POST http://127.0.0.1:47810/tools/<tool_name>` (`Content-Type: application/json`)
- **Unix IPC Socket:** `/tmp/foldernote.sock` (4-byte little-endian length prefix + JSON)
- **Live DB:** `~/Library/Application Support/FolderNote/foldernote.db`
- **Local Backups:** `~/Library/Application Support/FolderNote/backups/`
- **Personal iCloud Drive:** `~/Library/Mobile Documents/com~apple~CloudDocs/FolderNote/`
- **Hover Debug Log:** `/tmp/foldernote-hover.log`

Always confirm `fn-agent` is reachable before calling tools:
```bash
curl -s http://127.0.0.1:47810/utcp | head -c 200
```

## All 16 UTCP Tools

### Notes (Read / Write / Search)
| Tool | Purpose | Key Args |
|---|---|---|
| `save_note` | Create/update a folder's note | `path` (req), `title`, `summary`, `body_md`, `status` (`Active`/`Waiting`/`Archive`/`Delete-later`), `tags[]`, `pinned`, `private`, `review_at` |
| `bulk_save_notes` | Annotate many folders in one call | `notes[]` (array of `save_note` objects) |
| `get_note` | Read a folder's note | `path` (req), `include_private_unlocked` (default `false`) |
| `search_notes` | Full-text search (`tag:`, `status:`, `path:`) | `query` (req), `limit` (default `25`) |
| `list_notes` | List notes filtered by tag/status | `tag`, `status`, `limit` (default `50`) |
| `delete_note` | Remove note only (never deletes the folder) | `path` (req) |
| `list_orphans` | Find noted folders missing from disk | `{}` |
| `activity_summary` | Total/private/orphan counts + 14-day activity | `{}` |
| `draft_assist` | One-line summary from **sanitized filenames only** | `path` (req) |
| `export_notes` | Export notes | `format` (`json`/`csv`/`md`/`html`), `include_private` (default `false`) |

### Custom Tooltip Widgets
| Tool | Purpose | Key Args |
|---|---|---|
| `list_widgets` | List 13 built-in widgets + custom widgets | `{}` |
| `create_widget` | Create/update a custom hover tooltip widget | `id` (req slug), `label` (req), `body` (req), `name`, `icon`, `enabled` (`true`), `scope_tag` (optional tag filter) |
| `delete_widget` | Delete a custom widget | `id` (req) |

**Widget placeholders:** `{{title}}`, `{{path}}`, `{{status}}`, `{{tags}}`.

### Backup, Sync & Licensing
| Tool | Purpose | Key Args |
|---|---|---|
| `backup_now` | Immediate atomic backup to local mirror + user's iCloud/custom folder | `include_private` (default `false`) |
| `license_status` | Check offline Ed25519 license state | `{}` |
| `activate_license` | Activate an offline license key | `key` (req) |

## Built-in Instant Hover Features (No Note Needed)

Hovering directly over supported files in Finder triggers a speech-bubble Quick View card **without adding a Quick Note**:
- **Images:** `.png`, `.jpg`, `.jpeg`, `.gif`, `.webp`, `.heic`, `.heif`, `.tiff`, `.bmp`, `.ico` (native `NSImage` thumbnail)
- **PDF:** `.pdf` (native PDFKit Page 1 thumbnail on white background + page count + Page 1 text excerpt)
- **SVG:** `.svg` (thumbnail + source preview)
- **ZIP & Archives:** `.zip`, `.ipa`, `.apk`, `.jar`, `.whl`, `.epub`, `.cbz` (read-only contents list via `zipinfo -1`, no extraction)
- **HTML:** `.html`, `.htm` (page `<title>`, readable text snippet, and source preview)
- **Markdown & Text:** `.md`, `.markdown`, `.mdx`, `.txt`, `.log`, `.csv`, `.tsv`, `README`, `LICENSE`, `CHANGELOG`
- **Code / Programming Files (`.js`, `.jsx`, `.ts`, `.tsx`, `.rs`, `.swift`, `.py`, `.go`, `.java`, `.c`, `.cpp`, `.rb`, `.php`, `.sql`, `.sh`, `.css`, `.json`, `.toml`, `.yaml`, etc.):** Intentionally do **NOT** auto-show raw source code on hover. They behave like folders — right-click (or call `save_note`) to attach a custom FolderNote tooltip and that note is what appears on hover.
- **Version Families:** Automatically links versioned folders & archives sharing a name + version token (e.g. `foldernote-app-v1.3`, `foldernote-app-v1.2`, `foldernote-app-v1.3.zip`, `project-1`..`project-9`), while excluding `untitled*`, `new folder*`, generic names, unversioned names, and bare years/IDs.

## Quick Recipes

### 1. Annotate a project folder cleanly (structured sections show as bold headings!)
```bash
curl -s -X POST http://127.0.0.1:47810/tools/save_note \
  -H 'Content-Type: application/json' \
  -d '{
    "path": "~/Projects/crm-v2",
    "title": "CRM v2",
    "summary": "Small-business CRM built with Tauri + Rust.",
    "body_md": "## Progress\nAuthentication complete.\n\n## Next Steps\n- [x] Auth API\n- [ ] Billing module",
    "status": "Active",
    "tags": ["client", "crm"],
    "pinned": true
  }'
```

### 2. Build a tag-scoped custom tooltip widget
```bash
curl -s -X POST http://127.0.0.1:47810/tools/create_widget \
  -H 'Content-Type: application/json' \
  -d '{
    "id": "deploy-checklist",
    "name": "Deploy Checklist",
    "icon": "🚀",
    "label": "Release Gate",
    "scope_tag": "prod",
    "body": "Project: {{title}} ({{status}})\nRun tests + verify backup before deploy."
  }'
```

### 3. Batch-document multiple folders & back up to iCloud
1. Call `bulk_save_notes` with concise summaries and `## Progress` / `## Next Steps` sections.
2. Call `backup_now` with `{"include_private": false}` (use `true` only when the user asks).

## Best Practices & Safety Rules

- **Keep summaries 1 line** (shown under `Original Purpose`) and use `##` headings + `- [ ]` / `- [x]` checklists in `body_md` so the hover tooltip renders structured sections and live task counts (`✓ done/total`).
- **Respect privacy:** Never pass `include_private_unlocked: true` or `include_private: true` unless the user explicitly requests it. Private notes are excluded from FTS search, `.foldernote.md` sidecars, and plaintext exports.
- **Check before bulk edits:** Run `list_notes` or `search_notes` first so you update existing notes instead of overwriting newer human edits.
- **Use `scope_tag` on custom widgets** so specialized widgets (e.g., deploy info, billing reminders, git hints) only appear on relevant folders instead of cluttering every hover card.
- **Never delete user folders:** `delete_note` only removes the note record in SQLite; the underlying folder is untouched.
- **Personal iCloud only:** FolderNote always syncs to `$HOME/Library/Mobile Documents/com~apple~CloudDocs/FolderNote` (or the user's chosen folder). Never hardcode another user's path.
- **Check `Launch at Login` & logs if hover is quiet:** If hover previews stop responding, verify `fn-agent` is running (`pgrep -fl fn-agent`), check `/tmp/foldernote-hover.log`, and confirm Accessibility permission is enabled for FolderNote.
