//! 書込（write・observe・correct・supersede・retract・restore と重要度・可視性）。Rawは上書きしない。

use super::*;

/// topicを省いたら、本文の最初の行（見出しの記号は除く）を40字までで使う。本文はそのまま保存する。
pub(super) fn topic_or_first_line(topic: Option<String>, content: &str) -> String {
    if let Some(t) = topic.filter(|t| !t.trim().is_empty()) {
        return t;
    }
    let line = content.lines().map(|l| l.trim().trim_start_matches(['#', '-', '*', '>']).trim()).find(|l| !l.is_empty()).unwrap_or("");
    // 英語の設定では幅で数える（ASCII は半分。crate::render::width）。日本語の設定では字数のまま。
    if crate::render::width(line) > 40 {
        format!("{}…", line.chars().take(crate::render::fit_chars(line, 39)).collect::<String>())
    } else {
        line.to_string()
    }
}

pub(super) struct Prepared {
    anchors: Vec<am_domain::NewAnchor>,
    uses: Vec<UseRecord>,
    used_notes: Vec<String>,
    env: Option<Value>,
    /// ホワイトボードに貼る（visibility=hot）。貼ってある記録の訂正・置換は貼ったままにする。
    pin: bool,
}

/// 取手（anchors・source_ref・touched）と、used、書いたときの環境。
/// 環境（workspace・HEAD・branch・未commitの変更）は、取手が無い記録にも自動で付ける。gitは1回だけ呼ぶ。
pub(super) fn prepare(ws: &mut Workspace, s: &Session, a: &A, source_ref: Option<&str>, inherited: Vec<String>) -> Result<Prepared, String> {
    let genv = ws.root.as_deref().and_then(am_anchor::capture::git_env);
    let head = genv.as_ref().and_then(|g| g.head.clone());
    let head = head.as_deref();
    let mut anchors = anchorview::prepare(ws, &a.strs("anchors")?.unwrap_or_default(), "agent", head);
    if let Some(src) = source_ref {
        anchors.extend(anchorview::prepare(ws, &[src.to_string()], "source_ref", head));
    }
    anchors.extend(anchorview::prepare(ws, &inherited, "inherited", head));
    let touched_paths = s.conversation_id().and_then(|c| ws.touched.get(&c).cloned()).unwrap_or_default();
    let known: HashSet<String> = anchorview::file_paths(&anchors).into_iter().collect();
    let touched: Vec<String> = touched_paths.into_iter().filter(|p| !known.contains(p)).collect();
    anchors.extend(anchorview::prepare(ws, &touched, "touched", head));
    if let (Some(root), Some(content)) = (ws.root.as_deref(), a.s("content")?) {
        let known: HashSet<String> = anchorview::file_paths(&anchors).into_iter().collect();
        anchors.extend(crate::report_refs::from_report(root, &content).into_iter().filter(|a| {
            matches!(&a.anchor, am_domain::Anchor::File { path, .. } if !known.contains(path))
        }));
    }
    let used = a.strs("used")?.unwrap_or_default();
    // 自動抽出した本文の参照は検索用の手掛かりだけ。編集や有用性の観測へ昇格させない。
    let outcome_paths: Vec<String> = anchors.iter().filter(|a| !matches!(a.origin.as_str(), "mentioned" | "reported_commit"))
        .filter_map(|a| match &a.anchor { am_domain::Anchor::File { path, external: false, .. } => Some(path.clone()), _ => None }).collect();
    let out = useful::uses_for_write(ws, s, &used, &outcome_paths);
    let env = json!({
        "workspace": ws.slug,
        "root": ws.root.as_ref().map(|r| r.display().to_string()),
        "client": s.client,
        "git": genv,
    });
    let was_pinned = match a.s("id")?.or(a.s("old_id")?) {
        Some(old) => query::view(ws.conn(), &old).map_err(err)?.is_some_and(|v| v.visibility == "hot"),
        None => false,
    };
    let pin = a.b("pin")?.unwrap_or(was_pinned);
    Ok(Prepared { anchors, uses: out.uses, used_notes: out.notes, env: Some(env), pin })
}

