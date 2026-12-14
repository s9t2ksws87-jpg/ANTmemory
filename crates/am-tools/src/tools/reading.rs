//! 読取り（read_context・list_context・get_context_history）。Rawと取手、関連する記録を返す。

use super::*;

pub(super) fn anchor_page(ws: &mut Workspace, id: &str, offset: usize, limit: usize, budget: usize) -> R {
    let anchors = query::anchors_of(ws.conn(), id).map_err(err)?;
    let mut lines = vec![tr!("`{id}` の取手（全{}件）。本文: read_context(id=\"{id}\")", "Handles of `{id}` ({} in all). Body: read_context(id=\"{id}\")", anchors.len())];
    let tail = |next| if next < anchors.len() {
        tr!("続き: read_context(id=\"{id}\", anchor_offset={next}, anchor_limit={limit}, token_budget={budget})", "More: read_context(id=\"{id}\", anchor_offset={next}, anchor_limit={limit}, token_budget={budget})")
    } else { pick!("取手の末尾", "End of handles").into() };
    let mut next = offset.min(anchors.len());
    for a in anchors.iter().skip(offset).take(limit) {
        let seen = anchorview::observe(ws, a);
        let line = tr!("- [{}] {} {}（{}）", "- [{}] {} {} ({})", a.ord, seen.label, a.segment, a.origin);
        let candidate = format!("{}\n{line}\n{}", lines.join("\n"), tail(next + 1));
        if estimate_tokens(&candidate) > budget { break; }
        lines.push(line);
        next += 1;
    }
    if next == offset && next < anchors.len() {
        return Ok(crate::render::bounded_message(&tr!("取手が予算に収まりません。read_context(id=\"{id}\", anchor_offset={offset}, token_budget={})", "The handles do not fit the budget. read_context(id=\"{id}\", anchor_offset={offset}, token_budget={})", budget.saturating_mul(2)), budget));
    }
    lines.push(tail(next));
    Ok(lines.join("\n"))
}

