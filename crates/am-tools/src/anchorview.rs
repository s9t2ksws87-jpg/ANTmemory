//! 取手を、思い出すときに再観測して見せる（§3.5の表）。記録された移動先を事実として扱わない。

use am_anchor::capture::{compare, span, Sameness};
use am_domain::{Anchor, AnchorStatus, Capture, NewAnchor};
use am_store::query::StoredAnchor;

use crate::ctx::Workspace;

/// 記録（capture の note）に書いて保存し、後で照合する語。保存の形なので言語では切り替えない。
const INDEX_UNOBSERVED: &str = "記録時のgit索引は時間の上限で未照合"; // 照合

pub struct Seen {
    pub label: String,
    pub segment: String,
    pub origin: String,
    /// 今の該当箇所（locatorがあり、読めたとき）。(パス, 先頭の行, 本文)
    pub excerpt_from: Option<(String, Option<String>)>,
    pub status: Option<AnchorStatus>,
    /// 記録時と今で、取手の範囲が同じか（ファイル全体が同じ・範囲だけ同じ）。表示の文字から読み取らない（V6・英語対応）。
    pub span_same: bool,
}

fn short(sha: &str) -> &str {
    &sha[..sha.len().min(7)]
}

/// 旧parserが空白で切った取手は、原文から実在するファイルを見直す。
/// 保存済みの取手・指紋は書き換えない。旧パスが実在するか指紋があるなら、その証拠を優先する。
fn reparsed_if_uncaptured<'a>(ws: &Workspace, a: &'a StoredAnchor) -> std::borrow::Cow<'a, StoredAnchor> {
    let original = std::borrow::Cow::Borrowed(a);
    let Some(root) = &ws.root else { return original };
    let Anchor::File { path, external, .. } = &a.anchor else { return original };
    if a.capture.as_ref().is_some_and(|c| c.blob.is_some()) {
        return original;
    }
    let full = |p: &str, external: bool| if external { std::path::PathBuf::from(p) } else { root.join(p) };
    if full(path, *external).is_file() {
        return original;
    }
    let parsed = am_anchor::parse::parse(&a.segment, root);
    if parsed != a.anchor && matches!(&parsed, Anchor::File { path, external, .. } if full(path, *external).is_file()) {
        let mut updated = a.clone();
        updated.anchor = parsed;
        updated.capture = None; // 記録時の内容が同一だったとは推定しない。
        std::borrow::Cow::Owned(updated)
    } else {
        original
    }
}

/// 1つの取手を今の現物と照合する。
pub fn observe(ws: &mut Workspace, a: &StoredAnchor) -> Seen {
    let seen = observe_inner(ws, a);
    record(ws, a, seen.status.clone(), Some(seen.label.clone()));
    seen
}

fn record(ws: &mut Workspace, a: &StoredAnchor, status: Option<AnchorStatus>, comparison: Option<String>) {
    if let (Some(pending), Some(status)) = (&mut ws.anchor_observations, status) {
        pending.push(am_domain::AnchorObservation {
            memory_id: a.memory_id.clone(), ord: a.ord as u32,
            observed_at: am_store::now(), status, comparison,
        });
    }
}

