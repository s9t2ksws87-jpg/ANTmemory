//! ユーザー発言の照合（設計案v2 §4.3）。clientの会話ログ（Raw）を読み直し、引用を含む発言を探す。
//!
//! 防ぐのは、Agentの読み違い・推測での自己申告・別の会話との取り違え。
//! 会話ログを書き換えられる手元のプロセス（shellを持つAgentを含む）は防がない。
//! 持つのは、引用した範囲と会話ログへの取手だけ。発言の全文は写さない。

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use am_domain::Utterance;
use sha2::Digest;
use unicode_normalization::UnicodeNormalization;

/// 照合する引用の最短の長さ（字、正規化後）。短すぎる引用は、どの発言にも偶然含まれ得る
/// （「お願いし」のような4字は、ほぼ全ての発言に含まれ、全体目標の根拠として意味を持たない）。
pub const MIN_QUOTE_CHARS: usize = 8;
const MAX_FILES: usize = 60;
const MAX_AGE_DAYS: u64 = 45;

pub struct Target<'a> {
    pub client: &'a str,
    pub session: Option<&'a str>,
    pub workspace_root: Option<&'a Path>,
    pub cwd: Option<&'a str>,
}

pub enum Outcome {
    Found(Utterance),
    NotFound { searched: Vec<String>, why: String },
}

/// 全体目標の終了に必要な、不変の照合条件。Raw本文は持たない。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClosingCheck {
    pub goal_id: String,
    pub posted_at: String,
    pub posted_with: Vec<(String, i64)>,
}

impl ClosingCheck {
    pub fn check(&self, u: &Utterance) -> Result<(), String> {
        if self.posted_with.iter().any(|(file, line)| *file == u.file && *line == u.line_no) {
            return Err(pick!("引用した発言は、この全体目標を掲げたときの発言と同じ", "The quoted words are the same as those used to post this overall goal").into());
        }
        let after = match u.said_at.as_deref().and_then(|at| said_after(at, &self.posted_at)) {
            Some(after) => after,
            None => match self.posted_with.iter().find(|(file, _)| *file == u.file) {
                Some((_, line)) => u.line_no > *line,
                None => {
                    return Err(pick!("引用した発言が、この全体目標を掲げた後のものか確かめられない（発言の時刻が無く、掲げたときと別の会話ログ）", "Cannot confirm the quoted words came after this overall goal was posted (no timestamp, and a different conversation log from the posting)").into());
                }
            },
        };
        if !after {
            return Err(tr!("引用した発言は、この全体目標を掲げる前のもの（掲げた時刻 {}）", "The quoted words are from before this overall goal was posted (posted at {})", self.posted_at));
        }
        Ok(())
    }
}

pub(crate) fn said_after(said_at: &str, posted_at: &str) -> Option<bool> {
    let said = chrono::DateTime::parse_from_rfc3339(said_at).ok()?;
    let posted = chrono::DateTime::parse_from_rfc3339(posted_at).ok()?;
    Some(said > posted)
}

/// 全体を俯瞰した発言か（V7）。引用した範囲に「全体目標」という言葉があるかだけを見る。意味は推測しない。
///
/// 作者（2026-12-23）「僕の発言は『全体を俯瞰したもの』と『目の前の物』があるから、それが混ざらないようにしているんだ。
/// だから、それを徹底させる感じだね。」
/// V6までは会話ログにある8字以上の引用なら何でも通り、実利用の部屋では「効果音は全部作り直すこと」のような一回の依頼が
/// 全体目標になって、掲示中が115件になった（外部レビュー Agent Memory Atlas も、引用があるだけで承認ではないと指摘した）。
pub fn says_overall(quote: &str) -> bool {
    let q = norm(quote).to_lowercase();
    q.contains("全体目標") || q.contains("overall goal") // 照合
}