pub(super) fn read_context(ws: &mut Workspace, s: &mut Session, a: &A) -> R {
    let supplied = a.req("id")?;
    let (id, embedded_via) = supplied.split_once('@').map(|(id, sid)| (id.to_string(), Some(sid.to_string()))).unwrap_or_else(|| (supplied.clone(), None));
    let via_arg = a.s("via")?;
    if embedded_via.is_some() && via_arg.is_some() && embedded_via != via_arg {
        return Err(pick!("read参照とviaの検索が違います。検索結果のread参照だけをidに渡してください", "The read reference and via name different searches. Pass only the read reference from the search result as id").into());
    }
    let via = embedded_via.or(via_arg);
    let verdict = a.one_of("verdict", &["useful", "not_relevant"])?;
    let verbose = a.b("verbose")?.unwrap_or(false);
    let start = a.int("start", 0, i64::MAX)?.map(|x| x as usize);
    let around = a.int("around", 0, i64::MAX)?.map(|x| x as usize);
    let length = a.int("length", 1, 1_000_000)?.map(|x| x as usize);
    if start.is_some() && around.is_some() {
        return Err(pick!("start と around はどちらか一つ", "Pass either start or around, not both").into());
    }
    let read_budget = a.int("token_budget", 100, 1_000_000)?.map(|x| x as usize);
    let anchor_offset = a.int("anchor_offset", 0, i64::MAX)?.map(|x| x as usize);
    let anchor_limit = a.int("anchor_limit", 1, 50)?.unwrap_or(12) as usize;
    let Some(v) = query::view(ws.conn(), &id).map_err(err)? else {
        return Ok(format!("No chunk found with id `{id}`."));
    };
    if let Some(offset) = anchor_offset {
        if start.is_some() || around.is_some() || length.is_some() || verdict.is_some() {
            return Err(pick!("anchor_offsetは取手専用のページです。本文の範囲・verdictとは別に指定してください", "anchor_offset pages the handles only. Pass the body range and verdict in a separate call").into());
        }
        return anchor_page(ws, &id, offset, anchor_limit, read_budget.unwrap_or(crate::render::budget::ANCHORS));
    }
    let (search_id, link) = useful::link_read(ws, s, &id, via.as_deref());
    let cx = s.apply_ctx();
    let gen = s.gen_seen;
    let _r = ws.apply(&cx, Command::RecordRead(ReadRecord { memory_id: id.clone(), search_id: search_id.clone(), link: link.into(), gen })).map_err(err)?;
    // 検索から選んで読んだ：その検索の語を「思い出す語」にする（どの検索か曖昧なら付けない）。
    // 読んで「この問いに無関係」と言ったものは、選んだことにしない（その語で呼び戻さない）。
    let rejected = verdict.as_deref() == Some("not_relevant");
    if let (false, Some(sid), "explicit" | "inferred" | "inferred_conn") = (rejected, &search_id, link) {
        let u = useful::make_use(ws, s, &id, useful::KIND_RECALLED, useful::W_RECALLED, Some(sid.clone()));
        if !u.terms.is_empty() {
            let _u = ws.apply(&cx, Command::RecordUses(vec![u])).map_err(err)?;
        }
    }
    if let Some(vd) = &verdict {
        let (kind, w) = if vd == "useful" { ("cited", useful::W_CITED) } else { ("rejected", useful::W_REJECTED) };
        let u = useful::make_use(ws, s, &id, kind, w, search_id.clone());
        let _u = ws.apply(&cx, Command::RecordUses(vec![u])).map_err(err)?;
    }
    let mut header = vec![
        format!("## {}{}", short(&v.topic, 100), flags(ws, &v)),
        format!("**id:** `{}` | **status:** {} | **visibility:** {} | **current:** {}", v.id, v.status, v.visibility, if v.current { "yes" } else { "no" }),
        format!(
            "**agent:** {} | **tags:** {} | **importance:** {} | **created:** {} | **updated:** {}",
            v.author,
            v.tags.join(", "),
            v.importance,
            v.created,
            v.updated
        ),
    ];
    if !verbose {
        header.truncate(1);
        header.push(format!("{} · {} · `{}`", date(&v), v.author, id));
    }
    let anchors = query::anchors_of(ws.conn(), &id).map_err(err)?;
    if let Some(src) = source_line(ws, &v, &anchors) {
        header.push(src);
    }
    if let Some(env) = query::recorded_env(ws.conn(), &id).map_err(err)?.filter(|_| verbose) {
        let g = &env["git"];
        let at = match (g["head"].as_str(), g["branch"].as_str()) {
            (Some(h), Some(b)) => tr!("HEAD {}（{b}）", "HEAD {} ({b})", &h[..h.len().min(7)]),
            (Some(h), None) => format!("HEAD {}", &h[..h.len().min(7)]),
            _ => pick!("gitの外", "outside git").to_string(),
        };
        let dirty = if g["dirty"].as_bool() == Some(true) { tr!("・未commitの変更 {}件", " · {} uncommitted changes", g["changed"]) } else { String::new() };
        header.push(tr!("**記録時:** {} {at}{dirty}", "**Recorded in:** {} {at}{dirty}", env["workspace"].as_str().unwrap_or("")));
    }
    if let Some(succ) = related(ws, &id, "supersedes") {
        header.push(tr!("**後継:** `{succ}`（この本文は履歴。現在の指示として適用しない）", "**Replaced by:** `{succ}` (this text is history; do not apply it as current)"));
    }
    if !anchors.is_empty() {
        let mut lines = vec![pick!("**取手（今の現物を再観測）:**", "**Handles (re-checked against the files now):**").to_string()];
        let max_anchors = if verbose { 12 } else { 3 };
        // 明示した取手とsource_refが同じ場所を指すことがある。同じ場所は1行だけ（検索の現物行と同じ扱い）。
        let mut shown = HashSet::new();
        let mut next = 0;
        for an in &anchors {
            if shown.len() >= max_anchors {
                break;
            }
            next += 1;
            if !shown.insert(an.segment.clone()) {
                continue;
            }
            let seen = anchorview::observe(ws, an);
            let tag = match an.origin.as_str() {
                "touched" => pick!("（この記録の前に編集）", " (edited before this record)"),
                "inherited" => pick!("（旧版から継承）", " (inherited from the old version)"),
                _ => "",
            };
            lines.push(format!("- {} {}{tag}", seen.label, an.segment));
            if let Some((p, loc)) = &seen.excerpt_from.as_ref().filter(|_| verbose && seen.span_same) {
                if let Some(ex) = anchorview::excerpt(ws, p, loc.as_deref(), 240) {
                    lines.push(tr!("  今の該当箇所 {ex}", "  now at {ex}"));
                }
            }
        }
        if anchors.len() > next {
            lines.push(tr!("- ほか{}件。続き: read_context(id=\"{id}\", anchor_offset={next})", "- {} more. More: read_context(id=\"{id}\", anchor_offset={next})", anchors.len() - next));
        }
        header.push(lines.join("\n"));
    }
    if verbose {
        let ev = query::learned_tags_for_memory(ws.conn(), &id).map_err(err)?;
        let learned = useful::strengths(&ev);
        if let Some(l) = learned.get(&id).and_then(|l| learned_line(l)) {
            header.push(l);
        }
        if let Some(r) = useful::recall_strengths(&ev).get(&id).filter(|r| !r.is_empty()) {
            let words = r.iter().take(6).map(|(t, _)| format!("#{t}")).collect::<Vec<_>>().join(" ");
            header.push(tr!("**思い出す語:** {words}（この語で探して選ばれた実績。tagsとは別に自動で付く）", "**Recall words:** {words} (searches with these words chose this record; added automatically, apart from tags)"));
        }
        let link_note = match (&search_id, link) {
            (Some(sid), l) => tr!("**読取り:** 検索 {sid} から（{l}）", "**Read:** from search {sid} ({l})"),
            (None, _) => pick!("**読取り:** 検索を経ない直接の読取り", "**Read:** directly, not from a search").into(),
        };
        header.push(link_note);
    }
    let observations = observations(ws, &v);
    if !observations.is_empty() {
        header.push(tr!("**再観測（元の本文は保持・全体の解決とは別）:**\n{}", "**Re-observations (the original text is kept; not a resolution of the whole):**\n{}", observations.iter().map(|o| format!("- {}", observation_line(o, 160))).collect::<Vec<_>>().join("\n")));
        header.push(tr!("関連の全履歴: read_context(id=\"{id}\", history=true)", "Full history: read_context(id=\"{id}\", history=true)"));
    }
    let later = later_lines(ws, &v, 3, 60);
    if !later.is_empty() {
        header.push(tr!("**後の記録（同じ現物を取手に持つ・新しい順。続きか置換かは未判定）:**\n{}", "**Later records (same files as handles, newest first; whether they continue or replace this is not judged):**\n{}", later.iter().map(|l| format!("- {l}")).collect::<Vec<_>>().join("\n")));
    }
    let raw = Utf16Text::new(&v.content);
    let ranged = start.is_some() || around.is_some() || length.is_some() || read_budget.is_some();
    if !ranged {
        return Ok(format!("{}\n\n{}", header.join("\n"), v.content));
    }
    let from = raw.boundary(start.unwrap_or_else(|| around.unwrap_or(0).saturating_sub(length.unwrap_or(600) / 2)));
    let to = if read_budget.is_some() && length.is_none() && around.is_none() { raw.len() } else { raw.boundary(from.saturating_add(length.unwrap_or(600))) };
    // Rawと続きの位置を先に確保し、題名・日付・詳細なflagsは予算に応じて縮約する。
    let detail = flags(ws, &v);
    let range = tr!("部分Raw start={from} / UTF-16全{}", "partial Raw start={from} / UTF-16 total {}", raw.len());
    let full_head = format!("{}\n{range}", header.join("\n"));
    let tail = |at| if at < raw.len() { tr!("\n続き: read_context(id=\"{id}\", start={at})", "\nMore: read_context(id=\"{id}\", start={at})") } else { String::new() };
    let Some(budget) = read_budget else {
        return Ok(format!("{full_head}\n\n{}{}", raw.slice(from, to), tail(to)));
    };
    // 短いRawは全文と出典が入るならそのまま返す。予算指定だけで来歴を落とさない。
    if to.saturating_sub(from) <= budget.saturating_mul(4) {
        let full = format!("{full_head}\n\n{}{}", raw.slice(from, to), tail(to));
        if estimate_tokens(&full) <= budget { return Ok(full); }
    }
    let safety = format!(
        "{}{}{}",
        if v.status != "active" || !v.current { pick!(" 履歴", " history") } else { "" },
        if v.tags.iter().any(|t| t == "tk:hypothesis") { pick!(" 仮説", " hypothesis") } else { "" },
        if v.tags.iter().any(|t| t == "tk:unknown") { " UNKNOWN" } else { "" }
    );
    let place = anchorview::short_line(ws, &anchors, 2);
    let source = v.source_ref.as_deref().or(place.as_deref()).unwrap_or(pick!("未登録", "not recorded"));
    let mut followup = observations.first().map(|o| format!("\n{}", observation_line(o, 80))).unwrap_or_default();
    if let Some(l) = later.first() {
        followup.push_str(&tr!("\n後の記録（同じ現物）: {l}", "\nLater record (same files): {l}"));
    }
    let provenance = tr!("`{id}`{detail} {} {} {range}\n出典: {source}{followup}", "`{id}`{detail} {} {} {range}\nSource: {source}{followup}", date(&v), v.author);
    let middle = tr!("`{id}`{detail} {} {} {range}\n出典等省略（予算/範囲指定なしのread_contextで確認）", "`{id}`{detail} {} {} {range}\nSource etc. omitted (see read_context without budget/range)", date(&v), v.author);
    let compact = tr!("`{id}`{safety} 部分Raw start={from} 出典等省略", "`{id}`{safety} partial Raw start={from} source omitted");
    let head = [full_head, provenance, middle, compact.clone()].into_iter().find(|h| estimate_tokens(h) <= budget / 3).unwrap_or(compact);
    let render = |end| format!("{head}\n\n{}{}", raw.slice(from, end), tail(end));
    // 1tokenに最大4UTF-16単位しか入らないので、大きなRaw全体を候補ごとに複製しない。
    let max = raw.boundary(to.min(from.saturating_add(budget.saturating_mul(4))));
    if max == to {
        let full = render(to);
        if estimate_tokens(&full) <= budget { return Ok(full); }
    }
    let mut lo = from;
    let mut hi = max;
    while lo < hi {
        let mid = lo + (hi - lo).div_ceil(2);
        if estimate_tokens(&render(raw.boundary(mid))) <= budget { lo = mid; } else { hi = mid - 1; }
    }
    // 予算いっぱいの位置が語の途中なら、近い区切りまで戻す（V6）。続きは「続き: start=」から欠けずに読める。
    let end = raw.boundary(raw.soft_end(from, raw.boundary(lo)));
    let text = render(end);
    if end > from && estimate_tokens(&text) <= budget {
        return Ok(text);
    }
    // 極端に長い旧形式idなどで取手自体が入らない場合も、診断をRawとして混ぜたり上限を超えたりしない。
    Ok(crate::render::bounded_message(&tr!("部分Raw start={from}{safety}（予算不足。token_budgetを増やす）", "partial Raw start={from}{safety} (over budget; increase token_budget)"), budget))
}