fn observe_inner(ws: &mut Workspace, a: &StoredAnchor) -> Seen {
    let effective = reparsed_if_uncaptured(ws, a);
    let a = effective.as_ref();
    let root = ws.root.clone();
    let seg = a.segment.clone();
    let origin = a.origin.clone();
    let mk = |label: String, excerpt_from, status| Seen { label, segment: seg.clone(), origin: origin.clone(), excerpt_from, status, span_same: false };
    match &a.anchor {
        Anchor::File { path, external, locator, .. } => {
            let Some(resolver) = ws.resolver() else {
                return mk(pick!("[未照合: workspace rootが分からない]", "[not checked: workspace root unknown]").into(), None, None);
            };
            let status = resolver.resolve(&a.anchor);
            let full_of = |p: &str| if *external { std::path::PathBuf::from(p) } else { root.clone().unwrap_or_default().join(p) };
            let sameness = matches!(status, AnchorStatus::Present { .. }).then(|| compare(&full_of(path), locator.as_deref(), a.capture.as_ref()));
            let label = match &status {
                AnchorStatus::Present { .. } => {
                    match sameness.clone().unwrap_or(Sameness::Unknown) {
                        Sameness::Same => pick!("[同一]", "[same]").to_string(),
                        Sameness::SpanSame => pick!("[範囲は同一・ファイルは変更あり]", "[span same; file changed]").to_string(),
                        Sameness::Changed => {
                            let at = a.capture.as_ref().and_then(|c| c.commit.as_deref()).map(|c| tr!(" 記録時 @{}", " recorded @{}", short(c))).unwrap_or_default();
                            tr!("[変更あり{at}]", "[changed{at}]")
                        }
                        Sameness::Unknown => {
                            if *external { pick!("[現物あり・workspace外]", "[present; outside workspace]").into() } else { pick!("[現物あり]", "[present]").into() }
                        }
                    }
                }
                AnchorStatus::Moved { to, .. } => tr!("[移動 → {to}]", "[moved → {to}]"),
                AnchorStatus::SameContentAt { paths, .. } => tr!("[同じ内容がここに: {}]", "[same content at: {}]", paths.join(", ")),
                AnchorStatus::RecoverableFromGit { commit, path } => {
                    tr!("[この場所に無い → git show {}:{}]", "[not found here → git show {}:{}]", short(commit), path)
                }
                AnchorStatus::Missing { .. } => {
                    if ws.resolver().is_some_and(|r| r.is_git()) { pick!("[この場所に無い]", "[not found here]").into() } else { pick!("[この場所に無い・旧版なし]", "[not found here; no old version]").into() }
                }
                AnchorStatus::NotChecked { reason } => tr!("[未照合: {reason}]", "[not checked: {reason}]"),
            };
            let excerpt_path = match &status {
                AnchorStatus::Present { .. } => Some(path.clone()),
                AnchorStatus::Moved { to, .. } => Some(to.clone()),
                _ => None,
            };
            let index_unknown = a.capture.as_ref().and_then(|c| c.note.as_deref()).is_some_and(|n| n.contains(INDEX_UNOBSERVED));
            let dirty = a.capture.as_ref().is_some_and(|c| c.dirty && c.blob.is_some());
            let label = if index_unknown {
                tr!("{label}（記録時のgit索引は未照合）", "{label} (git index at recording not checked)")
            } else if dirty && sameness != Some(Sameness::Same) {
                tr!("{label}（記録時はcommit前の変更を含んでいた）", "{label} (recorded with uncommitted changes)")
            } else {
                label
            };
            let span_same = matches!(sameness, Some(Sameness::Same | Sameness::SpanSame));
            Seen { span_same, ..mk(label, excerpt_path.map(|p| (p, locator.clone())), Some(status)) }
        }
        Anchor::Commit { .. } => {
            let status = ws.resolver().map(|r| r.resolve(&a.anchor));
            let label = match &status {
                Some(AnchorStatus::Present { .. }) => pick!("[commitあり]", "[commit present]").to_string(),
                Some(AnchorStatus::Missing { .. }) => pick!("[commitが見つからない]", "[commit not found]").to_string(),
                Some(AnchorStatus::NotChecked { reason }) => tr!("[未照合: {reason}]", "[not checked: {reason}]"),
                _ => pick!("[未照合]", "[not checked]").to_string(),
            };
            mk(label, None, status)
        }
        Anchor::Conversation { .. } => mk(pick!("[会話]", "[conversation]").into(), None, None),
        Anchor::Url { .. } => mk(pick!("[URL・取得しない]", "[URL; not fetched]").into(), None, None),
        Anchor::Opaque { .. } => mk(pick!("[解釈できない取手]", "[unreadable handle]").into(), None, None),
    }
}

/// 今の該当箇所の抜粋。`limit` 字まで。
///
/// workspace rootの中のファイルだけを読む。取手は記憶を書いたAgentが自由に書けるので、
/// rootの外（絶対パス・`../`・rootの外を指すリンク）を読むと、clientのファイル読取りの許可を経ずに
/// 別のAgentの文脈へ中身が入る。rootの外の取手は、場所と照合結果だけを示す。
pub fn excerpt(ws: &Workspace, path: &str, locator: Option<&str>, limit: usize) -> Option<String> {
    let root = std::fs::canonicalize(ws.root.as_ref()?).ok()?;
    let full = std::fs::canonicalize(root.join(path)).ok()?;
    if !full.starts_with(&root) {
        return None;
    }
    let text = std::fs::read_to_string(full).ok()?;
    let (line, body) = span(&text, locator?)?;
    let cut: String = body.chars().take(limit).collect();
    let more = if body.chars().count() > limit { "…" } else { "" };
    Some(tr!("L{line}〜: {cut}{more}", "L{line}+: {cut}{more}"))
}

