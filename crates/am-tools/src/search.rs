//! 検索の順位。v3の native-search.mjs と retrieval-core.mjs の式を移し、学習tagsを足す（§6.5）。

use std::collections::HashMap;

use am_store::query::{self, Filter};

use crate::ctx::Workspace;
use crate::terms::{query_terms, split_long_short};
use crate::useful;

#[derive(Debug, Clone)]
pub struct SearchArgs {
    pub query: String,
    pub filter: Filter,
    pub top_k: usize,
    pub min_score: f64,
    pub mode: String,
}

#[derive(Debug, Clone)]
pub struct Hit {
    pub id: String,
    /// 候補内の相対値（最良=1.0、小数2桁）。v3の relative_score と同じ意味。
    pub score: f64,
    pub reasons: Vec<String>,
    pub learned: Vec<(String, f64)>,
    /// 検索由来タグ（この語の検索から選んで読まれた実績）。
    pub recall: Vec<(String, f64)>,
}

#[derive(Debug, Default)]
pub struct Semantic {
    pub used: bool,
    pub exact_identifiers: bool,
    /// 「続き・最新」のような時間で選ぶ問いとして、新しい順に並べた。
    pub recent: bool,
    pub pending: i64,
    pub note: Option<String>,
}

#[derive(Default)]
pub struct Ranked {
    pub hits: Vec<Hit>,
    pub terms: Vec<String>,
    pub semantic: Semantic,
    /// 問いに書かれた語のうち、部屋のどの記録の本文にも出てこない語（V7）。
    pub absent: Vec<String>,
    /// 問いの語が一つも部屋に出てこない。`hits` は、前にその語で探して選ばれた記憶だけになる。
    pub nothing: bool,
    /// `nothing` のとき、手掛かりになるかもしれない記憶（本文は出さず、題だけ見せる）。
    /// 語の一部が出てくる記憶（とその語）。無ければ、意味が背景から際立って近い記憶（語はNone）。
    pub near: Vec<(String, Option<String>)>,
}

/// 問いの語（他の語に含まれる短い語は除く）のうち、部屋のどの記録にも出てこない語。
///
/// 「無い」と言う根拠は字面だけにする。意味の近さでは見分けられない：過去に読まれた241の問いと、部屋に無い話題の20の問いで、
/// 近さの突出（最良−平均）/標準偏差 の中央値はどちらも3.0だった。字面なら、読まれた241の問いを1つも「無い」にしない（2026-12-23）。
/// 「無い」は部屋全体について言うので、撤回済み・隠した記録も含めて確かめる。
fn absent_words(conn: &rusqlite::Connection, words: Vec<String>, found: &[query::FtsRow]) -> am_store::Result<Vec<String>> {
    let mut left: Vec<String> = words.into_iter().filter(|w| !found.iter().any(|r| r.body_folded.contains(w.as_str()))).collect();
    if left.is_empty() {
        return Ok(left);
    }
    let mut st = conn.prepare_cached("SELECT topic || ' ' || content || ' ' || tags_json FROM memories")?;
    let mut rows = st.query([])?;
    while let Some(r) = rows.next()? {
        let body = crate::terms::normalize(&r.get::<_, String>(0)?);
        left.retain(|w| !body.contains(w.as_str()));
        if left.is_empty() {
            break;
        }
    }
    Ok(left)
}

/// 他の語に含まれる語を除いた、問いの語（「aiちゃん」の中の「ai」は数えない）。
fn whole_words(terms: &[String]) -> Vec<String> {
    terms.iter().filter(|t| !terms.iter().any(|u| u != *t && u.contains(t.as_str()))).cloned().collect()
}

fn round2(x: f64) -> f64 {
    (x * 100.0).round() / 100.0
}

/// 問いに現れたファイルを取手に持つ記憶（新しい記憶から）。
/// 「ファイルが変わったが、誰がなぜ変えたか分からない」とき、そのパスで検索すれば、
/// 本文にパスを書いていなくても、取手・編集したファイル（touched）から変更の記録へ戻れる。
#[derive(Debug, Clone, PartialEq)]
pub struct FileHit {
    pub id: String,
    /// 取手に記録されたパス（workspace相対。外のファイルは絶対パス）。
    pub path: String,
    /// 取手の経緯：agent（明示）/ touched（記録前に編集）/ source_ref / inherited。
    pub origin: String,
    /// パス全体で一致した（false はファイル名だけの一致）。
    pub full: bool,
}

