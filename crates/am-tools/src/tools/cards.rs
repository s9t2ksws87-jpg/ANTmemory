//! 札（post_goal・close_goal・show_goals）と、仕事部屋の今（show_board）。

use super::*;

pub(super) fn verify_quote(ws: &Workspace, s: &mut Session, quote: &str, closing: Option<&utter::ClosingCheck>) -> utter::Outcome {
    // 呼出しの前に（workspaceのlockの外で）照合済みなら、それを使う（mcp::Conn::preverify）。
    if let Some(verified) = s.preverified.take() {
        if verified.quote == quote && verified.workspace_root.as_deref() == ws.root_path() && verified.closing.as_ref() == closing {
            return verified.outcome;
        }
        // MCPはlockの外で再照合してから呼び直す。古いrootの結果を使ったり、lock内で大量のログを読み直したりしない。
        return utter::Outcome::NotFound { searched: vec![], why: pick!("引用の照合後に作業先か札の根拠が変わったため、古い照合結果は使わない", "The work target or the card basis changed after the quote was checked; the old check is not used").into() };
    }
    utter::verify_matching(&quote_target(s, ws.root_path()), quote, |u| closing.map_or(Ok(()), |c| c.check(u)))
}

/// 会話ログの照合先。呼んだclient・会話・作業先から決める。
pub fn quote_target<'a>(s: &'a Session, workspace_root: Option<&'a std::path::Path>) -> utter::Target<'a> {
    let session = s.conversation.as_ref().map(|(_, sess)| sess.as_str());
    utter::Target { client: &s.client, session, workspace_root, cwd: s.cwd.as_deref() }
}

/// 札の名前は24字まで。超えたら23字＋…に丸め、元の名前は根拠の注として残す（突き返さない）。
pub(super) fn fit_title(t: &str) -> (String, Option<String>) {
    let t = t.trim();
    if t.chars().count() <= 24 {
        return (t.to_string(), None);
    }
    (format!("{}…", t.chars().take(23).collect::<String>()), Some(t.to_string()))
}

/// 同じ候補が既に開いていれば、そのidを返す（V6）。
/// 照合できない同じ引用で掲げ直すたびに候補が増え、実利用の部屋では p1・p2、p4・p5 が同じ引用のまま残っていた。
fn open_duplicate(ws: &Workspace, action: &str, goal_id: Option<&str>, title: Option<&str>, quote: &str) -> Option<String> {
    query::open_proposals(ws.conn())
        .ok()?
        .into_iter()
        .find(|p| {
            p.action == action
                && match action {
                    "close" => p.goal_id.as_deref() == goal_id,
                    _ => (!quote.trim().is_empty() && utter::norm(&p.quote) == utter::norm(quote)) || (title.is_some() && p.title.as_deref() == title),
                }
        })
        .map(|p| p.id)
}

/// 引用の片方が他方を含めば、同じ発言を指している（長く引いて照合できず、短く引き直して掲げた場合。実利用の部屋の p7 と g260）。
fn quotes_overlap(a: &str, b: &str) -> bool {
    let (a, b) = (utter::norm(a), utter::norm(b));
    !a.is_empty() && !b.is_empty() && (a.contains(&b) || b.contains(&a))
}

