//! 検索（search_context）。順位は `crate::search`、ここは表示と予算、検索の記録。

use super::*;

pub(super) fn prefix() -> &'static str {
    pick!("保存記録の抜粋（全文: read_context）。", "Excerpts of saved records (full text: read_context).")
}

pub(super) struct Entry {
    id: String,
    heading: String,
    block: String,
    status_line: String,
    revision: Option<String>,
}

pub(super) fn revision(query: &str, full: bool, limit: usize, v: &MemoryView, score: f64, place: Option<&str>) -> String {
    use sha2::Digest;
    let key = json!({"view": 6, "query": query, "full": full, "limit": limit, "id": v.id, "hash": v.content_hash,
        "status": v.status, "visibility": v.visibility, "current": v.current, "score": score, "place": place,
        "tags": v.tags, "updated": v.updated, "source": v.source_ref});
    hex::encode(sha2::Sha256::digest(key.to_string().as_bytes()))[..16].to_string()
}


pub(super) fn search_context(ws: &mut Workspace, s: &mut Session, a: &A) -> R {
    let query_s = a.s("query")?.unwrap_or_default();
    let top_k = a.int("top_k", 1, 20)?.or(a.int("limit", 1, 20)?).unwrap_or(4) as usize;
    let min_score = a.n("min_score")?.unwrap_or(0.1);
    let mode = a.one_of("search_mode", &["hybrid", "bm25", "semantic"])?.unwrap_or_else(|| "hybrid".into());
    let full = a.b("full_content")?.unwrap_or(false);
    let budget = a.int("token_budget", 50, 1_000_000)?.unwrap_or(if full { crate::render::budget::SEARCH_FULL } else { crate::render::budget::SEARCH } as i64) as usize;
    let known: Option<serde_json::Map<String, Value>> = match a.raw("known_revisions") {
        None => None,
        Some(Value::Object(m)) => Some(m.clone()),
        Some(_) => return Err(pick!("known_revisions は {id: revision} の形で渡してください", "Pass known_revisions as {id: revision}").into()),
    };
    let not_relevant = a.strs("not_relevant")?.unwrap_or_default();
    let level = s.level(ws);
    let focus_changed = set_focus(ws, s, a.s("goal")?)?;
    let fresh = a.b("fresh")?.unwrap_or(false) || focus_changed;
    if fresh {
        s.memory_held.clear();
    }
    let auto_known = level == Level::C2 && known.is_none() && !fresh;
    // 普段は本文中心の短い表示。札の全体・連携段階・search_id・取手の追跡の詳細は verbose のときだけ。
    let verbose = a.b("verbose")?.unwrap_or(false);

    // 直前に読んだが辿らず使わず、すぐ言い換えた検索（C1/C2）。この検索を記録する前に見る。
    let reform = useful::reformulated(ws, s, level, &crate::terms::query_terms(&query_s));

    let args = SearchArgs {
        query: query_s.clone(),
        filter: Filter {
            agent: a.s("agent")?,
            tags: a.strs("tags")?.unwrap_or_default(),
            include_history: a.b("include_history")?.unwrap_or(false),
            include_hidden: a.b("include_hidden")?.unwrap_or(false),
        },
        top_k,
        min_score,
        mode,
    };
    let ranked = search::search(ws, &args).map_err(err)?;
    let ids: Vec<String> = ranked.hits.iter().map(|h| h.id.clone()).collect();
    let views = query::views(ws.conn(), &ids).map_err(err)?;

    let search_id = format!("s{}", new_id(&query_s));
    let mut entries: Vec<Entry> = vec![];
    for (i, h) in ranked.hits.iter().enumerate() {
        let Some(v) = views.get(&h.id) else { continue };
        // 「続き・最新」の問いでは、何が新しく起きたかの並びを先に見せる（抜粋を短くして件数を残す）。
        let limit = match (ranked.semantic.recent, i) { (true, 0) => 500, (true, _) => 100, (false, 0) => 300, (false, _) => 220 };
        // 現物は保持版の判定より先に見直す。移動・消失は表示の版に入れ、保持版があっても隠さない（E3）。
        let anchors = query::anchors_of(ws.conn(), &h.id).map_err(err)?;
        let place = if verbose {
            anchorview::line(ws, &anchors, 3).map(|l| tr!("**取手:** {l}", "**Handles:** {l}"))
        } else {
            anchorview::short_line(ws, &anchors, 2).map(|l| tr!("**現物:** {l}", "**Files:** {l}"))
        };
        let state_flags = flags(ws, v);
        // 後の記録が増えたら、保持版があっても見せ直す（版に含める）。
        let later = later_line(ws, v);
        let rev = revision(
            &query_s,
            full,
            limit,
            v,
            h.score,
            Some(&format!("{verbose}:{}{}{}", place.as_deref().unwrap_or(""), state_flags, later.as_deref().unwrap_or(""))),
        );
        let later = later.as_deref().unwrap_or("");
        let heading = if verbose {
            format!("### [relative_score: {}] {}{state_flags}{later}", fmt_score(h.score), short(&v.topic, 80))
        } else {
            format!("### {}{state_flags}{later}", short(&v.topic, 80))
        };
        // 誰が書いたかは普段の表示にも出す（他のAgentの変更の目的を辿るときの最初の手がかり）。
        let mut meta = if verbose { meta_line(v) } else { format!("{} {}", date(v), v.author) };
        // 問いのファイルを取手に持つことで出た記録は、その経緯だけを短く添える（パスは現物の行に出る）。
        if let Some((origin, path)) = h.reasons.iter().find_map(|r| r.strip_prefix("file:")).and_then(|r| r.split_once(':')) {
            let how = match origin {
                "touched" => pick!("記録の前にこのファイルを編集", "edited this file before the record"),
                "inherited" => pick!("旧版の取手を継承", "handle inherited from the old version"),
                "source_ref" => pick!("出典", "source"),
                "mentioned" => pick!("本文で参照", "mentioned in the text"),
                "reported_commit" => pick!("本文のcommitが変更（編集者は未照合）", "changed by a commit named in the text (editor not checked)"),
                _ => pick!("取手", "handle"),
            };
            let exact = query_s.replace('\\', "/").to_lowercase().contains(&path.replace('\\', "/").to_lowercase());
            meta.push_str(&if exact { tr!(" | **一致:** {how}", " | **Match:** {how}") } else { tr!(" | **一致:** {how} `{path}`", " | **Match:** {how} `{path}`") });
        }
        // idは正本のまま。readの参照は、選んだ検索を接続の寿命に依存せず運ぶ。
        let read_ref = if query_s.trim().is_empty() { h.id.clone() } else { format!("{}@{search_id}", h.id) };
        meta.push_str(&format!(" | **read:** `{read_ref}`"));
        if let Some(src) = source_line(ws, v, &anchors) {
            meta.push_str(&format!(" | {src}"));
        }
        // 予算で本文を省いた参照に使う行。完全な表示の版は載せない（E1：未提示の本文を保持済みにさせない）。
        let status_line = meta.clone();
        if known.is_some() {
            meta.push_str(&format!(" | **revision:** `{rev}`"));
        }
        if (!fresh && known.as_ref().and_then(|k| k.get(&h.id)).and_then(|x| x.as_str()) == Some(rev.as_str()))
            || (auto_known && s.memory_held.get(&h.id) == Some(&rev))
        {
            entries.push(Entry {
                id: h.id.clone(),
                heading: heading.clone(),
                block: format!("UNCHANGED id=`{}` read=`{read_ref}`", h.id),
                status_line,
                revision: Some(rev),
            });
            continue;
        }
        let mut lines = vec![heading.clone(), meta];
        if let Some(l) = place {
            lines.push(l);
        }
        if verbose {
            if let Some(l) = learned_line(&h.learned) {
                lines.push(l);
            }
        }
        if h.score == 0.0 && h.reasons.iter().any(|r| r.starts_with("learned_tag:") || r.starts_with("recalled_tag:")) {
            let words: Vec<&str> = h.recall.iter().chain(h.learned.iter()).map(|(t, _)| t.as_str()).take(3).collect();
            lines.push(tr!("**理由:** 前にこの語（{}）で探して選ばれた記憶（本文には無い語）", "**Why:** chosen before in searches with these words ({}) (not in the text)", words.join(pick!("・", ", "))));
        }
        let body = if full {
            v.content.clone()
        } else {
            // 時間で選んだ問いでは「続き」等の語で抜粋を選ばない（話題の語だけ、無ければ冒頭）。
            let excerpt_query = if ranked.semantic.recent { ranked.terms.join(" ") } else { query_s.clone() };
            let e = query_excerpts(&v.content, &excerpt_query, limit);
            if e.complete {
                v.content.clone()
            } else {
                let t = Utf16Text::new(&v.content);
                tr!("抜粋 {}", "excerpt {}", e.ranges.iter().map(|(x, y)| format!("[{x}:{y}] {}", t.slice(*x, *y))).collect::<Vec<_>>().join("\n"))
            }
        };
        lines.push(body);
        entries.push(Entry { id: h.id.clone(), heading, block: lines.join("\n"), status_line, revision: Some(rev) });
    }

    // 末尾（必ず付ける）と別枠（入れば付ける）を先に作り、応答全体で予算を判定する（R1）。
    let sem = if ranked.semantic.used {
        if ranked.semantic.pending > 0 {
            tr!("semantic=ok（vector未計算 semantic_pending={}）", "semantic=ok (vectors not computed yet: semantic_pending={})", ranked.semantic.pending)
        } else {
            "semantic=ok".into()
        }
    } else if ranked.semantic.recent {
        pick!("semantic=off（新しく書かれた順）", "semantic=off (newest first)").into()
    } else if ranked.semantic.exact_identifiers {
        pick!("semantic=off（識別子は文字一致・取手で検索）", "semantic=off (identifiers matched by text and handles)").into()
    } else if args.mode == "bm25" {
        "semantic=off".into()
    } else {
        tr!("semantic=unavailable（{}）BM25だけで検索", "semantic=unavailable ({}); searched with BM25 only", ranked.semantic.note.clone().unwrap_or_default())
    };
    let focus_note = s.focus.clone().map(|f| tr!(" 焦点:{f}", " focus:{f}")).unwrap_or_default();
    // 時間で選んだことは常に示す（関連度の順と取り違えない）。
    let recent_note = match (ranked.semantic.recent, ranked.terms.is_empty()) {
        (false, _) => String::new(),
        (true, true) => pick!("\n\n(「続き・最新」の問いとして、新しく書かれた順。内容が続きかは未判定。話題の語を足すとその中で新しい順)", "\n\n(Read as a \"latest / continue\" query: newest first. Whether the content continues is not judged. Add topic words to get the newest within that topic)").into(),
        (true, false) => tr!("\n\n(「続き・最新」の問いとして、「{}」に当たる候補を新しく書かれた順。内容が続きかは未判定)", "\n\n(Read as a \"latest / continue\" query: records matching \"{}\", newest first. Whether the content continues is not judged)", ranked.terms.join(" ")),
    };
    let semantic_note = if ranked.semantic.used { ranked.semantic.note.as_ref().map(|n| format!("\n\n({n})")).unwrap_or_default() } else { String::new() };
    let status = recent_note + &semantic_note + &if verbose {
        tr!("\n\n(search_id={search_id} 連携:{}{focus_note} {sem})", "\n\n(search_id={search_id} link:{}{focus_note} {sem})", level.as_str())
    } else if !ranked.semantic.used && !ranked.semantic.exact_identifiers && !ranked.semantic.recent && args.mode != "bm25" {
        tr!("\n\n(意味の近さでは探していない：{})", "\n\n(not searched by meaning: {})", ranked.semantic.note.clone().unwrap_or_default())
    } else {
        String::new()
    };
    // 別枠（§6.6）：以前この問いで開かれた記憶。開かれた数と使われた数を分けて出す。
    let mut past_block = String::new();
    if std::env::var("ANT_MEMORY_PAST_READS").as_deref() != Ok("off") && !query_s.trim().is_empty() {
        let past = query::past_reads_for_terms(ws.conn(), &ranked.terms, 10).map_err(err)?;
        // 通常枠と同じ条件（可視性・履歴・tags・agent）を通ったものだけ（E4）。
        let allowed: HashSet<String> =
            query::eligible_ids(ws.conn(), &args.filter, past.iter().map(|p| p.0.clone()).collect()).map_err(err)?.into_iter().collect();
        let past: Vec<_> = past.into_iter().filter(|p| allowed.contains(&p.0)).collect();
        let ranked_ids: HashSet<&String> = ids.iter().collect();
        let head = pick!("\n\n以前この問いで開かれた記憶（利用の証明ではない）:\n", "\n\nRecords opened before for this query (not proof of use):\n");
        let cap = (budget as f64 * 0.15) as usize;
        let mut lines: Vec<String> = vec![];
        for (mid, q, opened, used) in past.into_iter().filter(|p| !ranked_ids.contains(&p.0)).take(3) {
            let Some(v) = query::view(ws.conn(), &mid).map_err(err)? else {
                continue;
            };
            let l = if verbose {
                tr!("- {mid} {} 開かれた:{opened} / 使われた:{used}（{q}） status={}", "- {mid} {} opened:{opened} / used:{used} ({q}) status={}", short(&v.topic, 60), v.status)
            } else {
                format!("- `{mid}` {}{}", short(&v.topic, 60), flags(ws, &v))
            };
            let trial = format!("{head}{}", [lines.clone(), vec![l.clone()]].concat().join("\n"));
            if estimate_tokens(&trial) > cap {
                break;
            }
            lines.push(l);
        }
        if !lines.is_empty() {
            past_block = format!("{head}{}", lines.join("\n"));
        }
    }

    // 問いの語が部屋に無いことを先に言う（V7）。部屋は書かれた物しか知らないので、次に見る所も添える。
    let quoted = |w: &[String]| w.iter().take(6).map(|w| tr!("「{}」", "\"{}\"", short(w, 30))).collect::<Vec<_>>().join(pick!("", ", "));
    let nothing = if ranked.nothing {
        let mut t = tr!("この部屋の記録に{}は出てこない。部屋は書かれた物しか知らない。ファイルと git も見る。", "No record in this room mentions {}. The room only knows what was written in it; check the files and git too.", quoted(&ranked.absent));
        let near = query::views(ws.conn(), &ranked.near.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>()).map_err(err)?;
        let lines: Vec<String> = ranked
            .near
            .iter()
            .filter_map(|(id, word)| near.get(id).map(|v| (v, word)))
            .map(|(v, word)| {
                let why = word.as_ref().map(|w| tr!("（「{w}」）", " (\"{w}\")")).unwrap_or_default();
                format!("- `{}` {} {}{why}", v.id, date(v), short(&v.topic, 60))
            })
            .collect();
        if !lines.is_empty() {
            let head = if ranked.near.iter().any(|(_, w)| w.is_some()) {
                pick!("語の一部が出てくる記録（関係は未確認）:", "Records that mention part of the words (not checked):")
            } else {
                pick!("意味が近いかもしれない記録（語は一致しない・未確認）:", "Records that may be close in meaning (no word matches; not checked):")
            };
            t.push_str(&format!("\n{head}\n{}", lines.join("\n")));
        }
        Some(t)
    } else {
        None
    };
    let absent_note = match (&nothing, ranked.absent.is_empty()) {
        (Some(t), _) if !entries.is_empty() => format!("\n\n({t})"),
        (None, false) => tr!("\n\n(この部屋の記録に出てこない語: {})", "\n\n(Words no record in this room mentions: {})", quoted(&ranked.absent)),
        _ => String::new(),
    };
    let status = absent_note + &status;

    let heading = if full { pick!("保存記録（Raw）", "Saved records (Raw)").to_string() } else { prefix().to_string() };
    let footer = goals::summary(ws, s).map_err(err)?;
    // 同じ末尾を出していれば繰り返さない（V6はC2だけ）。末尾は部屋の見出しと入口で、案内を会話に入れないclientのために付けている。
    // V7で3つのモデル（codex・antigravity・hermes、どれもC0）に使わせると、3つとも「検索のたびに同じ行が付くのが余計」と挙げた。
    // 入室（show_board）・圧縮・clear、作業先・札・貼り紙の変化で行が変われば、また出す。
    let repeat = !fresh && s.footer_shown.as_deref() == Some(footer.as_str());
    let slogans = if budget >= 300 && !footer.is_empty() && !repeat { format!("\n\n{footer}") } else { String::new() };
    let join = |sel: &[&Entry], partial: usize, past: &str| {
        let body = if entries.is_empty() {
            nothing.clone().unwrap_or_else(|| "No matching chunks found.".to_string())
        } else {
            sel.iter().map(|e| e.block.clone()).collect::<Vec<_>>().join("\n\n---\n\n")
        };
        let mut notes = vec![];
        if sel.len() < entries.len() || partial > 0 {
            notes.push(tr!("token_budgetにより本文/後続を省略（{}件）。Rawはread_context", "Text/follow-ups omitted by token_budget ({}). Raw: read_context", entries.len() - sel.len() + partial));
        }
        let foot = if notes.is_empty() { String::new() } else { format!("\n\n({})", notes.join(pick!("。", ". "))) };
        format!("{heading}\n\n{body}{foot}{past}{status}{slogans}")
    };
    let all: Vec<&Entry> = entries.iter().collect();
    // 予算の中で、通常の結果を先に取る。別枠は、通常の結果を1件以上残せるときだけ付ける。
    let fit = |past: &str| -> Option<(String, Vec<String>)> {
        let b = budget;
        let mut kept: Vec<&Entry> = vec![];
        for e in &entries {
            let mut trial = kept.clone();
            trial.push(e);
            if estimate_tokens(&join(&trial, 0, past)) <= b {
                kept = trial;
            } else {
                break;
            }
        }
        if kept.is_empty() && !entries.is_empty() {
            let e = &entries[0];
            let reference = Entry {
                id: e.id.clone(),
                heading: e.heading.clone(),
                block: tr!("{}\n{}\nmetadata/本文省略。read_contextでRawを取得", "{}\n{}\nmetadata/text omitted. Get the Raw with read_context", e.heading, e.status_line),
                status_line: String::new(),
                revision: None,
            };
            let t = join(&[&reference], 1, past);
            return (estimate_tokens(&t) <= b).then(|| (t, vec![e.id.clone()]));
        }
        let t = join(&kept, 0, past);
        (estimate_tokens(&t) <= b).then(|| (t, kept.iter().map(|e| e.id.clone()).collect()))
    };
    let (mut text, returned): (String, Vec<String>) = if estimate_tokens(&join(&all, 0, &past_block)) > budget {
        match fit("") {
            Some((mut t, r)) => {
                if estimate_tokens(&format!("{t}{past_block}")) <= budget {
                    t.push_str(&past_block);
                }
                (t, r)
            }
            None => {
                // 見出しと末尾だけでも入らない。札の節は返していないので、保持版も確定しない。
                let first = entries.first().map(|e| e.id.clone());
                let t = match &first {
                    Some(id) => tr!("BUDGET_TOO_SMALL: read_context(id=\"{id}@{search_id}\")。札は show_goals", "BUDGET_TOO_SMALL: read_context(id=\"{id}@{search_id}\"). Cards: show_goals"),
                    None => tr!("BUDGET_TOO_SMALL: 札は show_goals (search_id={search_id})", "BUDGET_TOO_SMALL: cards: show_goals (search_id={search_id})"),
                };
                (t, first.into_iter().collect())
            }
        }
    } else {
        (join(&all, 0, &past_block), entries.iter().map(|e| e.id.clone()).collect())
    };

    // 検索を記録する（返したものだけ）。この後の読取り・使用はこのidに結び付く。
    let results: Vec<(String, f64, Vec<String>)> =
        ranked.hits.iter().filter(|h| returned.contains(&h.id)).map(|h| (h.id.clone(), h.score, h.reasons.clone())).collect();
    let cx = s.apply_ctx();
    let gen = s.gen_seen;
    if !query_s.trim().is_empty() {
        let _recorded = ws
            .apply(
                &cx,
                Command::RecordSearch(SearchRecord {
                    search_id: search_id.clone(),
                    query_raw: query_s.clone(),
                    query_terms: ranked.terms.clone(),
                    gen,
                    focus_goal: s.focus.clone(),
                    results,
                }),
            )
            .map_err(err)?;
    }
    let mut uses: Vec<UseRecord> = reform;
    for id in &not_relevant {
        uses.push(UseRecord {
            memory_id: id.clone(),
            kind: "rejected".into(),
            weight: useful::W_REJECTED,
            search_id: Some(search_id.clone()),
            scope_key: s.scope_key(),
            terms: ranked.terms.clone(),
        });
    }
    if !uses.is_empty() {
        let _u = ws.apply(&cx, Command::RecordUses(uses)).map_err(err)?;
    }
    // 検索本文が先。補助表示は残り枠に入り、実際に返すときだけ保持する。
    let cap = budget;
    let room = cap.saturating_sub(estimate_tokens(&text) + 2);
    if room >= 50 {
        let section = goals::section(ws, s, level, fresh, room.saturating_sub(80), !verbose).map_err(err)?;
        if !section.text.is_empty() && !section.text.contains(pick!("変化なし", "no change")) && estimate_tokens(&format!("{text}\n\n{}", section.text)) <= cap {
            text.push_str(&format!("\n\n{}", section.text));
            let _shown = section.commit(s);
        }
    }
    if !slogans.is_empty() && text.contains(&slogans) {
        s.footer_shown = Some(footer);
    }
    if level == Level::C2 {
        if s.memory_held.len() > 256 {
            s.memory_held.clear();
        }
        for e in &entries {
            // 参照だけ・予算落ち・失敗では既読にしない。
            if returned.contains(&e.id) && text.contains(&e.block) {
                if let Some(rev) = &e.revision {
                    s.memory_held.insert(e.id.clone(), rev.clone());
                }
            }
        }
    }
    Ok(text)
}

pub(super) fn fmt_score(x: f64) -> String {
    if x.fract() == 0.0 {
        format!("{}", x as i64)
    } else {
        format!("{x}")
    }
}

// ─── 読取り ─────────────────────────────────────────────────────────────────