/// その札を名指しした発言か（「g16は終わり」）。番号の一部（g16 と g160）では当てない。
pub fn names_goal(quote: &str, id: &str) -> bool {
    let q = norm(quote).to_lowercase();
    q.match_indices(id).any(|(i, _)| {
        let word = |c: char| c.is_ascii_alphanumeric();
        !q[..i].chars().next_back().is_some_and(word) && !q[i + id.len()..].chars().next().is_some_and(word)
    })
}

/// 比べる前の正規化：NFKC、空白をまとめる。
pub fn norm(s: &str) -> String {
    let s: String = s.nfkc().collect();
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn open_tag() -> &'static regex::Regex {
    static R: OnceLock<regex::Regex> = OnceLock::new();
    // clientが会話へ差し込む <system-reminder>…</system-reminder> などの塊の開始。
    // タグ名の後は、空白から始まる属性か、すぐ閉じる。名前の途中で区切らない（R11）。
    R.get_or_init(|| regex::Regex::new(r"<([a-z][a-z0-9_-]*)(?:\s[^>]*)?>").expect("regex"))
}

/// 差し込まれた塊（同じ名前の閉じタグまで）を除いた、ユーザーが書いた部分。
fn user_part(text: &str) -> String {
    let mut s = text.to_string();
    let mut from = 0;
    while let Some(c) = open_tag().captures_at(&s, from) {
        let m = c.get(0).expect("match");
        let close = format!("</{}>", &c[1]);
        match s[m.end()..].find(&close) {
            Some(off) => s.replace_range(m.start()..m.end() + off + close.len(), ""),
            None => from = m.end(),
        }
    }
    s
}

fn home() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(PathBuf::from)
}

fn recent_files(dir: &Path, pred: &dyn Fn(&Path) -> bool, out: &mut Vec<(std::time::SystemTime, PathBuf)>, depth: usize) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() && depth > 0 {
            recent_files(&p, pred, out, depth - 1);
        } else if pred(&p) {
            if let Ok(m) = e.metadata().and_then(|m| m.modified()) {
                if m.elapsed().map(|d| d.as_secs() < MAX_AGE_DAYS * 86400).unwrap_or(true) {
                    out.push((m, p));
                }
            }
        }
    }
}

/// Claude Codeの会話ログのフォルダ名（cwdの英数字と '-' 以外を '-' にしたもの）。
pub fn claude_project_dir(cwd: &str) -> String {
    cwd.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '-' }).collect()
}

fn path_norm(p: &str) -> String {
    p.replace('/', "\\").trim_end_matches('\\').to_lowercase()
}

fn under(child: &str, root: &str) -> bool {
    let (c, r) = (path_norm(child), path_norm(root));
    c == r || c.starts_with(&format!("{r}\\"))
}

struct Line {
    session: String,
    text: String,
    at: Option<String>,
}

/// Claude Code：type=user の文字列の発言（tool_resultやメタ、圧縮の要約を除く）。
fn claude_line(v: &serde_json::Value, root: Option<&str>) -> Option<Line> {
    if v.get("type")?.as_str()? != "user" || v.get("isMeta").and_then(|x| x.as_bool()) == Some(true) {
        return None;
    }
    if v.get("isCompactSummary").and_then(|x| x.as_bool()) == Some(true) {
        return None;
    }
    if let Some(root) = root {
        let cwd = v.get("cwd").and_then(|c| c.as_str())?;
        if !under(cwd, root) {
            return None;
        }
    }
    let content = v.get("message")?.get("content")?;
    let text = match content {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Array(items) => {
            if items.iter().any(|i| i.get("type").and_then(|t| t.as_str()) == Some("tool_result")) {
                return None;
            }
            items.iter().filter_map(|i| (i.get("type")?.as_str()? == "text").then(|| i.get("text")?.as_str().map(String::from))?).collect::<Vec<_>>().join("\n")
        }
        _ => return None,
    };
    if text.starts_with("This session is being continued from a previous conversation") {
        return None;
    }
    Some(Line {
        session: v.get("sessionId").and_then(|s| s.as_str()).unwrap_or("").to_string(),
        text: user_part(&text),
        at: v.get("timestamp").and_then(|s| s.as_str()).map(String::from),
    })
}