pub(super) fn post_goal(ws: &mut Workspace, s: &mut Session, a: &A) -> R {
    let cx = s.apply_ctx();
    if let Some(id) = a.s("id")? {
        let title = a.s("title")?.map(|t| fit_title(&t).0);
        let note = a.s("note")?;
        let parent = a.s("parent")?.filter(|p| !p.trim().is_empty());
        if title.is_none() && note.is_none() && parent.is_none() {
            return Err(pick!("編集では title・note・parent のどれかを渡してください", "To edit, pass one of title, note, parent").into());
        }
        let moved = parent.clone();
        let _r = ws.apply(&cx, Command::EditGoal { id: id.clone(), title, basis_note: note, parent }).map_err(err)?;
        return Ok(match moved {
            Some(p) => tr!("札 {id} を編集した（親: {p}）。", "Edited card {id} (parent: {p})."),
            None => tr!("札 {id} を編集した。", "Edited card {id}."),
        });
    }
    let kind = a.one_of("kind", &["overall", "work"])?.unwrap_or_else(|| "work".into());
    let (title, long_title) = fit_title(&a.req("title")?);
    let quote = a.s("quote")?.filter(|q| !q.trim().is_empty());
    let note = a.s("note")?.filter(|q| !q.trim().is_empty());
    let used = a.strs("used")?.unwrap_or_default();
    let parent = match a.s("parent")? {
        Some(p) if p == "none" => None,
        Some(p) => Some(p),
        None if kind == "work" => s.focus.clone(),
        None => None,
    };

    let t = Tree::load(ws).map_err(err)?;
    let gid = format!("g{}", query::next_goal_number(ws.conn()).map_err(err)?);
    let mut basis = vec![];
    let mut utterance = None;
    let mut verify_note = String::new();
    if let Some(q) = &quote {
        match verify_quote(ws, s, q, None) {
            utter::Outcome::Found(u) => {
                basis.push(Basis::Utterance { utterance_id: u.id.clone(), quote: u.quoted_span.clone() });
                verify_note = tr!(
                    "引用を会話ログで照合した（{} {}:{}）。照合したのは発言の存在と出所まで。この札を掲げることが今のユーザーの指示に沿うかは、呼んだ側が確かめる", "Checked the quote in the conversation log ({} {}:{}). This checks only that the words exist and where; whether posting this card fits the user\'s current request is for the caller to check",
                    u.client, u.file, u.line_no
                );
                utterance = Some(u);
            }
            utter::Outcome::NotFound { why, searched } => {
                if kind == "overall" {
                    // 照合できない全体目標は、候補に留める（正式な札にしない）。
                    if let Some(dup) = open_duplicate(ws, "post", None, Some(&title), q) {
                        return Ok(tr!(
                            "全体目標は掲げていない。同じ候補（未確認）{dup} が既にある（新しくは作らない）: {title}\n理由: {why}（会話ログ{}件を探した）\n照合できる発言を quote にして呼び直せば掲げられる", "No overall goal posted. The same proposal (unconfirmed) {dup} already exists (no new one made): {title}\nReason: {why} (searched {} conversation logs)\nCall again with words that can be checked as quote to post it",
                            searched.len()
                        ));
                    }
                    let pid = format!("p{}", query::next_proposal_number(ws.conn()).map_err(err)?);
                    let _r = ws
                        .apply(
                            &cx,
                            Command::ProposeGoal(Proposal {
                                id: pid.clone(),
                                action: "post".into(),
                                goal_id: None,
                                parent: None,
                                title: Some(title.clone()),
                                quote: q.clone(),
                                reason: Some(why.clone()),
                            }),
                        )
                        .map_err(err)?;
                    return Ok(tr!(
                        "全体目標は掲げていない。候補（未確認）{pid} として記録した: {title}\n理由: {why}（会話ログ{}件を探した）\n全体目標が未設定でも、作業目標で進められる。後で照合できたら、同じ quote で post_goal(kind=\"overall\") を呼び直す", "No overall goal posted. Recorded as proposal (unconfirmed) {pid}: {title}\nReason: {why} (searched {} conversation logs)\nWork can go on with work goals without an overall goal. If the quote can be checked later, call post_goal(kind=\"overall\") again with the same quote",
                        searched.len()
                    ));
                }
                basis.push(Basis::UnverifiedQuote { quote: q.clone() });
                verify_note = tr!("引用は会話ログで照合できなかった（{why}）。未確認の引用として持つ", "The quote was not found in the conversation log ({why}); kept as an unverified quote");
            }
        }
    }
    if let Some(n) = &note {
        basis.push(Basis::Initiative { note: n.clone(), from: used.first().cloned() });
    }
    if let Some(lt) = &long_title {
        basis.push(Basis::Initiative { note: tr!("札の名前は24字に丸めた。元の名前: {lt}", "The card name was shortened to 24 characters. Original name: {lt}"), from: None });
    }
    if kind == "overall" && quote.is_none() {
        // 引用の無い全体目標は、エラーにせず候補に留める（正式な札にはしない）。
        if let Some(dup) = open_duplicate(ws, "post", None, Some(&title), "") {
            return Ok(tr!("全体目標の同じ候補（未確認）{dup} が既にある（新しくは作らない）: {title}\n言った発言を quote に入れて呼び直せば掲げられる", "The same overall-goal proposal (unconfirmed) {dup} already exists (no new one made): {title}\nCall again with the user\'s words as quote to post it"));
        }
        let pid = format!("p{}", query::next_proposal_number(ws.conn()).map_err(err)?);
        let _r = ws
            .apply(
                &cx,
                Command::ProposeGoal(Proposal {
                    id: pid.clone(),
                    action: "post".into(),
                    goal_id: None,
                    parent: None,
                    title: Some(title.clone()),
                    quote: String::new(),
                    reason: Some(note.clone().unwrap_or_else(|| pick!("ユーザー発言の引用が無い", "no quote of the user\'s words").into())),
                }),
            )
            .map_err(err)?;
        return Ok(tr!(
            "全体目標の候補（未確認）{pid} として記録した: {title}
全体目標はユーザーが言ったときだけ正式にする。言った発言を quote に入れて呼び直せば掲げられる。作業目標（kind を省く）ならこのまま掲げられる", "Recorded as overall-goal proposal (unconfirmed) {pid}: {title}
An overall goal becomes official only when the user said it. Call again with the user's words as quote to post it. A work goal (omit kind) can be posted as is"
        ));
    }
    if kind == "work" && parent.is_none() && quote.is_none() && note.is_none() {
        // 理由を書かなくても掲げられる。誰がいつ掲げたかは残る。
        basis.push(Basis::Initiative { note: pick!("Agentの判断（理由の記載なし）", "the agent\'s judgment (no reason given)").into(), from: used.first().cloned() });
    }
    if let Some(p) = &parent {
        if t.get(p).is_none() {
            return Err(tr!("親の札が無い: {p}", "No such parent card: {p}"));
        }
    }
    // この全体目標で片付く候補：引用が重なる（同じか、片方が他方を含む）か、同じ名前（V6）。
    let mut resolves: Vec<String> = if kind == "overall" {
        query::open_proposals(ws.conn())
            .map_err(err)?
            .into_iter()
            .filter(|p| p.action == "post" && (quote.as_deref().is_some_and(|q| quotes_overlap(q, &p.quote)) || p.title.as_deref() == Some(title.as_str())))
            .map(|p| p.id)
            .collect()
    } else {
        vec![]
    };
    let first_resolved = if resolves.is_empty() { None } else { Some(resolves.remove(0)) };
    let _r = ws
        .apply(
            &cx,
            Command::PostGoal(NewGoal {
                id: gid.clone(),
                kind: kind.clone(),
                parent: parent.clone(),
                title: title.clone(),
                basis,
                utterance,
                resolves_proposal: first_resolved.clone(),
            }),
        )
        .map_err(err)?;
    for p in &resolves {
        let _r = ws.apply(&cx, Command::ResolveProposal { id: p.clone(), reason: tr!("{gid} として掲げた（同じ発言の候補）", "posted as {gid} (proposal with the same words)") }).map_err(err)?;
    }
    if !used.is_empty() {
        let out = useful::uses_for_write(ws, s, &used, &[]);
        if !out.uses.is_empty() {
            let _u = ws.apply(&cx, Command::RecordUses(out.uses)).map_err(err)?;
        }
    }
    s.focus = Some(gid.clone());

    let mut out = vec![tr!("札を掲げた: {gid} {title}{}", "Posted card: {gid} {title}{}", if kind == "overall" { pick!("（全体目標）", " (overall goal)") } else { "" })];
    if long_title.is_some() {
        out.push(pick!("名前が長いので24字に丸めた（元の名前は根拠に残した）", "The name was long, so it was shortened to 24 characters (the original is kept in the basis)").into());
    }
    if let Some(p) = &parent {
        out.push(tr!("親: {p}", "parent: {p}"));
    } else if kind == "work" {
        // 親なしの作業の札は、どの全体目標の下で動いたかが板に出ない（V6）。
        // 実利用の部屋では12/1以降の作業の札58件のうち38件が親なしで、展示（g260）の作業が全体目標の動きに出なかった。
        // どれの下かは推定しない。最近動いた全体目標と、後から親を付ける入口だけを返す。
        let t = Tree::load(ws).map_err(err)?;
        let moves = goals::last_moves(ws).map_err(err)?;
        let recent: Vec<String> = t.overall_by_activity(&moves).iter().take(3).map(|(g, _)| format!("{} {}", g.id, g.title)).collect();
        if !recent.is_empty() {
            out.push(tr!("親なし（全体目標の下に置くなら post_goal(id=\"{gid}\", parent=…)。最近動いた全体目標: {}）", "no parent (to put it under an overall goal: post_goal(id=\"{gid}\", parent=…); recently active overall goals: {})", recent.join("・")));
        }
    }
    if !verify_note.is_empty() {
        out.push(verify_note);
    }
    let settled: Vec<String> = first_resolved.into_iter().chain(resolves).collect();
    if !settled.is_empty() {
        out.push(tr!("同じ発言の候補 {} を片付けた", "settled proposal {} with the same words", settled.join(pick!("・", ", "))));
    }
    out.push(tr!("作業対象: {gid}", "work target: {gid}"));
    Ok(out.join("\n"))
}