/// 逆引きで候補に入れる記憶の上限。1つのファイルに記録が多くても、新しい方から見れば足りる。
const FILE_HIT_LIMIT: usize = 50;

fn fold_path(s: &str) -> String {
    s.replace('\\', "/").to_lowercase()
}

fn name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')
}

fn file_query(query: &str) -> bool {
    query.contains('/') || query.split(|c: char| !name_char(c)).any(|name| {
        matches!(name, "readme" | "license" | "dockerfile" | "makefile" | "justfile")
            || name.rsplit_once('.').is_some_and(|(_, ext)| {
                !ext.is_empty() && ext.len() <= 16 && ext.chars().all(|c| c.is_ascii_alphanumeric()) && ext.chars().any(|c| c.is_ascii_alphabetic())
            })
    })
}

/// `needle` が `hay` の中に、ファイル名の途中で切れない形で現れるか。
/// 前：先頭か、ファイル名の文字でない（`slash_before` のときは `/` も区切りとみなす）。
/// 後：末尾か、ファイル名の文字でも `/` でもない。文末の `.` は区切りとみなす。
fn bounded(hay: &str, needle: &str, slash_before: bool) -> bool {
    if needle.is_empty() {
        return false;
    }
    let mut from = 0;
    while let Some(off) = hay[from..].find(needle) {
        let start = from + off;
        let end = start + needle.len();
        let before_ok = match hay[..start].chars().next_back() {
            None => true,
            Some('/') => slash_before,
            Some(c) => !name_char(c),
        };
        let mut rest = hay[end..].chars();
        let after_ok = match rest.next() {
            None => true,
            Some('/') => false,
            Some('.') => rest.next().is_none_or(|c| !c.is_ascii_alphanumeric()),
            Some(c) => !name_char(c),
        };
        if before_ok && after_ok {
            return true;
        }
        from = start + needle.chars().next().map_or(1, char::len_utf8);
    }
    false
}

/// 問いの中のファイルを、取手のパスと突き合わせる。
/// workspace内の絶対パスは相対パスにしてから比べる。ファイル名だけの一致はファイルの形がある問いに限る
/// （`main` や `a.md` のような短い名前で無関係な記憶を拾わない）。
pub fn file_hits(ws: &Workspace, query: &str) -> am_store::Result<Vec<FileHit>> {
    let original = fold_path(query);
    // パス・拡張子・既知の拡張子なしファイル名が無い問いでは、取手を走査しない。
    if !file_query(&original) {
        return Ok(vec![]);
    }
    let relative = match ws.root_path() {
        Some(root) => {
            let root = fold_path(&root.display().to_string());
            let root = root.trim_end_matches('/');
            if root.is_empty() { original.clone() } else { original.replace(&format!("{root}/"), "") }
        }
        None => original.clone(),
    };
    let mut hits: Vec<FileHit> = vec![];
    for row in query::file_anchors(ws.conn())? {
        let path = fold_path(&row.path);
        let path = path.trim_start_matches("./");
        if path.chars().count() < 3 {
            continue;
        }
        let full = if row.external { bounded(&original, path, false) } else { bounded(&relative, path, false) };
        let base = path.rsplit('/').next().unwrap_or(path);
        let by_name = !full
            && base != path
            && base.chars().count() >= 4
            && (base.contains('.') || base.chars().count() >= 8)
            && bounded(&relative, base, false);
        if !full && !by_name {
            continue;
        }
        match hits.iter().position(|h| h.id == row.memory_id) {
            // 同じ記憶の別の取手がパス全体で一致したら、そちらを採る。
            Some(i) if full && !hits[i].full => hits[i] = FileHit { id: row.memory_id, path: row.path, origin: row.origin, full },
            Some(_) => {}
            None if hits.len() < FILE_HIT_LIMIT => hits.push(FileHit { id: row.memory_id, path: row.path, origin: row.origin, full }),
            None => {}
        }
    }
    Ok(hits)
}