/// 書込の後。返す行は、Agentが渡した used への返事だけ（促しや小言は出さない）。
pub(super) fn after_write(ws: &mut Workspace, s: &Session, p: &Prepared, id: &str) -> Vec<String> {
    let mut lines = vec![];
    if let Some(c) = s.conversation_id() {
        ws.touched.remove(&c);
    }
    if !p.used_notes.is_empty() {
        lines.push(format!("used: {}", p.used_notes.join(", ")));
    }
    if p.pin {
        let pinned = Command::SetVisibility { id: id.to_string(), visibility: "hot".into(), reason: pick!("ホワイトボードに貼る（pin）", "pinned on the board (pin)").into() };
        lines.push(match ws.apply(&s.apply_ctx(), pinned) {
            Ok(_) => tr!("ホワイトボードに貼った（入室した全員に見える）。外すには set_visibility(id=\"{id}\", visibility=\"warm\", reason=…)", "Pinned on the board (everyone entering sees it). To take it down: set_visibility(id=\"{id}\", visibility=\"warm\", reason=…)"),
            Err(e) => tr!("保存はしたが、ホワイトボードには貼れなかった: {}", "Saved, but could not pin it on the board: {}", err(e)),
        });
    }
    // 札に結んだことと、下ろす入口だけを返す（V6）。判断はしない。
    // 札は掲げた会話が終わると下ろされずに残り、実利用の部屋では作業の札39件が掲示のまま（最古は33日前、2026-12-14）。
    // 終わったと分かるのは書いた本人だけなので、結んだその時に入口を見せる。
    if let Some(g) = s.focus.as_deref() {
        let linked = ws
            .conn()
            .query_row("SELECT 1 FROM goal_links WHERE goal_id=?1 AND memory_id=?2", [g, id], |_| Ok(()))
            .is_ok();
        if linked {
            lines.push(tr!("札 {g} の報告として結んだ（札は掲示のまま。終わったなら close_goal(id=\"{g}\")）", "Linked as a report of card {g} (the card stays posted; if it is finished: close_goal(id=\"{g}\"))"));
        }
    }
    if let Some(n) = &ws.notify_write {
        n(&ws.slug, id);
    }
    ws.invalidate_resolver();
    lines
}

pub(super) fn apply_write(ws: &mut Workspace, s: &Session, build: impl Fn(String) -> Command) -> Result<String, String> {
    let cx = s.apply_ctx();
    // idは時刻と連番から作る。衝突したら一度だけ作り直す。
    for attempt in 0..2 {
        let id = new_id(&format!("{}:{attempt}", s.client));
        match ws.apply(&cx, build(id.clone())) {
            Ok(_) => return Ok(id),
            Err(StoreError::Precondition(m)) if m.starts_with(pick!("idが衝突", "id collision")) && attempt == 0 => continue,
            Err(e) => return Err(err(e)),
        }
    }
    Err(pick!("idを作れない", "could not make an id").into())
}

pub(super) fn write_context(ws: &mut Workspace, s: &mut Session, a: &A) -> R {
    let content = a.req("content")?;
    let topic = topic_or_first_line(a.s("topic")?, &content);
    let tags = a.strs("tags")?.unwrap_or_default();
    let importance = a.one_of("importance", IMPORTANCE)?.unwrap_or_else(|| "medium".into());
    let expires_at = a.ttl()?;
    let source_ref = a.s("source_ref")?.map(|x| x.trim().to_string()).filter(|x| !x.is_empty());
    let p = prepare(ws, s, a, source_ref.as_deref(), vec![])?;
    let goal = s.focus.clone();
    let id = apply_write(ws, s, |id| Command::Write {
        mem: NewMemory {
            id,
            topic: topic.clone(),
            content: content.clone(),
            tags: tags.clone(),
            importance: importance.clone(),
            expires_at: expires_at.clone(),
            source_ref: source_ref.clone(),
            anchors: p.anchors.clone(),
            env: p.env.clone(),
        },
        reason: "write_context".into(),
        lineage: None,
        goal: goal.clone(),
        uses: p.uses.clone(),
    })?;
    let src = source_ref.as_ref().map(|x| format!(" | source={x}")).unwrap_or_default();
    let mut out = vec![format!("Chunk saved: id=`{id}` | topic=\"{topic}\" | tags=[{}] | importance={importance}{src}", tags.join(", "))];
    out.extend(after_write(ws, s, &p, &id));
    Ok(out.join("\n"))
}