/// lock内で、札の掲示時刻と根拠の取手だけを読む。会話ログの走査は、この小さな条件を渡してlock外で行える。
pub(crate) fn closing_check(ws: &Workspace, id: &str) -> Result<Option<utter::ClosingCheck>, String> {
    let row: Option<(String, String)> = ws
        .conn()
        .query_row(
            "SELECT posted_at, basis_json FROM goals WHERE id=?1 AND kind='overall'",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    let Some((posted_at, basis)) = row else { return Ok(None) };
    let basis: Vec<Basis> = serde_json::from_str(&basis).map_err(|e| e.to_string())?;
    let mut posted_with = vec![];
    for b in basis {
        if let Basis::Utterance { utterance_id, .. } = b {
            let u = query::utterance(ws.conn(), &utterance_id).map_err(err)?.ok_or_else(|| tr!("札 {id} の発言根拠が見つからない: {utterance_id}", "The words behind card {id} were not found: {utterance_id}"))?;
            posted_with.push((u.2, u.3));
        }
    }
    Ok(Some(utter::ClosingCheck { goal_id: id.to_string(), posted_at, posted_with }))
}

pub(super) fn close_goal(ws: &mut Workspace, s: &mut Session, a: &A) -> R {
    let id = a.req("id")?;
    // 候補（pN）を片付ける（V6）。候補は正式な札にならないと、だれも下ろせずに一覧に残り続けた。行は消さず、理由を残す。
    if id.strip_prefix('p').is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit())) {
        let reason = a.s("reason")?.filter(|r| !r.trim().is_empty()).unwrap_or_else(|| pick!("Agentが片付けた（理由の記載なし）", "settled by an agent (no reason given)").into());
        let _r = ws.apply(&s.apply_ctx(), Command::ResolveProposal { id: id.clone(), reason: reason.clone() }).map_err(err)?;
        return Ok(tr!("候補 {id} を片付けた（{reason}）。記録は残る", "Settled proposal {id} ({reason}). The record stays"));
    }
    let how = match a.one_of("state", &["done", "dropped", "merged"])?.as_deref().unwrap_or("done") {
        "dropped" => GoalClose::Dropped,
        "merged" => GoalClose::Merged { into: a.s("into")?.ok_or(pick!("state=merged には into（統合先の札）が必須", "state=merged needs into (the card it is merged into)"))? },
        _ => GoalClose::Done,
    };
    let reason = a.s("reason")?;
    let t = Tree::load(ws).map_err(err)?;
    let Some(g) = t.get(&id).cloned() else {
        return Err(tr!("札が無い: {id}", "No such card: {id}"));
    };
    let cx = s.apply_ctx();
    let mut utterance = None;
    if g.kind == "overall" {
        // 全体目標はユーザーが決めたもの。下ろすにも、ユーザーが終わりを言った発言を照合する（Q2）。
        // 照合できないときはエラーで止めず、「下ろす候補」として記録して先へ進めるようにする。
        let quote = a.s("quote")?.filter(|q| !q.trim().is_empty());
        let check = closing_check(ws, &id)?.ok_or_else(|| tr!("札 {id} の全体目標の根拠が見つからない", "The overall-goal basis of card {id} was not found"))?;
        let outcome: Result<am_domain::Utterance, String> = match &quote {
            None => Err(pick!("終わりを言ったユーザー発言の引用（quote）が無い", "no quote of the user\'s words saying it is finished").into()),
            Some(q) => match verify_quote(ws, s, q, Some(&check)) {
                utter::Outcome::Found(u) => check.check(&u).map(|()| u),
                utter::Outcome::NotFound { why, .. } => Err(why),
            },
        };
        match outcome {
            Ok(u) => utterance = Some(u),
            Err(why) => {
                if let Some(dup) = open_duplicate(ws, "close", Some(&id), None, "") {
                    return Ok(tr!(
                        "全体目標 {id} 「{}」の「下ろす候補」{dup} が既にある（{why}）。終わりを言ったユーザー発言を quote にして呼び直せば下ろせる", "A close proposal {dup} for overall goal {id} \"{}\" already exists ({why}). Call again with the user\'s words saying it is finished as quote to close it",
                        g.title
                    ));
                }
                let pid = format!("p{}", query::next_proposal_number(ws.conn()).map_err(err)?);
                let _r = ws
                    .apply(
                        &cx,
                        Command::ProposeGoal(Proposal {
                            id: pid.clone(),
                            action: "close".into(),
                            goal_id: Some(id.clone()),
                            parent: None,
                            title: None,
                            quote: quote.clone().unwrap_or_default(),
                            reason: Some(reason.clone().map(|r| tr!("{r}（{why}）", "{r} ({why})")).unwrap_or(why.clone())),
                        }),
                    )
                    .map_err(err)?;
                return Ok(tr!(
                    "全体目標 {id} 「{}」を「下ろす候補」{pid} として記録した（{why}）。
全体目標はユーザーが決めたものなので、下ろすのはユーザーが終わりを言ったとき：その発言を quote にして close_goal を呼び直せば下ろせる。
配下の作業目標は今まで通り下ろせる。この札を待たずに次の作業へ進んでよい", "Recorded a close proposal {pid} for overall goal {id} \"{}\" ({why}).
The user decided the overall goal, so it is closed when the user says it is finished: call close_goal again with those words as quote.
Work goals under it can be closed as usual. You may go on to the next work without waiting for this card",
                    g.title
                ));
            }
        }
    }
    let done = matches!(how, GoalClose::Done);
    let _r = ws.apply(&cx, Command::CloseGoal { id: id.clone(), how, reason, utterance }).map_err(err)?;
    // goal_done：その札（と配下）を焦点にした検索から「役に立った」記憶へ +0.2。
    if done {
        let scope = t.subtree_ids(&id);
        let rows: Vec<(String, Option<String>, String)> = ws
            .conn()
            .prepare(
                "SELECT u.memory_id, u.search_id, s.focus_goal FROM uses u JOIN searches s ON s.search_id=u.search_id
                  WHERE u.weight > 0 AND u.kind NOT IN ('goal_done', 'recalled') AND s.focus_goal IS NOT NULL",
            )
            .and_then(|mut st| st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect())
            .map_err(|e: rusqlite::Error| e.to_string())?;
        let mut seen = HashSet::new();
        let uses: Vec<UseRecord> = rows
            .into_iter()
            .filter(|(m, _, f)| scope.contains(f) && seen.insert(m.clone()))
            .map(|(m, sid, _)| useful::make_use(ws, s, &m, "goal_done", useful::W_GOAL_DONE, sid))
            .collect();
        if !uses.is_empty() {
            let _u = ws.apply(&cx, Command::RecordUses(uses)).map_err(err)?;
        }
    }
    // 焦点が下ろした札そのものなら親へ。配下の掲示中の札にあるなら、そのまま続ける。
    if s.focus.as_deref() == Some(id.as_str()) {
        s.focus = g.parent.clone();
    }

    let t2 = Tree::load(ws).map_err(err)?;
    let mark = goals::state_mark(t2.get(&id).expect("closed goal"));
    let left = t2.posted_descendants(&id);
    let warn = if left.is_empty() {
        String::new()
    } else {
        tr!("\n配下に掲示中の札が残っている: {}（{}件。show_goals(id=\"{id}\")）", "\nPosted cards remain under it: {} ({}; show_goals(id=\"{id}\"))", left.iter().take(3).cloned().collect::<Vec<_>>().join(", "), left.len())
    };
    Ok(tr!("札を下ろした: {id} {} {mark}{warn}", "Closed card: {id} {} {mark}{warn}", g.title))
}