/// 内容より「いつ書かれたか」で選ぶ問いの印。「前回の続き」で「文の続き」を字面で拾わないために使う。
/// 言語の設定に依らず、日本語と英語の両方で照合する（一つの部屋に両方の記録・問いがあり得る）。
const RECENT_MARKS: &[&str] = &[
    "続き", "つづき", "前回", "この前", "最新", "最近", "直近", "現在地", "今どこ", "進捗", "再開", "引き継", "引継", "どこまで", // 照合
    "latest", "recent", "resume", "continue", "progress", "last time", "left off",
];
/// 印を除いた後に残っても、話題にならない語。
const RECENT_FILLER: &[&str] = &[
    "今", "いま", "次", "次に", "やる", "やること", "状況", "作業", "進ん", "進んだ", "進め", "何", "なに", "なって", "まで", "から", // 照合
    "です", "でした", "ます", "ました", "こと", // 照合
    "next", "now", "status", "work", "where", "we",
    // 英語の問い（V6）：「latest on login」「what's the latest」で話題に残さない語。
    "on", "about", "the", "of", "for", "what", "what's", "is", "are", "was", "did", "do", "done", "doing", "i", "you", "to", "step", "steps",
];

/// 時間で選ぶ問いなら、印と話題にならない語を除いた残り（話題）を返す。空なら話題なし。
pub fn recency(query: &str) -> Option<String> {
    let lower = query.to_lowercase();
    // 英語は語として現れた時だけ（continued_fraction の continue では選ばない）。
    let padded = format!(" {} ", lower.replace(|c: char| c.is_ascii_punctuation() && !matches!(c, '_' | '.' | '-' | '/'), " "));
    if !RECENT_MARKS.iter().any(|m| if m.is_ascii() { padded.contains(&format!(" {m} ")) } else { lower.contains(m) }) {
        return None;
    }
    // 長い語から外す（「今どこまで」を「今どこ」で切って「まで」を残さない）。日本語は語の区切りが揺れるので文字列で外す。
    let mut words: Vec<&str> = RECENT_MARKS.iter().chain(RECENT_FILLER).copied().collect();
    words.sort_by_key(|w| std::cmp::Reverse(w.chars().count()));
    let mut rest = format!(" {lower} ");
    for w in words {
        rest = if w.is_ascii() { rest.replace(&format!(" {w} "), "  ") } else { rest.replace(w, " ") };
    }
    let topic: Vec<String> = query_terms(&rest).into_iter().filter(|t| !RECENT_FILLER.contains(&t.as_str())).collect();
    Some(topic.join(" "))
}

/// 時間で選ぶ問い。話題が無ければ新しく書かれた順、話題があればその候補の中で新しい順。
/// 語（terms）は話題の語だけにする（「続き」を学習語として記憶に付けない）。
fn search_recent(ws: &Workspace, a: &SearchArgs, topic: &str) -> am_store::Result<Ranked> {
    let conn = ws.conn();
    let semantic = Semantic { recent: true, ..Default::default() };
    if topic.is_empty() {
        let ids = query::newest_ids(conn, &a.filter, a.top_k as i64)?;
        let n = ids.len().max(1) as f64;
        let hits = ids
            .into_iter()
            .enumerate()
            .map(|(i, id)| Hit { id, score: round2(1.0 - i as f64 / (2.0 * n)), reasons: vec!["recent".into()], learned: vec![], recall: vec![] })
            .collect();
        return Ok(Ranked { hits, semantic, ..Default::default() });
    }
    // 新しい順に並べ直すので、関連の上位だけで切らずに広く取る（話題の記録が数十件ある作業で、最新が枠外に落ちない）。
    let inner = SearchArgs { query: topic.to_string(), top_k: 200, ..a.clone() };
    let mut r = search_by_content(ws, &inner)?;
    if r.nothing {
        r.hits.truncate(a.top_k);
        return Ok(r);
    }
    // 話題の語を最も多く含む層だけを、新しい順に。「AIちゃん 絵柄」で「AIちゃん」だけの記録を新しさで押し上げない。
    // 他の語に含まれる語（「aiちゃん」の中の「ai」）は数えない。字面で1語も当たらないときは、意味の近い上位の層。
    let words = whole_words(&query_terms(topic));
    let views = query::views(conn, &r.hits.iter().map(|h| h.id.clone()).collect::<Vec<_>>())?;
    let cover = |h: &Hit| {
        views.get(&h.id).map_or(0, |v| {
            let body = format!("{} {} {}", v.topic, v.tags.join(" "), v.content).to_lowercase();
            words.iter().filter(|w| body.contains(w.as_str())).count()
        })
    };
    let file = |h: &Hit| h.reasons.iter().any(|x| x.starts_with("file:"));
    let best = r.hits.iter().map(cover).max().unwrap_or(0);
    r.hits.retain(|h| file(h) || if best > 0 { cover(h) == best } else { h.score >= 0.8 });
    let created = |h: &Hit| views.get(&h.id).map(|v| v.created.clone()).unwrap_or_default();
    r.hits.sort_by(|x, y| created(y).cmp(&created(x)).then(x.id.cmp(&y.id)));
    r.hits.truncate(a.top_k);
    for h in r.hits.iter_mut() {
        h.reasons.push("recent".into());
    }
    r.semantic.recent = true;
    Ok(r)
}