/// 1行の取手の表示（検索の表で使う）。
pub fn line(ws: &mut Workspace, anchors: &[StoredAnchor], max: usize) -> Option<String> {
    if anchors.is_empty() {
        return None;
    }
    let mut parts = vec![];
    for a in anchors.iter().take(max) {
        let seen = observe(ws, a);
        let tag = if a.origin == "touched" { pick!("（編集）", " (edited)") } else { "" };
        parts.push(format!("{} {}{tag}", seen.label, a.segment));
    }
    if anchors.len() > max {
        parts.push(tr!("ほか{}件（read_context）", "{} more (read_context)", anchors.len() - max));
    }
    Some(parts.join(" · "))
}

/// 普段の検索に出す短い取手：今どこにあるかだけ。git の追跡の詳細は read_context で見る。
/// ファイルでない取手（commit・会話・URL）は、ここでは出さない。
pub fn short_line(ws: &mut Workspace, anchors: &[StoredAnchor], max: usize) -> Option<String> {
    let mut parts: Vec<String> = vec![];
    // source_ref から付いた取手と、明示した取手が同じファイルを指すことがある。同じ場所は1回だけ。
    let mut seen = std::collections::HashSet::new();
    let effective: Vec<_> = anchors.iter().map(|a| reparsed_if_uncaptured(ws, a)).collect();
    let mut files: Vec<&StoredAnchor> = effective
        .iter()
        .map(|a| a.as_ref())
        .filter(|a| matches!(&a.anchor, Anchor::File { path, locator, .. } if seen.insert((path.clone(), locator.clone()))))
        .collect();
    // 本文で触れたcommitから展開した取手（そのcommitが変えた全ファイル）は、記録の主題とは限らない。
    // 明示・出典・編集したファイルを先に見せる（順は安定。数は変えない）。
    files.sort_by_key(|a| a.origin == "reported_commit");
    for a in &files {
        if parts.len() >= max {
            break;
        }
        let Anchor::File { path, locator, .. } = &a.anchor else { continue };
        let loc = locator.as_deref().map(|l| format!("#{l}")).unwrap_or_default();
        // 普段は場所だけ。本文の指紋・範囲比較は read_context / verbose で行う。
        let status = ws.resolver().map(|r| r.resolve(&a.anchor));
        record(ws, a, status.clone(), None);
        let s = match &status {
            Some(AnchorStatus::Moved { to, .. }) => tr!("{to}{loc}（移動先）", "{to}{loc} (moved here)"),
            Some(AnchorStatus::SameContentAt { paths, .. }) => tr!("{}{loc}（同じ内容）", "{}{loc} (same content)", paths.first().cloned().unwrap_or_default()),
            // 見たのは「この場所に無い」ことだけ。消えたとは言わない（V7を使わせた3つのモデルが、消えたのか見えないだけなのかと迷った）。
            Some(AnchorStatus::RecoverableFromGit { .. }) | Some(AnchorStatus::Missing { .. }) => tr!("{path}{loc}（この場所に無い）", "{path}{loc} (not found here)"),
            None | Some(AnchorStatus::NotChecked { .. }) => tr!("{path}{loc}（場所は未照合）", "{path}{loc} (location not checked)"),
            _ => format!("{path}{loc}"),
        };
        parts.push(s);
    }
    if parts.is_empty() {
        return None;
    }
    if files.len() > parts.len() {
        parts.push(tr!("ほか{}件", "{} more", files.len() - parts.len()));
    }
    Some(parts.join(" · "))
}

