//! Safe Markdown rendering shared by exports and previews.
//!
//! Raw HTML in user notes is always escaped (comrak's default safe renderer),
//! and a final pass strips dangerous URI schemes that could slip through link
//! or image destinations. No HTML sanitizer dependency is needed because the
//! renderer never emits untrusted raw HTML in the first place.

use comrak::{Options, markdown_to_html};

/// Renders Markdown to HTML that is safe to inject into a WebView.
pub fn render_markdown_safe(markdown: &str) -> String {
    let mut options = Options::default();
    options.extension.strikethrough = true;
    options.extension.table = true;
    options.extension.autolink = true;
    options.extension.tasklist = true;
    options.render.r#unsafe = false;
    let html = markdown_to_html(markdown, &options);
    strip_dangerous_schemes(&html)
}

/// Defence-in-depth: removes `javascript:`, `vbscript:` and `data:` (except
/// raster images) from `href`/`src` attributes.
fn strip_dangerous_schemes(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    if !lower.contains("href=\"javascript:")
        && !lower.contains("href=\"vbscript:")
        && !lower.contains("src=\"javascript:")
        && !lower.contains("src=\"vbscript:")
        && !lower.contains("src=\"data:text/html")
        && !lower.contains("href=\"data:")
    {
        return html.to_string();
    }
    // Rebuild the string, replacing the scheme prefix of any dangerous URL.
    let mut out = String::with_capacity(html.len());
    let bytes = html.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let rest_lower = &lower[i..];
        let mut matched = None;
        for needle in [
            "href=\"javascript:",
            "href=\"vbscript:",
            "href=\"data:",
            "src=\"javascript:",
            "src=\"vbscript:",
            "src=\"data:text/html",
        ] {
            if rest_lower.starts_with(needle) {
                let attr_end = needle.find(':').unwrap_or(needle.len());
                matched = Some(attr_end + 1);
                break;
            }
        }
        if let Some(prefix_len) = matched {
            out.push_str(&html[i..i + prefix_len]);
            out.push_str("blocked:");
            i += prefix_len;
        } else {
            // Push one full UTF-8 char.
            let ch = html[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_html_is_escaped() {
        let html = render_markdown_safe("<script>alert('x')</script>\n\n**bold**");
        // comrak's safe renderer omits raw HTML blocks entirely.
        assert!(!html.contains("<script>"));
        assert!(!html.contains("alert('x')"));
        assert!(html.contains("<strong>bold</strong>"));
    }

    #[test]
    fn img_onerror_payload_is_escaped() {
        let html = render_markdown_safe("<img src=x onerror=alert(1)>");
        assert!(!html.contains("<img"));
        assert!(!html.contains("onerror"));
    }

    #[test]
    fn javascript_links_are_blocked() {
        let html = render_markdown_safe("[click](javascript:alert(1))");
        assert!(!html.contains("href=\"javascript:"));
    }

    #[test]
    fn tables_and_tasklists_render() {
        let html = render_markdown_safe("| a | b |\n|---|---|\n| 1 | 2 |\n\n- [x] done");
        assert!(html.contains("<table>"));
        assert!(html.contains("type=\"checkbox\""));
    }
}