/// Codex：event_msg の UserMessage（注入された指示を含む response_item の user は使わない。U3）。
fn codex_line(v: &serde_json::Value, session: &str) -> Option<Line> {
    if v.get("type")?.as_str()? != "event_msg" {
        return None;
    }
    let p = v.get("payload")?;
    let text = match p.get("type")?.as_str()? {
        "item_completed" => {
            let item = p.get("item")?;
            if item.get("type")?.as_str()? != "UserMessage" {
                return None;
            }
            match item.get("content")? {
                serde_json::Value::String(s) => s.clone(),
                serde_json::Value::Array(a) => a.iter().filter_map(|x| x.get("text").and_then(|t| t.as_str())).collect::<Vec<_>>().join("\n"),
                _ => return None,
            }
        }
        "user_message" => p.get("message")?.as_str()?.to_string(),
        _ => return None,
    };
    Some(Line { session: session.to_string(), text: user_part(&text), at: v.get("timestamp").and_then(|s| s.as_str()).map(String::from) })
}

/// 1つの会話ログで、引用と条件の両方を満たす最も新しいユーザー発言を探す。
/// 本文は1行ずつ読み、候補として保持するのはRawへの取手だけ。
fn scan_matching(file: &Path, client: &str, want: &str, root: Option<&str>, accept: &mut dyn FnMut(&Utterance) -> bool) -> Option<Utterance> {
    let input = BufReader::new(std::fs::File::open(file).ok()?);
    let mut latest = None;
    let mut codex_session = String::new();
    let mut codex_workspace_verified = false;
    for (i, raw) in input.lines().enumerate() {
        // 1行の不正なUTF-8は、その行だけを飛ばす（行番号は数え続ける）。読取りの失敗はそこで打ち切り、
        // それまでに見つけた発言は捨てない（不正な1行で会話全体の照合を失わない）。
        let raw = match raw {
            Ok(raw) => raw,
            Err(e) if e.kind() == std::io::ErrorKind::InvalidData => continue,
            Err(_) => break,
        };
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw) else {
            continue;
        };
        let line = if client == "codex" {
            if v.get("type").and_then(|t| t.as_str()) == Some("session_meta") {
                let p = &v["payload"];
                codex_session = p.get("session_id").or_else(|| p.get("id")).and_then(|s| s.as_str()).unwrap_or("").to_string();
                if let Some(root) = root {
                    let cwd = p.get("cwd").and_then(|c| c.as_str())?;
                    if !under(cwd, root) {
                        return None;
                    }
                    codex_workspace_verified = true;
                }
                continue;
            }
            if !codex_workspace_verified {
                continue;
            }
            codex_line(&v, &codex_session)
        } else {
            claude_line(&v, root)
        };
        let Some(line) = line else { continue };
        if norm(&line.text).contains(want) {
            let line_sha256 = hex::encode(sha2::Sha256::digest(raw.as_bytes()));
            let id = format!("u{}", &hex::encode(sha2::Sha256::digest(format!("{}:{}:{}", file.display(), i + 1, want).as_bytes()))[..10]);
            let candidate = Utterance {
                id,
                client: client.into(),
                session: line.session,
                file: file.display().to_string(),
                line_no: (i + 1) as i64,
                line_sha256,
                quoted_span: want.to_string(),
                said_at: line.at,
            };
            if accept(&candidate) {
                latest = Some(candidate);
            }
        }
    }
    latest
}