pub fn search(ws: &Workspace, a: &SearchArgs) -> am_store::Result<Ranked> {
    match (a.mode != "semantic").then(|| recency(&a.query)).flatten() {
        Some(topic) => search_recent(ws, a, &topic),
        None => search_by_content(ws, a),
    }
}

fn search_by_content(ws: &Workspace, a: &SearchArgs) -> am_store::Result<Ranked> {
    let terms = query_terms(&a.query);
    let identifiers = if a.mode == "semantic" { vec![] } else { exact_identifiers(&a.query) };
    let mut semantic = Semantic { exact_identifiers: !identifiers.is_empty(), ..Default::default() };
    if a.query.trim().is_empty() {
        return Ok(Ranked { terms, semantic, ..Default::default() });
    }
    let conn = ws.conn();

    // 語彙の候補（v3の searchFTS）。
    let (long, short) = split_long_short(&terms);
    let mut fts = query::fts_candidates(conn, &long, &short, &a.filter)?;
    if !identifiers.is_empty() {
        fts.retain(|r| identifiers.iter().any(|id| identifier_match(&r.body_folded, id)));
    }
    let population = query::population(conn)? as f64;
    let mut short_hits: HashMap<&str, usize> = HashMap::new();
    for row in &fts {
        for t in &short {
            if row.body_folded.contains(t.as_str()) {
                *short_hits.entry(t.as_str()).or_default() += 1;
            }
        }
    }
    for row in fts.iter_mut() {
        let title = row.topic.to_lowercase();
        let matched_long: Vec<&String> = long.iter().filter(|t| row.body_folded.contains(t.as_str())).collect();
        for t in &short {
            if !row.body_folded.contains(t.as_str()) || matched_long.iter().any(|l| l.contains(t.as_str())) {
                continue;
            }
            let n = *short_hits.get(t.as_str()).unwrap_or(&0) as f64;
            let idf = (1.0 + (population - n + 0.5) / (n + 0.5)).ln();
            row.score += idf * if title.contains(t.as_str()) { 2.0 } else { 1.0 };
        }
    }
    fts.sort_by(|x, y| y.score.partial_cmp(&x.score).unwrap_or(std::cmp::Ordering::Equal).then(x.id.cmp(&y.id)));

    // 意味の候補。queryのvectorが作れなければBM25だけで行い、そう表示する。
    let mut qvec: Option<Vec<f32>> = None;
    if a.mode != "bm25" && identifiers.is_empty() {
        match &ws.embedder {
            Some(e) => match e.embed_query(&a.query) {
                Ok(v) => qvec = Some(v),
                Err(err) => semantic.note = Some(tr!("queryのvectorを作れない: {err}", "could not make the query vector: {err}")),
            },
            None => semantic.note = Some(ws.embed_note.clone().unwrap_or_else(|| pick!("embeddingのモデルが無い", "no embedding model").into())),
        }
    }
    semantic.pending = query::count_missing_embeddings(conn, &ws.model_id).unwrap_or(0);
    let mut vec_hits: Vec<(String, f64)> = vec![];
    if let Some(q) = &qvec {
        semantic.used = true;
        for (id, blob) in query::vectors(conn, &ws.model_id, &a.filter)? {
            let v = am_embed::from_blob(&blob);
            if v.len() != q.len() {
                continue;
            }
            let s = am_embed::dot(q, &v) as f64;
            if s > 0.0 {
                vec_hits.push((id, s));
            }
        }
        vec_hits.sort_by(|x, y| y.1.partial_cmp(&x.1).unwrap_or(std::cmp::Ordering::Equal));
    }

    let effective = if qvec.is_some() { a.mode.as_str() } else { "bm25" };
    let mut fused: Vec<(String, f64, Vec<String>)> = match effective {
        "semantic" => vec_hits.iter().map(|(id, s)| (id.clone(), *s, vec!["semantic".to_string()])).collect(),
        "bm25" => fts.iter().map(|r| (r.id.clone(), r.score, vec!["bm25".to_string()])).collect(),
        _ => {
            // 語彙の強さで上位を決め、意味は上限つきの補助にする（v3の hybrid と同じ式）。
            let vs: HashMap<&str, f64> = vec_hits.iter().map(|(id, s)| (id.as_str(), *s)).collect();
            let best_lex = fts.iter().map(|r| r.score).fold(0.0f64, f64::max);
            let best_sem = vec_hits.iter().map(|(_, s)| *s).fold(0.0f64, f64::max);
            let mut m: Vec<(String, f64, Vec<String>)> = vec![];
            let mut seen = std::collections::HashSet::new();
            if best_lex > 0.0 {
                for r in &fts {
                    let cos = vs.get(r.id.as_str()).copied().unwrap_or(0.0).max(0.0);
                    let support = if best_sem > 0.0 { cos / best_sem } else { 0.0 };
                    let score = (r.score / best_lex).max(0.8 * support) + 0.1 * support;
                    let why = if cos > 0.0 { "bm25+semantic" } else { "bm25" };
                    m.push((r.id.clone(), score, vec![why.to_string()]));
                    seen.insert(r.id.clone());
                }
                for (id, s) in &vec_hits {
                    if !seen.contains(id) && *s >= 0.45 {
                        m.push((id.clone(), 0.9 * s, vec!["semantic".to_string()]));
                    }
                }
            } else {
                // ruriでは無関係な問いでもcosineが0.7台になる。最良=1の正規化前に、
                // 全候補の背景から離れたものだけを採る（関連の確定ではない）。
                let floor = semantic_only_floor(&vec_hits);
                for (id, s) in &vec_hits {
                    if *s >= floor {
                        m.push((id.clone(), *s, vec!["semantic".to_string()]));
                    }
                }
                semantic.note = Some(if m.is_empty() {
                    pick!("語彙一致なし。意味の近さも候補全体との差が小さいため採用しなかった", "no word match; meaning-only candidates were not used because they barely stood out from the rest").into()
                } else {
                    pick!("語彙一致なし。意味の近さだけによる候補（内容の一致は未確認）", "no word match; candidates by meaning only (content match not checked)").into()
                });
            }
            m.sort_by(|x, y| y.1.partial_cmp(&x.1).unwrap_or(std::cmp::Ordering::Equal));
            m
        }
    };

    // 正規化（最良を1.0にした相対値）と足切り（retrieval-core の normalizeScores）。
    let raw: Vec<f64> = fused.iter().map(|x| if x.1.is_finite() { x.1 } else { 0.0 }).collect();
    let flip = !raw.is_empty() && raw.iter().all(|v| *v <= 0.0) && raw.iter().any(|v| *v < 0.0);
    let rel: Vec<f64> = raw.iter().map(|v| if flip { -v } else { *v }).collect();
    let max = rel.iter().copied().fold(f64::MIN, f64::max);
    let mut base: Vec<Hit> = if fused.is_empty() || max <= 0.0 {
        if a.min_score > 0.0 {
            vec![]
        } else {
            fused.drain(..).map(|(id, _, reasons)| Hit { id, score: 0.0, reasons, learned: vec![], recall: vec![] }).collect()
        }
    } else {
        fused
            .drain(..)
            .zip(rel)
            .map(|((id, _, reasons), r)| Hit { id, score: round2(r / max), reasons, learned: vec![], recall: vec![] })
            .filter(|h| h.score >= a.min_score)
            .collect()
    };

    // 問いに現れたファイルを取手に持つ記憶。本文や有用性を押しのけない上限付きの手掛かりを足す。
    // 同じファイルの記憶は新しい順（直前の変更の目的が先頭に来る）。表示の条件（履歴・可視性・tags・agent）は通常と同じ。
    let root = ws.root_path().unwrap_or_else(|| std::path::Path::new("."));
    let qualified: Vec<String> = a.query.split(|c: char| c.is_whitespace() || matches!(c, '`' | '"' | '(' | ')' | '「' | '」' | ','))
        .filter_map(|part| match am_anchor::parse::parse(part, root) {
            am_domain::Anchor::File { path, .. } if path.contains('/') && std::path::Path::new(&path).extension().is_some() => Some(fold_path(&path)),
            _ => None,
        }).collect();
    let literal_ids: std::collections::HashSet<String> = if qualified.is_empty() { Default::default() } else {
        let prefix = format!("{}/", fold_path(&root.display().to_string()).trim_end_matches('/'));
        fts.iter().filter(|r| {
            let body = fold_path(&r.body_folded).replace(&prefix, "");
            qualified.iter().any(|path| bounded(&body, path, false))
        }).map(|r| r.id.clone()).collect()
    };
    let mut file_rank: HashMap<String, f64> = HashMap::new();
    let files = file_hits(ws, &a.query)?;
    if !files.is_empty() {
        let allowed: std::collections::HashSet<String> =
            query::eligible_ids(conn, &a.filter, files.iter().map(|f| f.id.clone()).collect())?.into_iter().collect();
        for (i, f) in files.iter().filter(|f| allowed.contains(&f.id)).enumerate() {
            // 取手は手がかりであり、本文・有用性を絶対に上回る別階級にはしない。
            let bonus = if f.full { 0.35 } else { 0.1 };
            file_rank.insert(f.id.clone(), bonus - 0.001 * i as f64);
            let score = if f.full { 1.0 } else { 0.85 };
            let reason = format!("file:{}:{}", f.origin, f.path);
            match base.iter_mut().find(|h| h.id == f.id) {
                Some(h) => {
                    h.score = h.score.max(score);
                    h.reasons.push(reason);
                }
                None => base.push(Hit { id: f.id.clone(), score, reasons: vec![reason], learned: vec![], recall: vec![] }),
            }
        }
    }

    // 問いの語が一つも部屋に出てこないなら「無い」と返す。近いだけの記録を答えのように並べない（V7）。
    let whole = whole_words(&terms);
    let absent = if a.mode == "semantic" { vec![] } else { absent_words(conn, whole.clone(), &fts)? };
    if !whole.is_empty() && absent.len() == whole.len() && file_rank.is_empty() {
        let hits = if identifiers.is_empty() { chosen_before(conn, &terms, &a.filter)? } else { vec![] };
        // 「翻訳会社」が無くても「翻訳」の記録は手掛かりになる。意味の近さだけで選ぶと無関係な記録が並んだ
        // （「髪飾り素材集」で「V7 髪4部と斜め顔の頬」。V7を使わせた codex・antigravity・sonnet がそろって挙げた）。
        let new = |id: &str| !hits.iter().any(|h| h.id == id);
        let mut near: Vec<(String, Option<String>)> = fts
            .iter()
            .filter(|r| new(&r.id))
            .filter_map(|r| terms.iter().filter(|t| r.body_folded.contains(t.as_str())).max_by_key(|t| t.chars().count()).map(|t| (r.id.clone(), Some(t.clone()))))
            .take(3)
            .collect();
        if near.is_empty() {
            let floor = semantic_only_floor(&vec_hits);
            near = vec_hits.iter().filter(|(id, s)| *s >= floor && new(id)).take(3).map(|(id, _)| (id.clone(), None)).collect();
        }
        return Ok(Ranked { hits, terms, semantic, absent, nothing: true, near });
    }
    // 知らせるのは、問いに一語として書かれた語だけ（文の一部をつないだ語は、言い回しの違いで無いことがある）。
    let written = crate::terms::normalize(&a.query);
    let written: std::collections::HashSet<&str> = written.split_whitespace().collect();
    let absent: Vec<String> = absent.into_iter().filter(|w| written.contains(w.as_str())).collect();
    if !identifiers.is_empty() {
        // 識別子だけの問い合わせでは、過去の学習語も文字一致の代わりにはしない。
        let ids: Vec<String> = base.iter().map(|h| h.id.clone()).collect();
        let views = query::views(conn, &ids)?;
        base.retain(|h| views.get(&h.id).is_some_and(|v| {
            let body = format!("{} {} {}", v.topic, v.tags.join(" "), v.content).to_lowercase();
            identifiers.iter().any(|id| identifier_match(&body, id)) || file_rank.contains_key(&h.id)
        }));
    }
    if !qualified.is_empty() {
        // ディレクトリまで指定した照会では、同名ファイルやsemantic/recallだけの別件で枠を埋めない。
        base.retain(|h| file_rank.contains_key(&h.id) || literal_ids.contains(&h.id));
    }
    // 明示された解決関係だけを順位へ反映する。日付や似た文章から勝手に旧版と確定しない。
    let resolved: std::collections::HashSet<String> = {
        let mut st = conn.prepare("SELECT DISTINCT dst FROM relations WHERE kind='resolves'")?;
        let rows = st.query_map([], |r| r.get(0))?;
        rows.collect::<Result<_, _>>()?
    };
    let rank = |h: &Hit| h.score + file_rank.get(&h.id).copied().unwrap_or(0.0) - if resolved.contains(&h.id) { 0.15 } else { 0.0 };
    base.sort_by(|x, y| rank(y).partial_cmp(&rank(x)).unwrap_or(std::cmp::Ordering::Equal).then(x.id.cmp(&y.id)));
    base.truncate(a.top_k);
    Ok(Ranked { hits: base, terms, semantic, absent, ..Default::default() })
}

