use similar::{ChangeTag, TextDiff};

use crate::Snapshot;

/// Describe what changed between two snapshots of the same page.
///
/// Returns `None` when a diff would not save much over the full snapshot,
/// in which case the caller should send the full snapshot instead.
pub fn diff_snapshots(prev: &Snapshot, next: &Snapshot) -> Option<String> {
    let full = next.render();
    // Compare with the same line endings, or the last line always "changes".
    let (a, b) = (format!("{}\n", prev.body.trim_end()), format!("{}\n", next.body.trim_end()));
    let diff = TextDiff::from_lines(&a, &b);

    let mut out = String::new();
    let mut changed = 0usize;
    for (i, group) in diff.grouped_ops(1).iter().enumerate() {
        if i > 0 {
            out.push_str("  …\n");
        }
        for op in group {
            for change in diff.iter_changes(op) {
                let sign = match change.tag() {
                    ChangeTag::Delete => {
                        changed += 1;
                        "- "
                    }
                    ChangeTag::Insert => {
                        changed += 1;
                        "+ "
                    }
                    ChangeTag::Equal => "  ",
                };
                out.push_str(sign);
                out.push_str(change.value().trim_end_matches('\n'));
                out.push('\n');
            }
        }
    }

    let mut title: String = next.notices.iter().map(|n| format!("note: {n}\n")).collect();
    if next.truncated {
        title.push_str("note: truncated: changes outside the snapshot may be missing\n");
    }
    if prev.tabs != next.tabs && next.tabs.len() > 1 {
        title.push_str(&format!("tabs: {}\n", next.tabs.join(" · ")));
    }
    if prev.title != next.title {
        title.push_str(&format!("title: {}\n", next.title));
    }
    if changed == 0 {
        return Some(format!("{title}no visible change on the page\n"));
    }
    let mut notes = vec![format!("{changed} lines changed"), format!("{} elements", next.elements)];
    if next.hidden_removed > 0 {
        notes.push(format!("{} hidden text blocks removed", next.hidden_removed));
    }
    let rendered = format!("{title}changes on this page:\n{out}\n({})\n", notes.join(" · "));
    // A diff that is most of the page is harder to read than the page.
    (rendered.len() * 10 < full.len() * 6).then_some(rendered)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snap(body: &str) -> Snapshot {
        Snapshot { url: "https://x".into(), title: "T".into(), body: body.into(), elements: 2, ..Default::default() }
    }

    #[test]
    fn unchanged_excerpt_keeps_warnings() {
        let mut next = snap("same");
        next.truncated = true;
        next.notices.push("page readiness timed out".into());
        let result = diff_snapshots(&snap("same"), &next).unwrap();
        assert!(result.contains("truncated") && result.contains("timed out"));
    }

    #[test]
    fn small_change_gives_short_diff() {
        let base: String = (0..40).map(|i| format!("line {i}\n")).collect();
        let changed = base.replace("line 20\n", "line twenty\n");
        let d = diff_snapshots(&snap(&base), &snap(&changed)).unwrap();
        assert!(d.contains("- line 20"));
        assert!(d.contains("+ line twenty"));
        assert!(!d.contains("line 5\n"));
    }

    #[test]
    fn appending_after_the_last_line_is_one_change() {
        let base: String = (0..30).map(|i| format!("a fairly long line number {i}\n")).collect();
        let d = diff_snapshots(&snap(base.trim_end()), &snap(&format!("{base}new last line"))).unwrap();
        assert!(d.contains("+ new last line") && !d.contains("- a fairly"), "{d}");
    }

    #[test]
    fn no_change() {
        let d = diff_snapshots(&snap("a\nb\n"), &snap("a\nb\n")).unwrap();
        assert!(d.contains("no visible change"));
    }

    #[test]
    fn total_rewrite_falls_back_to_full() {
        assert!(diff_snapshots(&snap("a\nb\nc\n"), &snap("x\ny\nz\n")).is_none());
    }
}