/// Antigravityの保存protobufのlength-delimitedフィールドだけを取り出す。
/// 未知のwire型・切れたpayloadは照合不能。任意のUTF-8断片を発言とみなさない。
fn proto_fields(bytes: &[u8], wanted: u64) -> Option<Vec<&[u8]>> {
    fn varint(b: &[u8], i: &mut usize) -> Option<u64> {
        let mut n = 0u64;
        for shift in (0..70).step_by(7) {
            let byte = *b.get(*i)?;
            *i += 1;
            if shift == 63 && byte > 1 {
                return None;
            }
            n |= u64::from(byte & 127) << shift;
            if byte & 128 == 0 {
                return Some(n);
            }
        }
        None
    }
    let mut fields = vec![];
    let mut i = 0;
    while i < bytes.len() {
        let tag = varint(bytes, &mut i)?;
        if tag >> 3 == 0 {
            return None;
        }
        match tag & 7 {
            0 => {
                varint(bytes, &mut i)?;
            }
            1 => {
                i = i.checked_add(8)?;
                bytes.get(..i)?;
            }
            2 => {
                let len = usize::try_from(varint(bytes, &mut i)?).ok()?;
                let end = i.checked_add(len)?;
                let value = bytes.get(i..end)?;
                if tag >> 3 == wanted {
                    fields.push(value);
                }
                i = end;
            }
            5 => {
                i = i.checked_add(4)?;
                bytes.get(..i)?;
            }
            _ => return None,
        }
    }
    Some(fields)
}

/// 2026-10-25の実DB：trajectory_metadata_blob.main の field 1=workspace、
/// その field 1=root URI。本文へのパス言及や添付は所属確認に使わない。
fn antigravity_workspace(db: &rusqlite::Connection, root: &str) -> Option<()> {
    let meta: Vec<u8> = db.query_row("SELECT data FROM trajectory_metadata_blob WHERE id='main'", [], |r| r.get(0)).ok()?;
    for workspace in proto_fields(&meta, 1)? {
        for uri in proto_fields(workspace, 1)? {
            let path = crate::workspace::file_url_to_path(std::str::from_utf8(uri).ok()?)?;
            if path_norm(&path.display().to_string()) == path_norm(root) {
                return Some(());
            }
        }
    }
    None
}

/// step_type=14、Stepのfield 19（UserInput）のfield 2（入力本文）。
/// field 4の添付・IDE文脈などは読まない。形式が変わったら候補に留める。
fn antigravity_user_text(payload: &[u8]) -> Option<String> {
    let input = proto_fields(payload, 19)?;
    if input.len() != 1 {
        return None;
    }
    let text = proto_fields(input[0], 2)?;
    if text.len() != 1 {
        return None;
    }
    Some(user_part(std::str::from_utf8(text[0]).ok()?))
}

pub const ANTIGRAVITY_USER_STEP: i64 = 14;