/// 前にこの語で探して選ばれた記憶（本文にその語が無くても思い出せる）。2件まで。
///
/// V6までは、覚えた語を全ての検索の順位にも足していた。過去の238の問いを流し直すと、足すほど読まれた記録が下がった
/// （MRR 加点なし0.631・×1 0.595・×2 0.493、×1で下がった63・上がった15。examples/replay_search.rs、2026-12-23）ので、本文で当たる問いの順位には使わない（V7）。
fn chosen_before(conn: &rusqlite::Connection, terms: &[String], filter: &Filter) -> am_store::Result<Vec<Hit>> {
    let tags = query::learned_tags(conn, terms)?;
    let strengths = useful::strengths(&tags);
    let recalls = useful::recall_strengths(&tags);
    let ids: std::collections::BTreeSet<String> = strengths.keys().chain(recalls.keys()).cloned().collect();
    let mut hits: Vec<Hit> = query::eligible_ids(conn, filter, ids.into_iter().collect())?
        .into_iter()
        .map(|id| {
            let learned = strengths.get(&id).cloned().unwrap_or_default();
            let recall = recalls.get(&id).cloned().unwrap_or_default();
            let mut reasons: Vec<String> = learned.iter().map(|(t, _)| format!("learned_tag:{t}")).collect();
            reasons.extend(recall.iter().map(|(t, _)| format!("recalled_tag:{t}")));
            Hit { id, score: 0.0, reasons, learned, recall }
        })
        .collect();
    let strongest = |h: &Hit| h.learned.iter().chain(&h.recall).map(|(_, s)| *s).fold(0.0, f64::max);
    hits.sort_by(|x, y| strongest(y).partial_cmp(&strongest(x)).unwrap_or(std::cmp::Ordering::Equal).then(x.id.cmp(&y.id)));
    hits.truncate(2);
    Ok(hits)
}