pub(super) fn observe_context(ws: &mut Workspace, s: &mut Session, a: &A) -> R {
    let kind = a.one_of("kind", &["observation", "unknown", "hypothesis"])?.or_else(|| a.has("parent_id").then(|| "observation".into())).ok_or(pick!("kind は必須です", "kind is required"))?;
    let content = a.req("content")?;
    let topic = topic_or_first_line(a.s("topic")?, &content);
    let parent = a.s("parent_id")?;
    let resolves = a.b("resolves_unknown")?.unwrap_or(false);
    if resolves && kind != "observation" {
        return Err(pick!("resolves_unknown=true は observation でのみ指定できます", "resolves_unknown=true works only with kind=observation").into());
    }
    if resolves && parent.is_none() {
        return Err(pick!("resolves_unknown=true には、解決した UNKNOWN の parent_id を指定してください", "resolves_unknown=true needs parent_id of the UNKNOWN it resolves").into());
    }
    let mut tags = vec![format!("tk:{kind}")];
    for t in a.strs("tags")?.unwrap_or_default() {
        if !tags.contains(&t) && !t.is_empty() {
            tags.push(t);
        }
    }
    let importance = a.one_of("importance", IMPORTANCE)?.unwrap_or_else(|| if kind == "unknown" { "high".into() } else { "medium".into() });
    let expires_at = a.ttl()?;
    let source_ref = a.s("source_ref")?.map(|x| x.trim().to_string()).filter(|x| !x.is_empty());
    let reason = a.s("reason")?;
    let p = prepare(ws, s, a, source_ref.as_deref(), vec![])?;
    let goal = s.focus.clone();
    let lineage = parent.clone().map(|pid| Lineage { parent_id: pid, resolves, reason: reason.clone() });
    let id = apply_write(ws, s, |id| Command::Write {
        mem: NewMemory {
            id,
            topic: topic.clone(),
            content: content.clone(),
            tags: tags.clone(),
            importance: importance.clone(),
            expires_at: expires_at.clone(),
            source_ref: source_ref.clone(),
            anchors: p.anchors.clone(),
            env: p.env.clone(),
        },
        reason: format!("observe_context:{kind}"),
        lineage: lineage.clone(),
        goal: goal.clone(),
        uses: p.uses.clone(),
    })?;
    let mut out = vec![tr!("観測記録 id=`{id}` kind={kind}", "Observation record id=`{id}` kind={kind}"), format!("tags={}", tags.join(", "))];
    if let Some(pid) = &parent {
        out.push(format!("parent=`{pid}`"));
    }
    if let Some(src) = &source_ref {
        out.push(format!("source_ref={src}"));
    }
    if resolves {
        out.push(tr!("UNKNOWN `{}` はこの再観測でresolved。旧UNKNOWN本文は保持されています。", "UNKNOWN `{}` resolved by this re-observation. The old UNKNOWN text is kept.", parent.unwrap_or_default()));
    } else if kind == "observation" {
        if let Some(pid) = &parent {
            out.push(tr!("`{pid}` に再観測を結びました。全体の解決は指定していません。判明した部分と残件は本文で確認できます。", "Linked the re-observation to `{pid}`. It is not marked as resolving the whole; what was found and what remains are in the text."));
        }
    }
    out.extend(after_write(ws, s, &p, &id));
    Ok(out.join("\n"))
}