// 一覧は行数と総量の両方で切り、実際に返した行の続きへ進む。
pub(super) fn inventory(lines: &[(String, String)], total: i64, offset: i64, budget: usize, tool: &str) -> String {
    let foot = |n: usize| {
        let next = offset.saturating_add(n as i64);
        if next < total {
            tr!("{total}件中 {}–{next}件。続き: {tool}(offset={next}, 同じ絞込条件)", "{}–{next} of {total}. More: {tool}(offset={next}, same filters)", if n == 0 { offset } else { offset + 1 })
        } else {
            tr!("{total}件中 {n}件表示（offset={offset}）。末尾", "{n} of {total} shown (offset={offset}). End")
        }
    };
    let mut kept = vec![];
    for (line, fallback) in lines {
        let mut trial = kept.clone();
        trial.push(line.clone());
        if estimate_tokens(&format!("{}\n{}", trial.join("\n"), foot(trial.len()))) <= budget {
            kept = trial;
        } else if kept.is_empty() {
            let small = format!("{}\n{}", fallback, foot(1));
            if estimate_tokens(&small) <= budget {
                kept.push(fallback.clone());
            }
            break;
        } else {
            break;
        }
    }
    if kept.is_empty() && !lines.is_empty() {
        return pick!("1件も収まらないため、token_budgetを増やしてください。", "Not even one item fits; increase token_budget.").into();
    }
    format!("{}\n{}", kept.join("\n"), foot(kept.len()))
}