fn scan_antigravity_matching(file: &Path, want: &str, root: Option<&str>, accept: &mut dyn FnMut(&Utterance) -> bool) -> Option<Utterance> {
    let db = rusqlite::Connection::open_with_flags(file, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
    antigravity_workspace(&db, root?)?;
    let mut st = db.prepare("SELECT idx, step_type, step_payload FROM steps ORDER BY idx").ok()?;
    let mut rows = st.query([]).ok()?;
    let session = file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let mut latest = None;
    // 型の合わない行（NULLのstep_typeなど）は、その行だけを飛ばす。読取りの失敗はそこで打ち切り、
    // それまでに見つけた発言は捨てない。
    while let Ok(Some(row)) = rows.next() {
        let (Ok(idx), Ok(ty), Ok(payload)) = (row.get::<_, i64>(0), row.get::<_, i64>(1), row.get::<_, Option<Vec<u8>>>(2)) else {
            continue;
        };
        let Some(b) = payload.filter(|_| ty == ANTIGRAVITY_USER_STEP) else {
            continue;
        };
        if antigravity_user_text(&b).is_some_and(|text| norm(&text).contains(want)) {
            let id = format!("u{}", &hex::encode(sha2::Sha256::digest(format!("{}:{idx}:{want}", file.display()).as_bytes()))[..10]);
            let candidate = Utterance {
                id,
                client: "antigravity".into(),
                session: session.clone(),
                file: file.display().to_string(),
                line_no: idx,
                line_sha256: hex::encode(sha2::Sha256::digest(&b)),
                quoted_span: want.to_string(),
                said_at: None,
            };
            if accept(&candidate) {
                latest = Some(candidate);
            }
        }
    }
    latest
}

/// 照合する。呼んだclientの会話（分かればその会話を最初）→ 同じclientの最近の会話 → 他のclient。
pub fn verify(t: &Target, quote: &str) -> Outcome {
    verify_matching(t, quote, |_| Ok(()))
}

/// 引用と呼出し固有の条件を満たす発言を探す。不適格な一致で探索を止めない。
/// ファイル数の上限は通常の照合と同じで、全候補やRaw本文を集めて保持しない。
pub fn verify_matching(t: &Target, quote: &str, mut accept: impl FnMut(&Utterance) -> Result<(), String>) -> Outcome {
    let want = norm(quote);
    if want.chars().count() < MIN_QUOTE_CHARS {
        return Outcome::NotFound { searched: vec![], why: tr!("引用が短すぎる（{MIN_QUOTE_CHARS}字以上）", "The quote is too short ({MIN_QUOTE_CHARS}+ characters)") };
    }
    let Some(home) = home() else {
        return Outcome::NotFound { searched: vec![], why: pick!("ホームディレクトリが分からない", "home directory unknown").into() };
    };
    let root = t.workspace_root.map(|p| p.display().to_string()).or_else(|| t.cwd.map(String::from));
    let mut searched = vec![];
    let mut rejected = None;
    let mut eligible = |u: &Utterance| match accept(u) {
        Ok(()) => true,
        Err(why) => {
            rejected.get_or_insert(why);
            false
        }
    };
    let order: Vec<&str> = match t.client {
        "codex" => vec!["codex", "claude-code", "antigravity"],
        "claude-code" => vec!["claude-code", "codex", "antigravity"],
        "antigravity" => vec!["antigravity", "claude-code", "codex"],
        _ => vec!["claude-code", "codex", "antigravity"],
    };
    for client in order {
        let mut files: Vec<(std::time::SystemTime, PathBuf)> = vec![];
        match client {
            "claude-code" => {
                let base = home.join(".claude").join("projects");
                let mut dirs: Vec<String> = vec![];
                for p in [t.cwd.map(String::from), root.clone()].into_iter().flatten() {
                    dirs.push(claude_project_dir(&p));
                    // ドライブ文字の大小が違うフォルダもある。
                    dirs.push(claude_project_dir(&p).to_lowercase());
                }
                dirs.dedup();
                for d in dirs {
                    recent_files(&base.join(&d), &|p| p.extension().is_some_and(|e| e == "jsonl"), &mut files, 0);
                }
                if let (true, Some(sess)) = (t.client == "claude-code", t.session) {
                    if let Ok(rd) = std::fs::read_dir(&base) {
                        for d in rd.flatten() {
                            let f = d.path().join(format!("{sess}.jsonl"));
                            if f.is_file() {
                                files.push((std::time::SystemTime::now(), f));
                            }
                        }
                    }
                }
            }
            "codex" => {
                let base = home.join(".codex").join("sessions");
                recent_files(&base, &|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("rollout-")), &mut files, 4);
            }
            "antigravity" => {
                for d in ["antigravity-ide", "antigravity"] {
                    let base = home.join(".gemini").join(d).join("conversations");
                    recent_files(&base, &|p| p.extension().is_some_and(|e| e == "db"), &mut files, 0);
                }
            }
            _ => {}
        }
        files.sort_by_key(|f| std::cmp::Reverse(f.0));
        files.dedup_by(|a, b| a.1 == b.1);
        for (_, f) in files.into_iter().take(MAX_FILES) {
            searched.push(f.display().to_string());
            let found = if client == "antigravity" {
                scan_antigravity_matching(&f, &want, root.as_deref(), &mut eligible)
            } else {
                scan_matching(&f, client, &want, root.as_deref(), &mut eligible)
            };
            if let Some(u) = found {
                return Outcome::Found(u);
            }
        }
    }
    Outcome::NotFound { searched, why: rejected.unwrap_or_else(|| pick!("この引用を含むユーザー発言が会話ログに見つからない", "No user message containing this quote was found in the conversation logs").into()) }
}

