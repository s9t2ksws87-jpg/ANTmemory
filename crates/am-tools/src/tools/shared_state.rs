//! 共有state（get/set/list）と、未解決の不明点の一覧。

use super::*;

pub(super) fn get_state(ws: &mut Workspace, a: &A) -> R {
    let key = a.req("key")?;
    match query::state_get(ws.conn(), &key).map_err(err)? {
        None => Ok("null".into()),
        Some((v, _)) => {
            let val: Value = serde_json::from_str(&v).unwrap_or(Value::String(v.clone()));
            Ok(serde_json::to_string_pretty(&val).expect("json"))
        }
    }
}

pub(super) fn set_state(ws: &mut Workspace, s: &mut Session, a: &A) -> R {
    let key = a.req("key")?;
    if !a.has("value") {
        return Err(pick!("value は必須です", "value is required").into());
    }
    let value = a.0.get("value").cloned().unwrap_or(Value::Null);
    let expected = if a.has("expected_value") { Some(a.0.get("expected_value").cloned().unwrap_or(Value::Null)) } else { None };
    let cas = expected.is_some();
    match ws.apply(&s.apply_ctx(), Command::SetState { key: key.clone(), value, expected }) {
        Ok(r) => {
            let at = r.detail["updated_at"].as_str().unwrap_or("").to_string();
            Ok(if cas { format!("State \"{key}\" atomically updated at {at}.") } else { format!("State \"{key}\" written at {at}.") })
        }
        Err(e @ StoreError::CasConflict { .. }) => Err(e.to_string()),
        Err(e) => Err(err(e)),
    }
}

pub(super) fn list_state(ws: &mut Workspace, a: &A) -> R {
    let q = a.s("query")?;
    let offset = a.int("offset", 0, i64::MAX)?.unwrap_or(0);
    let rows = query::state_list(ws.conn(), q.as_deref(), a.int("limit", 1, 500)?.unwrap_or(20), offset).map_err(err)?;
    let total = ws
        .conn()
        .query_row("SELECT count(*) FROM state WHERE ?1 IS NULL OR instr(key,?1)>0", [q.as_deref()], |r| r.get::<_, i64>(0))
        .map_err(|e| e.to_string())?;
    let lines = rows
        .iter()
        .map(|(k, v, at)| {
            let line = format!("- {k} · {} · {}", at.get(..10).unwrap_or(at), short(v, 120));
            (line, tr!("- {k}（値: shared_state(key)）", "- {k} (value: shared_state(key))"))
        })
        .collect::<Vec<_>>();
    Ok(inventory(&lines, total, offset, a.int("token_budget", 100, 1_000_000)?.unwrap_or(crate::render::budget::STATE as i64) as usize, "shared_state"))
}

pub(super) fn list_unknowns(ws: &mut Workspace, a: &A) -> R {
    let filter = Filter { agent: a.s("agent")?, tags: a.strs("tags")?.unwrap_or_default(), ..Default::default() };
    let candidates = a.b("candidates")?.unwrap_or(false);
    let resolved = a.b("include_resolved")?.unwrap_or(false);
    let history = a.b("include_history")?.unwrap_or(false);
    let offset = a.int("offset", 0, i64::MAX)?.unwrap_or(0);
    let budget = a.int("token_budget", 100, 1_000_000)?.unwrap_or(crate::render::budget::UNKNOWNS as i64) as usize;
    if candidates {
        if resolved || history { return Err(pick!("candidatesは現役本文の候補です。include_resolved/include_historyとは別に指定してください", "candidates lists current texts; pass include_resolved/include_history in a separate call").into()); }
        let (rows, total) = query::unknown_candidates_page(ws.conn(), &filter, a.int("limit", 1, 500)?.unwrap_or(10), offset).map_err(err)?;
        let label = pick!("本文中の不明点候補（未解決とは未判定・登録UNKNOWNとは別）。全文で否定・解決報告も確認してください。", "Possible open questions in record texts (not judged unresolved; separate from registered UNKNOWNs). Check the full text for denials and resolutions.");
        let lines = rows.iter().map(|v| {
            // 不明点の印。言語の設定に依らず、日本語と英語の両方で拾う（V6）。
            let excerpt = query_excerpts(&v.content, "Unknown 未確認 未検証 未解決 未確定 unverified unconfirmed unresolved", 160); // 照合
            let raw = Utf16Text::new(&v.content);
            let body = excerpt.ranges.iter().map(|&(a,b)| format!("[{a}:{b}] {}", raw.slice(a,b))).collect::<Vec<_>>().join(" ");
            let basic = format!("- `{}` {} {}{}", v.id, date(v), short(&v.topic, 60), flags(ws, v));
            (format!("{basic}\n  {body}"), basic)
        }).collect::<Vec<_>>();
        return Ok(format!("{label}\n{}", inventory(&lines, total, offset, budget.saturating_sub(estimate_tokens(label) + 1), "list_context")));
    }
    let (rows, total) = query::unknown_page(ws.conn(), resolved, history, &filter, a.int("limit", 1, 500)?.unwrap_or(10), offset).map_err(err)?;
    let lines = rows
        .iter()
        .map(|r| {
            let basic = format!("- `{}` {} {}{}", r.view.id, date(&r.view), short(&r.view.topic, 60), flags(ws, &r.view));
            let observed = observations(ws, &r.view).first().map(|o| format!("\n  {}", observation_line(o, 100))).unwrap_or_default();
            (format!("{basic}\n  {}{observed}", short(&r.view.content, 80)), format!("- `{}`{}", r.view.id, flags(ws, &r.view)))
        })
        .collect::<Vec<_>>();
    let hint = pick!("通常本文の不明点候補も調べる: list_context(candidates=true)", "Also check possible open questions in ordinary texts: list_context(candidates=true)");
    Ok(format!("{}\n{hint}", inventory(&lines, total, offset, budget.saturating_sub(estimate_tokens(hint) + 1), "list_context")))
}

// ─── 札 ─────────────────────────────────────────────────────────────────────