pub(super) fn list_context(ws: &mut Workspace, a: &A) -> R {
    let agent = a.s("agent")?;
    let tags = a.strs("tags")?.unwrap_or_default();
    let limit = a.int("limit", 1, 500)?.unwrap_or(20);
    let offset = a.int("offset", 0, i64::MAX)?.unwrap_or(0);
    let budget = a.int("token_budget", 100, 1_000_000)?.unwrap_or(crate::render::budget::LIST as i64) as usize;
    let verbose = a.b("verbose")?.or(a.b("detail")?).unwrap_or(false);
    let rows = query::list(ws.conn(), agent.as_deref(), &tags, limit, offset).map_err(err)?;
    let total = query::list_count(ws.conn(), agent.as_deref(), &tags).map_err(err)?;
    let lines = rows
        .iter()
        .map(|r| {
            let basic = format!("- `{}` {} {}{}", r.id, date(r), short(&r.topic, 60), flags(ws, r));
            let detail = if verbose {
                format!(
                    " | {} | {} | {} | {}{}",
                    r.author,
                    r.tags.join(","),
                    r.importance,
                    r.updated,
                    r.source_ref.as_ref().map(|s| format!(" | source:{s}")).unwrap_or_default()
                )
            } else {
                String::new()
            };
            (tr!("{basic}{detail}\n  抜粋: {}", "{basic}{detail}\n  excerpt: {}", short(&r.content, 80)), tr!("- `{}`{}（read_context）", "- `{}`{} (read_context)", r.id, flags(ws, r)))
        })
        .collect::<Vec<_>>();
    Ok(inventory(&lines, total, offset, budget, "list_context"))
}

