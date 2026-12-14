//! 本文で明示した現物だけを拾う。共有workspaceのdirty一覧から編集者を推測しない。
use std::path::Path;
use std::time::{Duration, Instant};

use am_domain::{Anchor, NewAnchor};

pub fn from_report(root: &Path, content: &str) -> Vec<NewAnchor> {
    let bounded;
    let content = if content.len() > 32_768 {
        let mut tail: Vec<char> = content.chars().rev().take(8192).collect();
        tail.reverse();
        bounded = format!("{}\n{}", content.chars().take(8192).collect::<String>(), tail.into_iter().collect::<String>());
        bounded.as_str()
    } else { content };
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let quoted = content.split('`').enumerate().filter(|(i, _)| i % 2 == 1).map(|(_, s)| s);
    for raw in quoted.chain(content.split_whitespace()).take(128) {
        let raw = raw.trim_matches(|c: char| matches!(c, '`' | '"' | '\'' | '(' | ')' | '[' | ']' | ',' | '。' | '、'));
        // 実在する名前を優先し、その後に全角括弧の注記を切り離す。
        // 「計画（改訂）.md」のように括弧を含む本当のファイル名は壊さない。
        let mut original = am_anchor::parse::parse(raw, root);
        if matches!(original, Anchor::Opaque { .. }) && root.join(raw).is_file() {
            // 拡張子の後にも括弧を含む実名は、相対パスとして明示して解釈する。
            original = am_anchor::parse::parse(&format!("./{raw}"), root);
        }
        let exists = |a: &Anchor| matches!(a, Anchor::File { path, external: false, .. } if root.join(path).is_file());
        let (segment, anchor) = if exists(&original) {
            (raw, original)
        } else if let Some((head, _)) = raw.rsplit_once('（').filter(|_| raw.ends_with('）')) {
            (head, am_anchor::parse::parse(head, root))
        } else {
            (raw, original)
        };
        if let Anchor::File { path, external: false, .. } = &anchor {
            if root.join(path).is_file() && seen.insert(path.clone()) {
                out.push(NewAnchor { raw: raw.into(), segment: segment.into(), anchor, capture: None, origin: "mentioned".into() });
            }
        }
        if out.len() >= 32 { return out; }
    }
    let deadline = Instant::now() + Duration::from_millis(500);
    let mut shas = std::collections::HashSet::new();
    for sha in content.split(|c: char| !c.is_ascii_alphanumeric()).filter(|s| (7..=40).contains(&s.len()) && s.chars().all(|c| c.is_ascii_hexdigit()) && s.chars().any(|c| c.is_ascii_digit())) {
        if !shas.insert(sha) { continue; }
        if shas.len() > 2 || Instant::now() >= deadline { break; }
        let mut command = am_anchor::proc::silent("git");
        command.args(["--no-optional-locks", "-c", "core.fsmonitor=false", "-C"]).arg(root)
            .args(["diff-tree", "--root", "--no-commit-id", "--name-only", "-r", "-m", "-z", sha, "--"]);
        let Ok(result) = am_anchor::proc::output_before_deadline(&mut command, deadline) else { continue };
        if !result.status.success() { continue; }
        let Ok(paths) = String::from_utf8(result.stdout) else { continue };
        for path in paths.split('\0').filter(|p| !p.is_empty()) {
            if seen.insert(path.into()) {
                let segment = format!("{path}@{sha}");
                out.push(NewAnchor {
                    raw: sha.into(), segment,
                    anchor: Anchor::File { path: path.into(), external: false, locator: None, commit: Some(sha.into()) },
                    capture: None, origin: "reported_commit".into(),
                });
            }
            if out.len() >= 32 { return out; }
        }
    }
    out
}