/// 仕事部屋の今。入室時の案内と同じ部品で、今の状態を描き直す。
pub(super) fn show_board(ws: &mut Workspace, s: &mut Session, a: &A) -> R {
    let budget = a.int("token_budget", 100, 1_000_000)?.unwrap_or(crate::render::budget::BOARD as i64) as usize;
    let full = a.b("full")?.unwrap_or(false);
    // 1tokenに入る字数は内容で変わるので、字数で描いてから概算tokenで確かめる。
    let mut chars = budget * 2;
    loop {
        let text = crate::board::render_live(ws, s.focus.as_deref(), chars).map_err(err)?;
        // 接続時の案内に同じ板を出した接続では、同じ行を畳む（V6）。full=true なら畳まない。
        let text = match (&s.entry_board, full) {
            (Some(entry), false) => crate::board::fold_entry(&text, entry),
            _ => text,
        };
        if estimate_tokens(&text) <= budget || chars <= 200 {
            return Ok(text);
        }
        chars = chars * 3 / 4;
    }
}

pub(super) fn show_goals(ws: &mut Workspace, s: &mut Session, a: &A) -> R {
    let id = a.s("id")?;
    let goal = a.s("goal")?;
    if matches!((&id, &goal), (Some(i), Some(g)) if i != g) {
        return Err(pick!("id と goal は同じ札を指定してください", "id and goal must name the same card").into());
    }
    let target = id.or(goal);
    let enter = a.b("enter")?.unwrap_or(false);
    let trace = a.b("trace")?.unwrap_or(false);
    let verbose = a.b("verbose")?.unwrap_or(false);
    let budget = a.int("token_budget", 100, 1_000_000)?.unwrap_or(crate::render::budget::GOALS as i64) as usize;
    let offset = a.int("offset", 0, i64::MAX)?.unwrap_or(0) as usize;
    let target = target.filter(|g| g != "none" && !g.is_empty());
    if trace && target.is_none() {
        return Err(pick!("trace には id（札のID）を指定してください", "trace needs id (the card id)").into());
    }
    let mut t = Tree::load(ws).map_err(err)?;
    t.roots_by_activity(&goals::last_moves(ws).map_err(err)?);
    if let Some(id) = &target {
        if t.get(id).is_none() {
            return Err(tr!("札が無い: {id}", "No such card: {id}"));
        }
    }
    if enter {
        set_focus(ws, s, Some(target.clone().unwrap_or_else(|| "none".into())))?;
    } else if a.s("id")?.as_deref() == Some("none") || a.s("goal")?.as_deref() == Some("none") {
        set_focus(ws, s, Some("none".into()))?;
    }
    // 先に配下を示す。根拠・追跡も含めた最終表示全体をページに分ける。
    let tree = goals::render_full(&t, target.as_deref(), s.focus.as_deref(), &Default::default(), usize::MAX / 2);
    let mut out = vec![if tree.text.is_empty() { pick!("札なし。全体目標は未設定", "No cards. No overall goal is set").into() } else { tree.text }];
    if let Some(gid) = &target {
        let g = t.get(gid).expect("validated");
        out.push(tr!(
            "担当: {} · {}{}", "by: {} · {}{}",
            g.posted_by,
            g.posted_at.get(..10).unwrap_or(&g.posted_at),
            if g.kind == "overall" { pick!(" · ユーザー根拠照合済み", " · user basis verified") } else { "" }
        ));
        if trace {
            out.extend(trace_lines(ws, &t, gid)?);
        }
        let basis = goals::basis_lines(ws, g).join("\n");
        if verbose {
            out.push(basis);
        } else if !basis.is_empty() {
            out.push(format!("{}{}", short(&basis, 120), if basis.chars().count() > 120 { pick!("（全文: verbose=true）", " (full text: verbose=true)") } else { "" }));
        }
        if let Some(reason) = &g.close_reason {
            out.push(tr!("終了理由: {}", "Closing reason: {}", if verbose { reason.clone() } else { short(reason, 120) }));
        }
    } else {
        out.extend(goals::proposals(ws));
        if verbose {
            for p in query::open_proposals(ws.conn()).map_err(err)? {
                out.push(tr!("候補 {} 原文: {}", "proposal {} original: {}", p.id, p.quote));
            }
        }
    }
    let body = out.join("\n");
    use sha2::Digest;
    let rev = hex::encode(sha2::Sha256::digest(body.as_bytes()))[..16].to_string();
    if a.s("revision")?.is_some_and(|r| r != rev) {
        return Ok(pick!("札の表示が更新されたため、offset=0から再取得してください。", "The card view changed; fetch again from offset=0.").into());
    }
    let args = target.as_ref().map(|id| format!("id=\"{id}\", ")).unwrap_or_default();
    let (text, complete) =
        crate::render::page(&body, offset, budget, |at| format!("show_goals({args}offset={at}, trace={trace}, verbose={verbose}, revision=\"{rev}\")"));
    // 閲覧先を作業先にしない。未提示の枝も既読にしない。
    if offset == 0 && complete && target.as_ref().is_none_or(|g| t.root_of(g) == *g) {
        s.held = Some(crate::ctx::Held { seq: query::last_seq(ws.conn()).map_err(err)?, full_at: Instant::now(), complete: true, root: target });
    }
    Ok(text)
}