#[cfg(test)]
fn scan(file: &Path, client: &str, want: &str, root: Option<&str>) -> Option<Utterance> {
    scan_matching(file, client, want, root, &mut |_| true)
}

#[cfg(test)]
fn scan_antigravity(file: &Path, want: &str, root: Option<&str>) -> Option<Utterance> {
    scan_antigravity_matching(file, want, root, &mut |_| true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pb(field: u64, bytes: &[u8]) -> Vec<u8> {
        fn var(mut n: u64) -> Vec<u8> {
            let mut out = vec![];
            while n >= 128 {
                out.push((n as u8 & 127) | 128);
                n >>= 7;
            }
            out.push(n as u8);
            out
        }
        [var(field * 8 + 2), var(bytes.len() as u64), bytes.to_vec()].concat()
    }

    #[test]
    fn antigravity_checks_workspace_metadata_and_user_field() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("conv.db");
        let db = rusqlite::Connection::open(&f).unwrap();
        db.execute_batch("CREATE TABLE steps(idx INTEGER,step_type INTEGER,step_payload BLOB); CREATE TABLE trajectory_metadata_blob(id TEXT,data BLOB);")
            .unwrap();
        let quote = "こんにゃくの物理演算を作る";
        let body = pb(19, &pb(2, quote.as_bytes()));
        db.execute("INSERT INTO steps VALUES (1,14,?1)", [&body]).unwrap();
        // 本文やAgent出力にパスがあっても、metadataの無い会話は使わない。
        db.execute("INSERT INTO steps VALUES (2,15,?1)", [pb(19, &pb(2, b"F:/B/same-name"))]).unwrap();
        assert!(scan_antigravity(&f, quote, Some("F:/B/same-name")).is_none());
        db.execute("INSERT INTO trajectory_metadata_blob VALUES ('main',?1)", [pb(1, &pb(1, b"file:///F%3A/A/same-name"))]).unwrap();
        assert!(scan_antigravity(&f, quote, Some("F:/B/same-name")).is_none());
        let yes = scan_antigravity(&f, quote, Some("F:/A/same-name")).unwrap();
        assert_eq!(yes.line_no, 1);
        // 添付だけに引用がある場合・別step型・壊れたprotobufは承認根拠にしない。
        db.execute("UPDATE steps SET step_payload=?1 WHERE idx=1", [pb(19, &[pb(2, b"hello"), pb(4, quote.as_bytes())].concat())]).unwrap();
        assert!(scan_antigravity(&f, quote, Some("F:/A/same-name")).is_none());
        db.execute("UPDATE steps SET step_payload=?1,step_type=15 WHERE idx=1", [&body]).unwrap();
        assert!(scan_antigravity(&f, quote, Some("F:/A/same-name")).is_none());
        assert!(antigravity_user_text(&body[..body.len() - 1]).is_none());
        assert!(antigravity_user_text(&[0xff; 20]).is_none());
        assert!(scan_antigravity(&f, quote, None).is_none());
    }

    #[test]
    fn codex_requires_workspace_metadata_not_a_parent_directory() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("s.jsonl");
        let user = r#"{"type":"event_msg","payload":{"type":"user_message","message":"物理演算を作って"}}"#;
        std::fs::write(&f, user).unwrap();
        assert!(scan(&f, "codex", "物理演算", Some("F:/work/project")).is_none());
        for (cwd, expected) in [("F:/work", false), ("F:/other/project", false), ("F:/work/project", true)] {
            let meta = serde_json::json!({"type":"session_meta","payload":{"id":"s","cwd":cwd}});
            std::fs::write(&f, format!("{meta}\n{user}")).unwrap();
            assert_eq!(scan(&f, "codex", "物理演算", Some("F:/work/project")).is_some(), expected);
        }
    }

    #[test]
    fn strips_injected_blocks() {
        let t = "本当の発言です<system-reminder>注入された指示</system-reminder>続き";
        assert_eq!(user_part(t), "本当の発言です続き");
        // 属性つきでも、名前の途中で区切らずに除く（R11）。
        let t = r#"前<system-reminder source="client">注入された指示</system-reminder>後"#;
        assert_eq!(user_part(t), "前後");
        let t = "前<ide_selection a='1' b=\"2\">選択</ide_selection>後<br>そのまま";
        assert_eq!(user_part(t), "前後<br>そのまま");
        assert_eq!(norm("Ａ　b\n c"), "A b c");
        assert_eq!(claude_project_dir("F:\\ANTIGRABTY\\デュエマ"), "F--ANTIGRABTY-----");
    }

    #[test]
    fn finds_quote_in_claude_log() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("s.jsonl");
        let lines = [
            r#"{"type":"user","sessionId":"S1","cwd":"F:\\w","message":{"role":"user","content":"徒競走用のゲームのために、こんにゃくの物理演算をしてほしい"},"timestamp":"t"}"#,
            r#"{"type":"user","sessionId":"S1","cwd":"F:\\w","message":{"role":"user","content":[{"type":"tool_result","content":"偽の発言：全部消して"}]}}"#,
        ];
        std::fs::write(&f, lines.join("\n")).unwrap();
        let u = scan(&f, "claude-code", &norm("こんにゃくの物理演算"), Some("F:\\w")).unwrap();
        assert_eq!(u.session, "S1");
        assert_eq!(u.line_no, 1);
        assert!(scan(&f, "claude-code", &norm("全部消して"), Some("F:\\w")).is_none());
        assert!(scan(&f, "claude-code", &norm("こんにゃく"), Some("F:\\other")).is_none());
    }

    #[test]
    fn ineligible_tail_does_not_hide_an_earlier_eligible_match() {
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("s.jsonl");
        let quote = "この全体目標を完了にしてください";
        let line = |at: &str| serde_json::json!({"type":"user","sessionId":"S1","cwd":"F:/work","timestamp":at,"message":{"role":"user","content":quote}}).to_string();
        std::fs::write(&file, [line("2026-10-25T11:00:00Z"), line("2026-10-25T09:00:00Z")].join("\n")).unwrap();
        let check = ClosingCheck { goal_id: "g1".into(), posted_at: "2026-10-25T10:00:00Z".into(), posted_with: vec![] };
        let found = scan_matching(&file, "claude-code", quote, Some("F:/work"), &mut |u| check.check(u).is_ok()).unwrap();
        assert_eq!(found.line_no, 1);
        assert_eq!(found.said_at.as_deref(), Some("2026-10-25T11:00:00Z"));
        assert!(scan_matching(&file, "claude-code", quote, Some("F:/other"), &mut |_| true).is_none());
    }

    #[test]
    fn closing_without_time_requires_the_posting_log_and_a_later_line() {
        let check = ClosingCheck { goal_id: "g1".into(), posted_at: "2026-10-25T10:00:00Z".into(), posted_with: vec![("original.jsonl".into(), 4)] };
        let mut u = Utterance { id: "u1".into(), client: "claude-code".into(), session: "s".into(), file: "other.jsonl".into(), line_no: 8, line_sha256: "hash".into(), quoted_span: "完了にしてください".into(), said_at: None };
        assert!(check.check(&u).unwrap_err().contains("別の会話ログ"));
        u.file = "original.jsonl".into();
        u.line_no = 4;
        assert!(check.check(&u).unwrap_err().contains("掲げたときの発言と同じ"));
        u.line_no = 3;
        assert!(check.check(&u).unwrap_err().contains("掲げる前"));
        u.line_no = 5;
        assert!(check.check(&u).is_ok());
    }

    #[test]
    fn malformed_rows_and_lines_do_not_hide_valid_utterances() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("conv.db");
        let db = rusqlite::Connection::open(&f).unwrap();
        db.execute_batch("CREATE TABLE steps(idx INTEGER,step_type INTEGER,step_payload BLOB); CREATE TABLE trajectory_metadata_blob(id TEXT,data BLOB);").unwrap();
        db.execute("INSERT INTO trajectory_metadata_blob VALUES ('main',?1)", [pb(1, &pb(1, b"file:///F%3A/A/w"))]).unwrap();
        let quote = "こんにゃくの物理演算を作る";
        db.execute("INSERT INTO steps VALUES (1,14,?1)", [pb(19, &pb(2, quote.as_bytes()))]).unwrap();
        db.execute("INSERT INTO steps VALUES (2,NULL,NULL)", []).unwrap();
        db.execute("INSERT INTO steps VALUES (3,14,'text')", []).unwrap();
        assert_eq!(scan_antigravity(&f, quote, Some("F:/A/w")).map(|u| u.line_no), Some(1), "不正な行の前の発言を失わない");
        db.execute("INSERT INTO steps VALUES (4,14,?1)", [pb(19, &pb(2, quote.as_bytes()))]).unwrap();
        assert_eq!(scan_antigravity(&f, quote, Some("F:/A/w")).map(|u| u.line_no), Some(4), "不正な行の後の発言も探す");

        let log = d.path().join("s.jsonl");
        let line = |t: &str| serde_json::json!({"type":"user","sessionId":"S1","cwd":"F:/w","message":{"role":"user","content":t}}).to_string();
        let mut bytes = line(quote).into_bytes();
        bytes.extend_from_slice(b"\n\xff\xfe broken\n");
        bytes.extend_from_slice(line("別の発言です").as_bytes());
        std::fs::write(&log, bytes).unwrap();
        let found = scan(&log, "claude-code", &norm(quote), Some("F:/w")).unwrap();
        assert_eq!(found.line_no, 1);
        assert_eq!(scan(&log, "claude-code", &norm("別の発言です"), Some("F:/w")).map(|u| u.line_no), Some(3), "不正な1行の後も行番号を保って読む");
    }

    #[test]
    fn codex_skips_bad_utf8_without_losing_or_inventing_workspace_authority() {
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("s.jsonl");
        let quote = "共有機能の全体目標を完了にしてください";
        let meta = serde_json::json!({"type":"session_meta","payload":{"id":"S1","cwd":"F:/A/w"}}).to_string();
        let user = serde_json::json!({"type":"event_msg","payload":{"type":"user_message","message":quote}}).to_string();
        let mut bytes = meta.as_bytes().to_vec();
        bytes.extend_from_slice(b"\n\xff\xfe broken\n");
        bytes.extend_from_slice(user.as_bytes());
        std::fs::write(&file, &bytes).unwrap();
        let found = scan(&file, "codex", quote, Some("F:/A/w")).unwrap();
        assert_eq!(found.line_no, 3);
        assert_eq!(found.session, "S1");
        assert_eq!(found.line_sha256, hex::encode(sha2::Sha256::digest(user.as_bytes())));
        assert!(scan(&file, "codex", quote, Some("F:/B/w")).is_none());
        std::fs::write(&file, [b"\xff\xfe broken\n".as_slice(), user.as_bytes()].concat()).unwrap();
        assert!(scan(&file, "codex", quote, Some("F:/A/w")).is_none(), "不正な行を飛ばしてもmetadata無しでは承認しない");
        let assistant = serde_json::json!({"type":"event_msg","payload":{"type":"agent_message","message":quote}}).to_string();
        std::fs::write(&file, format!("{meta}\n{assistant}")).unwrap();
        assert!(scan(&file, "codex", quote, Some("F:/A/w")).is_none(), "Agentの本文をユーザー発言にしない");
    }
}