pub(super) fn correct_context(ws: &mut Workspace, s: &mut Session, a: &A) -> R {
    let id = a.req("id")?;
    let reason = a.req("reason")?;
    let clear_ttl = a.b("clear_ttl")?.unwrap_or(false);
    if a.raw("ttl_days").is_some() && clear_ttl {
        return Err(pick!("ttl_days と clear_ttl は同時指定できません", "ttl_days and clear_ttl cannot be combined").into());
    }
    let Some(old) = query::view(ws.conn(), &id).map_err(err)? else {
        return Err(tr!("訂正対象が見つかりません: {id}", "Record to correct not found: {id}"));
    };
    let fields = ["topic", "content", "tags", "importance", "ttl_days", "source_ref", "anchors", "pin"];
    if fields.iter().all(|f| a.raw(f).is_none()) && !clear_ttl {
        return Err(pick!("訂正内容を1つ以上指定してください", "Give at least one thing to correct").into());
    }
    let content = a.s("content")?.unwrap_or(old.content.clone());
    // 題名が本文の1行目から自動で付いたものなら、本文を直したときに題名も付け直す（古い本文の題名を残さない）。
    let auto_topic = old.topic == topic_or_first_line(None, &old.content);
    let topic = a.s("topic")?.unwrap_or_else(|| if auto_topic { topic_or_first_line(None, &content) } else { old.topic.clone() });
    let tags = a.strs("tags")?.unwrap_or(old.tags.clone());
    let importance = a.one_of("importance", IMPORTANCE)?.unwrap_or(old.importance.clone());
    let expires_at = if clear_ttl { None } else { a.ttl()?.or(old.expires_at.clone()) };
    let source_ref = a.s("source_ref")?.or(old.source_ref.clone()).map(|x| x.trim().to_string()).filter(|x| !x.is_empty());
    // 取手は、明示が無ければ旧版のものを引き継ぐ（指紋は今の現物で取り直す）。
    let inherited: Vec<String> = if a.raw("anchors").is_none() {
        query::anchors_of(ws.conn(), &id).map_err(err)?.into_iter().filter(|x| x.origin == "agent" || x.origin == "inherited").map(|x| x.segment).collect()
    } else {
        vec![]
    };
    let p = prepare(ws, s, a, source_ref.as_deref(), inherited)?;
    let goal = s.focus.clone();
    let new_id_ = apply_write(ws, s, |nid| Command::Supersede {
        old_id: id.clone(),
        mem: NewMemory {
            id: nid,
            topic: topic.clone(),
            content: content.clone(),
            tags: tags.clone(),
            importance: importance.clone(),
            expires_at: expires_at.clone(),
            source_ref: source_ref.clone(),
            anchors: p.anchors.clone(),
            env: p.env.clone(),
        },
        reason: reason.clone(),
        goal: goal.clone(),
        uses: p.uses.clone(),
    })?;
    let mut out = vec![tr!("訂正完了。旧記録 `{id}` は履歴として原文を保持。\n新記録 id=`{new_id_}`。省略したmetadataは旧記録から継承しました。", "Corrected. The old record `{id}` keeps its original text as history.\nNew record id=`{new_id_}`. Omitted metadata was inherited from the old record.")];
    out.extend(after_write(ws, s, &p, &new_id_));
    Ok(out.join("\n"))
}