fn semantic_only_floor(scores: &[(String, f64)]) -> f64 {
    // 少数では背景分布を見積もれない。明示的なsearch_mode=semanticならこの足切りをしない。
    if scores.len() < 8 { return 0.8; }
    let n = scores.len() as f64;
    let mean = scores.iter().map(|(_, s)| s).sum::<f64>() / n;
    let deviation = (scores.iter().map(|(_, s)| (s - mean).powi(2)).sum::<f64>() / n).sqrt();
    (mean + 0.08).max(mean + 2.5 * deviation).max(0.45)
}

/// コード識別子・ファイル名・commitだけを列挙した問い。普通の文章は従来のhybrid。
fn hash_identifier(s: &str) -> bool {
    (7..=40).contains(&s.len()) && s.chars().all(|c| c.is_ascii_hexdigit()) && s.chars().any(|c| c.is_ascii_digit())
}

fn exact_identifiers(query: &str) -> Vec<String> {
    let tokens: Vec<String> = query.split_whitespace().map(|s| s.trim_matches(['`', '"', '\'', ',', '(', ')']).to_lowercase()).collect();
    let structured = |s: &String| {
        let hex = hash_identifier(s);
        let alphanumeric_id = s.chars().any(|c| c.is_ascii_alphabetic()) && s.chars().any(|c| c.is_ascii_digit());
        !s.is_empty() && (hex || alphanumeric_id || (s.chars().any(|c| c.is_ascii_alphabetic()) && s.contains(['_', '.'])))
            && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '/' | '\\' | ':' | '-'))
    };
    if !tokens.is_empty() && tokens.iter().all(structured) { tokens } else { vec![] }
}