// ─── 書込 ───────────────────────────────────────────────────────────────────


pub(super) fn history(ws: &mut Workspace, a: &A) -> R {
    let supplied = a.req("id")?;
    let id = supplied.split_once('@').map_or(supplied.as_str(), |(id, _)| id);
    let budget = a.int("token_budget", 100, 1_000_000)?.unwrap_or(crate::render::budget::HISTORY as i64) as usize;
    let start = a.int("start", 0, i64::MAX)?.unwrap_or(0) as usize;
    if ["around", "length", "anchor_offset", "anchor_limit", "verdict"].iter().any(|k| a.raw(k).is_some()) {
        return Err(pick!("history=true は履歴の表示です。本文の範囲・取手・verdictとは別に指定してください。履歴の続きは start で辿れます", "history=true shows the history. Pass the body range, handles and verdict in a separate call. Page the history with start").into());
    }
    let Some(status) = query::status_of(ws.conn(), id).map_err(err)? else {
        return Ok(format!("No chunk found with id `{id}`."));
    };
    let (events, rels) = query::history(ws.conn(), id).map_err(err)?;
    if events.is_empty() && rels.is_empty() {
        return Ok(tr!("履歴イベントはまだありません。現在状態: {status}", "No history events yet. Current status: {status}"));
    }
    let mut lines = vec![tr!("状態: {status}", "Status: {status}"), String::new(), pick!("イベント:", "Events:").to_string()];
    for e in events {
        let mut l = format!("- {} [{}] by {}", e.created_at, e.kind, e.actor);
        if let Some(m) = e.model {
            l.push_str(&format!(" ({m})"));
        }
        if let Some(r) = e.reason {
            l.push_str(&tr!(" — 理由: {r}", " — reason: {r}"));
        }
        if e.old_value.is_some() || e.new_value.is_some() {
            l.push_str(&format!(" ({} → {})", e.old_value.as_deref().unwrap_or("-"), e.new_value.as_deref().unwrap_or("-")));
        }
        lines.push(l);
    }
    if !rels.is_empty() {
        lines.push(String::new());
        lines.push(pick!("関係:", "Relations:").into());
        for r in rels {
            lines.push(format!(
                "- {} {}: `{}`{}",
                if r.out { pick!("この記録が", "this record") } else { pick!("この記録を", "this record is the target of") },
                r.kind,
                r.other,
                r.reason.map(|x| tr!(" — 理由: {x}", " — reason: {x}")).unwrap_or_default()
            ));
        }
    }
    let mut st = ws.conn().prepare(
        "SELECT ord,observed_at,detail_json FROM anchor_observations WHERE memory_id=?1 ORDER BY rowid DESC LIMIT 20"
    ).map_err(|e| e.to_string())?;
    let observed = st.query_map([id], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))
        .map_err(|e| e.to_string())?.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())?;
    if !observed.is_empty() {
        lines.push(pick!("\n現物の観測履歴（直近20件まで。同一結果は一日一回、変化は都度）:", "\nObservation history of the files (last 20; same result once a day, changes each time):").into());
        for (ord, at, detail) in observed { lines.push(tr!("- {at} 取手[{ord}] {detail}", "- {at} handle[{ord}] {detail}")); }
    }
    let body = lines.join("\n");
    use sha2::Digest;
    let rev = hex::encode(sha2::Sha256::digest(body.as_bytes()))[..16].to_string();
    if a.s("revision")?.is_some_and(|r| r != rev) {
        return Ok(pick!("履歴が更新されたため、start=0から再取得してください。", "The history changed; fetch again from start=0.").into());
    }
    Ok(crate::render::page(&body, start, budget, |at| format!("read_context(id=\"{id}\", history=true, start={at}, token_budget={budget}, revision=\"{rev}\")")).0)
}

// ─── state ──────────────────────────────────────────────────────────────────