/// 書込で受け取った取手の文字列を解釈し、指紋を取る。
pub fn prepare(ws: &mut Workspace, raws: &[String], origin: &str, head: Option<&str>) -> Vec<NewAnchor> {
    let root = ws.root.clone();
    let parse_root = root.clone().unwrap_or_default();
    let mut out = vec![];
    for raw in raws.iter().map(|r| r.trim()).filter(|r| !r.is_empty()) {
        for (segment, anchor) in am_anchor::parse::parse_all(raw, &parse_root) {
            let capture: Option<Capture> = match (&root, &anchor) {
                (Some(r), Anchor::File { path, .. }) => {
                    let (index_blob, index_ready) = ws.resolver().map(|res| {
                        let blob = res.index_blob(path).map(String::from);
                        (blob, res.index_ready())
                    }).unwrap_or((None, false));
                    let mut captured = am_anchor::capture::capture(r, &anchor, head, index_blob.as_deref());
                    if !index_ready {
                        if let Some(capture) = &mut captured {
                            capture.dirty = false; // No observed index comparison, rather than confirmed dirty/clean.
                            capture.note = Some(match capture.note.take() {
                                Some(note) => format!("{note} / {INDEX_UNOBSERVED}"),
                                None => INDEX_UNOBSERVED.into(),
                            });
                        }
                    }
                    captured
                }
                _ => None,
            };
            out.push(NewAnchor { raw: raw.to_string(), segment, anchor, capture, origin: origin.to_string() });
        }
    }
    out
}

pub fn file_paths(anchors: &[NewAnchor]) -> Vec<String> {
    anchors
        .iter()
        .filter_map(|a| match &a.anchor {
            Anchor::File { path, external: false, .. } => Some(path.clone()),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn excerpt_reads_only_inside_the_workspace_root() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("project");
        std::fs::create_dir_all(root.join("doc")).unwrap();
        std::fs::write(root.join("doc/a.md"), "一行目\n二行目\n").unwrap();
        std::fs::write(d.path().join("secret.txt"), "外の中身\n").unwrap();
        let store = am_store::Store::create(&d.path().join("v4.db"), "t").unwrap();
        let ws = Workspace::new("project", Some(root.clone()), store, None, None, "t").unwrap();
        assert!(excerpt(&ws, "doc/a.md", Some("2"), 240).is_some_and(|e| e.contains("二行目")));
        let inside_abs = root.join("doc/a.md").display().to_string();
        assert!(excerpt(&ws, &inside_abs, Some("1"), 240).is_some(), "rootの中なら絶対パスでも読む");
        assert!(excerpt(&ws, "../secret.txt", Some("1"), 240).is_none(), "../ でrootの外へ出ない");
        let outside_abs = d.path().join("secret.txt").display().to_string();
        assert!(excerpt(&ws, &outside_abs, Some("1"), 240).is_none(), "rootの外の絶対パスは読まない");
    }

    #[test]
    fn deferred_index_keeps_fingerprints_without_claiming_a_dirty_capture() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("project");
        std::fs::create_dir_all(root.join("doc")).unwrap();
        let text = "原文🧠\n二行目\n";
        std::fs::write(root.join("doc/a.md"), text).unwrap();
        let store = am_store::Store::create(&d.path().join("v4.db"), "test").unwrap();
        let mut ws = Workspace::new("project", Some(root.clone()), store, None, None, "test").unwrap();
        ws.set_anchor_budget(Some(std::time::Duration::ZERO));
        let anchor = prepare(&mut ws, &["doc/a.md#L1".into()], "explicit", Some("1234567")).pop().unwrap();
        let capture = anchor.capture.as_ref().unwrap();
        assert_eq!(capture.blob.as_deref(), Some(am_anchor::capture::git_blob_sha(text.as_bytes()).as_str()));
        assert_eq!(capture.commit.as_deref(), Some("1234567"));
        assert!(capture.span_fp.is_some());
        assert!(!capture.dirty);
        assert!(capture.note.as_deref().unwrap().contains(INDEX_UNOBSERVED));
        std::fs::write(root.join("doc/a.md"), "変更後").unwrap();
        ws.set_anchor_budget(None);
        let stored = StoredAnchor {
            memory_id: "test".into(),
            ord: 0, raw: anchor.raw, segment: anchor.segment, anchor: anchor.anchor,
            capture: anchor.capture, origin: anchor.origin, recorded_at: String::new(),
        };
        let seen = observe(&mut ws, &stored);
        assert!(seen.label.contains("記録時のgit索引は未照合"));
        assert!(!seen.label.contains("commit前"));
    }
}