fn identifier_match(body: &str, id: &str) -> bool {
    let part = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '.');
    body.match_indices(id).any(|(start, _)| {
        let tail = &body[start + id.len()..];
        // Gitの短縮SHAは完全SHAの先頭にも一致させる。hash途中の偶然の一致は認めない。
        let suffix = if hash_identifier(id) { tail.bytes().take_while(u8::is_ascii_hexdigit).count() } else { 0 };
        body[..start].chars().next_back().is_none_or(|c| !part(c))
            && (suffix == 0 || id.len() + suffix <= 40)
            && tail[suffix..].chars().next().is_none_or(|c| !part(c))
    })
}

#[cfg(test)]
mod tests {
    use super::{bounded, file_query, exact_identifiers, identifier_match, recency};

    #[test]
    fn continuation_questions_choose_by_time_and_keep_only_the_topic() {
        assert_eq!(recency("前回の続き").as_deref(), Some(""));
        assert_eq!(recency("最新の状況").as_deref(), Some(""));
        assert_eq!(recency("今どこまで進んだ 次にやること").as_deref(), Some(""));
        assert_eq!(recency("GMS の続き").as_deref(), Some("gms"));
        assert_eq!(recency("resume where we left off").as_deref(), Some(""));
        assert_eq!(recency("GMの設計 MCL 棚"), None);
        assert_eq!(recency("GRASP_WRONGED OFFER_BAD"), None);
        assert_eq!(recency("continued_fraction progress_bar"), None);
    }