pub(super) fn supersede_context(ws: &mut Workspace, s: &mut Session, a: &A) -> R {
    let old_id = a.req("old_id")?;
    let content = a.req("content")?;
    let topic = topic_or_first_line(a.s("topic")?, &content);
    let reason = a.req("reason")?;
    let Some(old) = query::view(ws.conn(), &old_id).map_err(err)? else {
        return Err(tr!("置換対象が見つかりません: {old_id}", "Record to replace not found: {old_id}"));
    };
    let tags = a.strs("tags")?.unwrap_or(old.tags.clone());
    let importance = a.one_of("importance", IMPORTANCE)?.unwrap_or(old.importance.clone());
    let expires_at = match a.ttl()? {
        Some(e) => Some(e),
        None => old.expires_at.clone(),
    };
    let source_ref = a.s("source_ref")?.map(|x| x.trim().to_string()).filter(|x| !x.is_empty());
    let p = prepare(ws, s, a, source_ref.as_deref(), vec![])?;
    let goal = s.focus.clone();
    let nid = apply_write(ws, s, |nid| Command::Supersede {
        old_id: old_id.clone(),
        mem: NewMemory {
            id: nid,
            topic: topic.clone(),
            content: content.clone(),
            tags: tags.clone(),
            importance: importance.clone(),
            expires_at: expires_at.clone(),
            source_ref: source_ref.clone(),
            anchors: p.anchors.clone(),
            env: p.env.clone(),
        },
        reason: reason.clone(),
        goal: goal.clone(),
        uses: p.uses.clone(),
    })?;
    let mut out = vec![tr!("置換完了。\n旧記録 `{old_id}` は superseded（本文は残っています）。\n新記録 id=`{nid}`", "Replaced.\nThe old record `{old_id}` is superseded (its text is kept).\nNew record id=`{nid}`")];
    out.extend(after_write(ws, s, &p, &nid));
    Ok(out.join("\n"))
}

pub(super) fn simple(ws: &mut Workspace, s: &mut Session, a: &A, op: &str) -> R {
    let id = a.req("id")?;
    let reason = a.s("reason")?.unwrap_or_default();
    let cx = s.apply_ctx();
    match op {
        "retract" => {
            let r = ws.apply(&cx, Command::Retract { id: id.clone(), reason }).map_err(err)?;
            if r.detail["unchanged"] == true {
                Ok(tr!("記録 `{id}` は既に retracted です（変更なし）。", "Record `{id}` is already retracted (no change)."))
            } else {
                Ok(tr!("記録 `{id}` を retracted にしました。本文は消えていません。", "Retracted record `{id}`. Its text is not deleted."))
            }
        }
        _ => {
            let r = ws.apply(&cx, Command::Restore { id: id.clone(), reason }).map_err(err)?;
            if r.detail["unchanged"] == true {
                Ok(tr!("記録 `{id}` は既に active です（変更なし）。", "Record `{id}` is already active (no change)."))
            } else {
                Ok(tr!("記録 `{id}` を active に戻しました。", "Restored record `{id}` to active."))
            }
        }
    }
}

pub(super) fn change_importance(ws: &mut Workspace, s: &mut Session, a: &A) -> R {
    let id = a.req("id")?;
    let importance = a.one_of("importance", IMPORTANCE)?.ok_or(pick!("importance は必須です", "importance is required"))?;
    let reason = a.s("reason")?.unwrap_or_default();
    let r = ws.apply(&s.apply_ctx(), Command::ChangeImportance { id: id.clone(), importance, reason }).map_err(err)?;
    Ok(tr!("重要度を {} → {} に変更しました (`{id}`)。", "Changed importance {} → {} (`{id}`).", r.detail["from"].as_str().unwrap_or("?"), r.detail["to"].as_str().unwrap_or("?")))
}

pub(super) fn set_visibility(ws: &mut Workspace, s: &mut Session, a: &A) -> R {
    let id = a.req("id")?;
    let visibility = a.one_of("visibility", VISIBILITY)?.ok_or(pick!("visibility は必須です", "visibility is required"))?;
    let reason = a.s("reason")?.unwrap_or_default();
    let r = ws.apply(&s.apply_ctx(), Command::SetVisibility { id: id.clone(), visibility: visibility.clone(), reason }).map_err(err)?;
    if r.detail.get("unchanged").is_some() {
        return Ok(tr!("記録 `{id}` は既に {visibility} です。", "Record `{id}` is already {visibility}."));
    }
    Ok(tr!("visibility を {} → {} に変更しました (`{id}`)。", "Changed visibility {} → {} (`{id}`).", r.detail["from"].as_str().unwrap_or("?"), r.detail["to"].as_str().unwrap_or("?")))
}