/// 札の追跡（§7）。報告・根拠参照・観測を混ぜずに出す。
pub(super) fn trace_lines(ws: &mut Workspace, t: &Tree, gid: &str) -> Result<Vec<String>, String> {
    let scope = t.subtree_ids(gid);
    let mut links = vec![];
    let mut conns = vec![];
    for g in &scope {
        for (mid, at) in query::goal_links(ws.conn(), g).map_err(err)? {
            links.push((at, mid, g.clone()));
        }
        conns.extend(query::conns_linked_to_goal(ws.conn(), g).map_err(err)?);
    }
    links.sort();
    links.reverse();
    conns.sort();
    conns.dedup();
    let mut out = vec![];
    let since = t.get(gid).map(|g| g.posted_at.as_str()).unwrap_or("");
    let ops = query::observed_ops(ws.conn(), &conns, since, 1).map_err(err)?;
    if let Some((at, kind, what)) = ops.last() {
        out.push(tr!("最後のMCP観測: {at} {kind} {what}（MCP外は未観測）", "Last MCP observation: {at} {kind} {what} (outside MCP not observed)"));
    }
    if !links.is_empty() {
        out.push(tr!("報告 {}件（実行の確認とは別。read_contextで取手を再観測）", "{} reports (not a confirmation of execution; re-check handles with read_context)", links.len()));
    }
    for (at, mid, g) in &links {
        if let Some(v) = query::view(ws.conn(), mid).map_err(err)? {
            out.push(tr!("- {at} `{mid}` {} [{}・{}] {g}", "- {at} `{mid}` {} [{}, {}] {g}", short(&v.topic, 80), v.author, v.status));
        }
    }
    Ok(out)
}

// ─── tool一覧 ───────────────────────────────────────────────────────────────


#[cfg(test)]
mod tests {
    use crate::utter::said_after;

    #[test]
    fn closing_utterance_must_follow_posting_time() {
        assert_eq!(said_after("2026-10-25T10:00:01.000Z", "2026-10-25T10:00:00.000Z"), Some(true));
        assert_eq!(said_after("2026-10-25T09:59:59.000Z", "2026-10-25T10:00:00.000Z"), Some(false));
        // タイムゾーンの違いも時刻として比べる。
        assert_eq!(said_after("2026-10-25T19:00:01+09:00", "2026-10-25T10:00:00.000Z"), Some(true));
        // 時刻として読めなければ比べない（行の順など、別の手がかりへ回す）。
        assert_eq!(said_after("昨日", "2026-10-25T10:00:00.000Z"), None);
    }
}