    #[test]
    fn exact_identifier_queries_do_not_include_natural_language_or_substrings() {
        assert_eq!(exact_identifiers("qzxwv9876nonexistent5432"), vec!["qzxwv9876nonexistent5432"]);
        assert_eq!(exact_identifiers("GRASP_WRONGED OFFER_BAD"), vec!["grasp_wronged", "offer_bad"]);
        assert_eq!(exact_identifiers("`move.GRASP_GOOD`"), vec!["move.grasp_good"]);
        assert_eq!(exact_identifiers("4f9857a2"), vec!["4f9857a2"]);
        for q in ["GM 設計", "offer_bad の変更理由", "version 1.2", "ANTmemory", "", "how to save"] {
            assert!(exact_identifiers(q).is_empty(), "{q}");
        }
        assert!(identifier_match("実装:offer_bad（提案）", "offer_bad"));
        assert!(!identifier_match("offer_badly", "offer_bad"));
        assert!(!identifier_match("xoffer_bad", "offer_bad"));
        assert!(identifier_match(&format!("commit 4f9857a2{}", "a".repeat(32)), "4f9857a2"));
        assert!(!identifier_match(&format!("commit 4f9857a2{}", "a".repeat(33)), "4f9857a2"));
        assert!(!identifier_match("a4f9857a2abcdef", "4f9857a2"));
        assert!(!identifier_match("4f9857a2not_a_hash", "4f9857a2"));
    }

    #[test]
    fn ordinary_words_do_not_trigger_an_anchor_scan() {
        for query in ["antmemory", "workspace semantic", "version 1.2", "普通の日本語の問い"] {
            assert!(!file_query(query), "{query}");
        }
        for query in ["src/lib.rs", "lib.rs の変更理由", "readme", ".gitignore", "docs/意見箱/README.md"] {
            assert!(file_query(query), "{query}");
        }
    }

    #[test]
    fn file_names_match_only_on_name_boundaries() {
        assert!(bounded("src/engine_core.rs", "src/engine_core.rs", false));
        assert!(bounded("`src/engine_core.rs`を誰が変えた", "src/engine_core.rs", false));
        assert!(bounded("engine_core.rs の変更理由", "engine_core.rs", true));
        assert!(bounded("直したのは engine_core.rs.", "engine_core.rs", true), "文末の句点");
        assert!(!bounded("src/engine_core.rs", "core.rs", true), "名前の一部");
        assert!(!bounded("engine_core.rs.bak", "engine_core.rs", true), "別の拡張子");
        assert!(!bounded("src/engine_core.rs/x", "src/engine_core.rs", false), "ディレクトリの一部");
        assert!(!bounded("old/src/engine_core.rs", "src/engine_core.rs", false), "別の場所の同じ相対パス");
        assert!(bounded("old/src/engine_core.rs", "engine_core.rs", true), "ファイル名だけなら、どの場所でも");
    }
}
