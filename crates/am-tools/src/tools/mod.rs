//! V5の12 toolと旧名の互換経路。畳んだ引数は操作の選択前に検証する。
//!
//! DBを変えるのは `Workspace::apply`（= `Store::apply`）だけ。ここでは引数を確かめ、
//! 命令を作り、結果を文字にする。

use std::collections::HashSet;
use std::time::Instant;

use am_domain::{Basis, Command, GoalClose, Lineage, NewGoal, NewMemory, ReadRecord, SearchRecord, UseRecord};
use am_store::query::{self, Filter, MemoryView};
use am_store::StoreError;
use rusqlite::OptionalExtension;
use serde_json::{json, Value};

use crate::anchorview;
use crate::ctx::{new_id, Level, Session, Workspace};
use crate::goals::{self, Tree};
use crate::render::{dots, estimate_tokens, query_excerpts, short, Utf16Text};
use crate::search::{self, SearchArgs};
use crate::useful;
use crate::utter;

mod cards;
mod catalog;
mod reading;
mod searching;
mod shared_state;
mod writing;

pub(crate) use cards::closing_check;
pub use cards::quote_target;
use cards::{close_goal, post_goal, show_board, show_goals};
pub use catalog::{instructions, list, FOLDED};
use reading::{history, inventory, list_context, read_context};
use searching::search_context;
use shared_state::{get_state, list_state, list_unknowns, set_state};
use writing::{change_importance, correct_context, observe_context, set_visibility, simple, supersede_context, write_context};

pub struct ToolResult {
    pub text: String,
    pub is_error: bool,
}

type R = Result<String, String>;

fn err(e: StoreError) -> String {
    e.to_string()
}

const IMPORTANCE: &[&str] = &["low", "medium", "high", "critical"];
const VISIBILITY: &[&str] = &["hot", "warm", "cold", "archive"];

/// 引数の読取り。型が違えば理由を返す（黙って既定値にしない）。
struct A<'a>(&'a Value, Option<usize>);

impl A<'_> {
    fn raw(&self, k: &str) -> Option<&Value> {
        self.0.get(k).filter(|v| !v.is_null())
    }
    fn has(&self, k: &str) -> bool {
        self.0.get(k).is_some()
    }
    fn s(&self, k: &str) -> Result<Option<String>, String> {
        match self.raw(k) {
            None => Ok(None),
            Some(Value::String(s)) => Ok(Some(s.clone())),
            Some(_) => Err(tr!("{k} は文字列で渡してください", "Pass {k} as a string")),
        }
    }
    fn req(&self, k: &str) -> Result<String, String> {
        self.s(k)?.ok_or_else(|| tr!("{k} は必須です", "{k} is required"))
    }
    fn b(&self, k: &str) -> Result<Option<bool>, String> {
        match self.raw(k) {
            None => Ok(None),
            Some(Value::Bool(b)) => Ok(Some(*b)),
            Some(_) => Err(tr!("{k} は true / false で渡してください", "Pass {k} as true / false")),
        }
    }
    fn n(&self, k: &str) -> Result<Option<f64>, String> {
        match self.raw(k) {
            None => Ok(None),
            Some(Value::Number(n)) => Ok(n.as_f64()),
            Some(_) => Err(tr!("{k} は数で渡してください", "Pass {k} as a number")),
        }
    }
    fn int(&self, k: &str, min: i64, max: i64) -> Result<Option<i64>, String> {
        let requested = match self.n(k)? {
            None => None,
            Some(f) if f.fract() == 0.0 && f >= min as f64 && f <= max as f64 => Some(f as i64),
            Some(f) => return Err(tr!("{k} は {min}〜{max} の整数で渡してください（{f}）", "Pass {k} as an integer from {min} to {max} ({f})")),
        };
        // 公開の最小値を満たす引数を検証した後で、通知に使った分だけ本文の表示予算を減らす。
        Ok(if k == "token_budget" { self.1.map(|b| b as i64).or(requested) } else { requested })
    }
    fn strs(&self, k: &str) -> Result<Option<Vec<String>>, String> {
        match self.raw(k) {
            None => Ok(None),
            Some(Value::Array(a)) => a
                .iter()
                .map(|v| v.as_str().map(String::from).ok_or_else(|| tr!("{k} は文字列の配列で渡してください", "Pass {k} as an array of strings")))
                .collect::<Result<Vec<_>, _>>()
                .map(Some),
            Some(Value::String(s)) => Ok(Some(vec![s.clone()])),
            Some(_) => Err(tr!("{k} は文字列の配列で渡してください", "Pass {k} as an array of strings")),
        }
    }
    fn one_of(&self, k: &str, allowed: &[&str]) -> Result<Option<String>, String> {
        match self.s(k)? {
            Some(v) if !allowed.contains(&v.as_str()) => Err(tr!("{k} は {} のどれか（{v}）", "{k} must be one of {} ({v})", allowed.join(" / "))),
            v => Ok(v),
        }
    }
    fn ttl(&self) -> Result<Option<String>, String> {
        match self.n("ttl_days")? {
            None => Ok(None),
            // 上限は100年。時刻の加算は溢れを確かめる（過大な値で接続処理をpanicさせない）。
            Some(d) if d > 0.0 && d <= TTL_MAX_DAYS => chrono::Duration::try_milliseconds((d * 86_400_000.0) as i64)
                .and_then(|span| chrono::Utc::now().checked_add_signed(span))
                .map(|t| Some(t.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)))
                .ok_or_else(|| tr!("ttl_days が大きすぎる（{d}）", "ttl_days is too large ({d})")),
            Some(d) if d > TTL_MAX_DAYS => Err(tr!("ttl_days は {TTL_MAX_DAYS} 日（100年）までで渡してください（{d}）", "Pass ttl_days up to {TTL_MAX_DAYS} days (100 years) ({d})")),
            Some(_) => Err(pick!("ttl_days は正の数で渡してください", "Pass ttl_days as a positive number").into()),
        }
    }
}

const TTL_MAX_DAYS: f64 = 36_500.0;

pub fn call(ws: &mut Workspace, s: &mut Session, name: &str, args: &Value) -> ToolResult {
    // get_stateはCASへ渡すRaw JSON値。注意を混ぜず、次の成功した整形応答まで通知を保持する。
    if raw_state_read(name, args) {
        return call_inner(ws, s, name, args);
    }
    let Some(notice) = s.workspace_notice.clone() else {
        return call_inner(ws, s, name, args);
    };
    // 接続先は最初の成功した整形応答で知らせる。長いパスの説明より実際の結果に予算を残す。
    let default = match name {
        "search_context" => Some(if args["full_content"] == true { 4000 } else { 1000 }),
        "list_context" | "show_goals" => Some(1200),
        "list_unknowns" | "list_state" | "shared_state" => Some(1000),
        _ => None,
    };
    let minimum = if name == "search_context" { 50 } else { 100 };
    let budget = match A(args, None).int("token_budget", minimum, 1_000_000) {
        Ok(requested) => requested.map(|b| b as usize).or(default),
        // 不正な公開引数は通常の診断へ回し、必須の注意は消費しない。
        Err(_) => return call_inner(ws, s, name, args),
    };
    let verbose = args["verbose"] == true;
    let notice_budget = match (budget, verbose) {
        (Some(b), true) => b / 3,
        (Some(b), false) => (b / 4).min(48),
        (None, true) => 256,
        (None, false) => 48,
    };
    let notice = crate::workspace::bounded_notice(&notice, notice_budget, verbose);
    if let Some(budget) = budget {
        let reserved = estimate_tokens(&notice) + 2;
        s.response_budget = Some(budget.saturating_sub(reserved));
    }
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| call_inner(ws, s, name, args)));
    s.response_budget = None;
    let mut r = match result {
        Ok(result) => result,
        Err(panic) => std::panic::resume_unwind(panic),
    };
    r.text = format!("{notice}\n\n{}", r.text);
    if !r.is_error {
        s.workspace_notice = None;
    }
    r
}

/// 1回のtool呼出しで、取手の履歴照合（改名を辿るgit）に使ってよい時間。
/// 検索は複数の記憶の取手を並べるので短く、read_context は1つの記憶を詳しく見るので長めにする。
const ANCHOR_BUDGET_SEARCH: std::time::Duration = std::time::Duration::from_millis(1500);
const ANCHOR_BUDGET_READ: std::time::Duration = std::time::Duration::from_secs(5);

/// 共有の値をRaw JSONで読む呼出し（`shared_state(key)`、v4までの `get_state`）。応答はCASへそのまま渡せる値だけにする。
fn raw_state_read(name: &str, args: &Value) -> bool {
    name == "get_state" || (name == "shared_state" && args.get("key").is_some() && args.get("value").is_none())
}

fn call_inner(ws: &mut Workspace, s: &mut Session, name: &str, args: &Value) -> ToolResult {
    // Reset the deadline even if the operation unwinds into the MCP panic handler.
    let budget = if name == "read_context" { ANCHOR_BUDGET_READ } else { ANCHOR_BUDGET_SEARCH };
    ws.anchor_observations = Some(vec![]);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        ws.with_anchor_budget(Some(budget), |ws| call_body(ws, s, name, args))
    }));
    let observations = ws.anchor_observations.take().unwrap_or_default();
    let mut result = match result {
        Ok(r) => r,
        Err(panic) => std::panic::resume_unwind(panic),
    };
    if !result.is_error && !observations.is_empty() {
        if let Err(e) = ws.apply(&s.apply_ctx(), Command::RecordAnchorObservations(observations)) {
            // Raw値のget_stateには到達しない。保存失敗を成功として隠さない。
            result.text = tr!("現物の観測履歴を保存できませんでした: {e}。検索・読取り自体の履歴は記録済みの場合があります。", "Could not save the observation history of the files: {e}. The search/read history itself may already be recorded.");
            result.is_error = true;
        }
    }
    result
}

fn call_body(ws: &mut Workspace, s: &mut Session, name: &str, args: &Value) -> ToolResult {
    let response_budget = s.response_budget.take();
    // 長く続く接続でも期限切れを見落とさない（v3は毎回 expireDueChunks を呼んでいた）。
    if let Err(e) = expire_due(ws, s) {
        return ToolResult { text: tr!("エラー: {e}", "Error: {e}"), is_error: true };
    }
    s.sync_generation(ws);
    s.restore_focus(ws);
    // 他の接続が下ろした札へ、新しい作業を暗黙に結び付けない。
    if s.focus
        .as_ref()
        .is_some_and(|id| ws.conn().query_row("SELECT state FROM goals WHERE id=?1", [id], |r| r.get::<_, String>(0)).ok().as_deref() != Some("posted"))
    {
        s.focus = None;
    }
    let a = A(args, response_budget);
    if let Err(e) = validate_route(name, &a) {
        return ToolResult { text: tr!("エラー: {e}", "Error: {e}"), is_error: true };
    }
    let r = match name {
        "search_context" => search_context(ws, s, &a),
        "write_context" if a.raw("kind").is_some() || a.raw("parent_id").is_some() || a.b("resolves_unknown") == Ok(Some(true)) => observe_context(ws, s, &a),
        "write_context" => write_context(ws, s, &a),
        // V5：同じ動作は1つのtoolに畳む。v4までの名前（catalog::FOLDED）も下で同じ処理へ行く。
        "read_context" if a.b("history") == Ok(Some(true)) => history(ws, &a),
        "read_context" => read_context(ws, s, &a),
        "list_context" if a.b("unknowns") == Ok(Some(true)) || a.b("candidates") == Ok(Some(true)) => list_unknowns(ws, &a),
        "list_context" => list_context(ws, &a),
        "retract_context" if a.b("restore") == Ok(Some(true)) => simple(ws, s, &a, "restore"),
        "shared_state" if a.has("key") && a.has("value") => set_state(ws, s, &a),
        "shared_state" if a.has("key") => get_state(ws, &a),
        "shared_state" => list_state(ws, &a),
        "correct_context" => correct_context(ws, s, &a),
        "supersede_context" => supersede_context(ws, s, &a),
        "retract_context" => simple(ws, s, &a, "retract"),
        "restore_context" => simple(ws, s, &a, "restore"),
        "change_importance" => change_importance(ws, s, &a),
        "set_visibility" => set_visibility(ws, s, &a),
        "get_context_history" => history(ws, &a),
        "get_state" => get_state(ws, &a),
        "set_state" => set_state(ws, s, &a),
        "list_state" => list_state(ws, &a),
        "observe_context" => observe_context(ws, s, &a),
        "list_unknowns" => list_unknowns(ws, &a),
        "post_goal" => post_goal(ws, s, &a),
        "close_goal" => close_goal(ws, s, &a),
        "show_goals" => show_goals(ws, s, &a),
        "show_board" => show_board(ws, s, &a),
        other => Err(tr!("知らないtool: {other}", "Unknown tool: {other}")),
    };
    match r {
        Ok(mut text) => {
            let schema = list();
            // v4までの名前は、畳んだ先のtoolの引数で確かめる。
            let defined_by = match name {
                "observe_context" => "write_context",
                "supersede_context" => "correct_context",
                "restore_context" => "retract_context",
                "get_context_history" => "read_context",
                "list_unknowns" => "list_context",
                "get_state" | "set_state" | "list_state" => "shared_state",
                other => other,
            };
            let raw = raw_state_read(name, args);
            if let Some(def) = schema["tools"].as_array().and_then(|ts| ts.iter().find(|t| t["name"] == defined_by)) {
                if let Some(obj) = args.as_object() {
                    let extra: Vec<_> = obj
                        .keys()
                        .filter(|k| {
                            !def["inputSchema"]["properties"].as_object().is_some_and(|ps| ps.contains_key(*k))
                                && !catalog::QUIET_ARGS.contains(&k.as_str())
                                && !(name == "supersede_context" && k.as_str() == "old_id")
                        })
                        .collect();
                    if !extra.is_empty() {
                        if raw {
                            return ToolResult { text: tr!("未対応の引数: {}", "Unsupported arguments: {}", extra.into_iter().map(|k| short(k, 30)).take(5).collect::<Vec<_>>().join(", ")), is_error: true };
                        }
                        text.push_str(&tr!("\n未対応の引数: {}", "\nUnsupported arguments: {}", extra.into_iter().map(|k| short(k, 30)).take(5).collect::<Vec<_>>().join(", ")));
                    }
                }
            }
            ToolResult { text, is_error: false }
        }
        Err(e) if e.starts_with("CAS_CONFLICT") => ToolResult { text: e, is_error: true },
        Err(e) => ToolResult { text: tr!("エラー: {e}", "Error: {e}"), is_error: true },
    }
}

/// 不正なフラグで別の操作（特に撤回や書込）へ落ちないよう、分岐より先に検査する。
fn validate_route(name: &str, a: &A) -> Result<(), String> {
    let flags: &[&str] = match name {
        "write_context" => &["resolves_unknown"],
        "read_context" => &["history"],
        "list_context" => &["unknowns", "candidates"],
        "retract_context" => &["restore"],
        _ => &[],
    };
    for flag in flags { a.b(flag)?; }
    if name == "list_context" && a.b("unknowns")? == Some(true) && a.b("candidates")? == Some(true) {
        return Err(pick!("unknowns=true と candidates=true は別々に指定してください", "Pass unknowns=true and candidates=true in separate calls").into());
    }
    if name == "shared_state" {
        let key = a.s("key")?;
        if a.has("expected_value") && (key.is_none() || !a.has("value")) {
            return Err(pick!("expected_value には key と value が必要です", "expected_value needs key and value").into());
        }
        if a.has("value") && key.is_none() {
            return Err(pick!("value には key が必要です", "value needs key").into());
        }
        if a.has("key") && key.is_none() {
            return Err(pick!("key は文字列で渡してください", "Pass key as a string").into());
        }
        if key.is_some() && ["query", "offset", "limit", "token_budget"].iter().any(|k| a.has(k)) {
            return Err(pick!("key と一覧用の query / offset / limit / token_budget は同時指定できません", "key cannot be combined with the listing arguments query / offset / limit / token_budget").into());
        }
    }
    Ok(())
}

fn expire_due(ws: &mut Workspace, s: &Session) -> Result<(), String> {
    let due: bool = ws
        .conn()
        .query_row("SELECT EXISTS(SELECT 1 FROM memory_state WHERE status='active' AND expires_at IS NOT NULL AND expires_at <= ?1)", [am_store::now()], |r| {
            r.get(0)
        })
        .map_err(|e| e.to_string())?;
    if due {
        let mut cx = s.apply_ctx();
        cx.actor = "system".into();
        ws.apply(&cx, Command::ExpireDue).map_err(err)?.detail.get("expired").map(|_| ()).unwrap_or(());
    }
    Ok(())
}

// ─── 検索 ───────────────────────────────────────────────────────────────────


fn meta_line(v: &MemoryView) -> String {
    format!(
        "**id:** `{}` | **status:** {} | **visibility:** {} | **current:** {} | **created:** {} | **by:** {}",
        v.id,
        v.status,
        v.visibility,
        if v.current { "yes" } else { "no" },
        v.created,
        v.author
    )
}

/// その記録へ明示的に結ばれた、最も新しい記録（後継 `supersedes`・解決報告 `resolves`）。
fn related(ws: &Workspace, id: &str, kind: &str) -> Option<String> {
    ws.conn().query_row("SELECT src FROM relations WHERE dst=?1 AND kind=?2 ORDER BY created_at DESC LIMIT 1", [id, kind], |r| r.get(0)).ok()
}

// 通常の状態は省き、判断を変える状態・来歴は短く残す。
fn flags(ws: &Workspace, v: &MemoryView) -> String {
    let mut out = vec![];
    if v.status != "active" {
        out.push(v.status.clone());
    }
    if !v.current {
        out.push(pick!("履歴", "history").into());
    }
    if matches!(v.visibility.as_str(), "cold" | "archive") {
        out.push(v.visibility.clone());
    }
    if v.tags.iter().any(|t| t == "tk:hypothesis") {
        out.push(pick!("仮説", "hypothesis").into());
    }
    if v.tags.iter().any(|t| t == "tk:unknown") {
        let solved = related(ws, &v.id, "resolves");
        out.push(solved.map(|id| tr!("解決報告:{id}", "resolved by:{id}")).unwrap_or_else(|| pick!("未解決", "open").into()));
    }
    if let Some(observation) = observations(ws, v).first() {
        // idだけでは何が更新されたのか読めない（V7を使わせた codex・hermes が挙げた）。題も添える。
        out.push(tr!("再観測:{} {}", "re-observed:{} {}", observation.id, short(&observation.topic, 24)));
    }
    if let Some(id) = related(ws, &v.id, "supersedes") {
        out.push(tr!("後継:{id}", "replaced by:{id}"));
    }
    if out.is_empty() {
        String::new()
    } else {
        tr!(" 〔{}〕", " [{}]", out.join(pick!("・", ", ")))
    }
}

fn date(v: &MemoryView) -> &str {
    v.created.get(..10).unwrap_or(&v.created)
}

fn observations(ws: &Workspace, v: &MemoryView) -> Vec<MemoryView> {
    query::observations_of(ws.conn(), &v.id, 3).unwrap_or_default()
}

fn observation_line(v: &MemoryView, chars: usize) -> String {
    tr!("再観測: `{}` {} {} {} — {}", "Re-observed: `{}` {} {} {} — {}", v.id, date(v), v.author, short(&v.topic, 60), short(&v.content, chars))
}

/// 同じ現物を取手に持つ、後に書かれた有効な記録。古い判断を今のものとして読まないための手がかり。
/// 内容が続きか・置き換えかは推定しない（読む側が開いて確かめる）。
fn later_lines(ws: &Workspace, v: &MemoryView, limit: i64, chars: usize) -> Vec<String> {
    let Ok((rows, total)) = query::later_on_same_files(ws.conn(), &v.id, limit, ws.hub_cut()) else { return vec![] };
    let mut out: Vec<String> = rows
        .iter()
        .map(|r| {
            // 共通の取手は名前だけでなくパスで出す（V6）。「README.md」だけでは、部屋のどの README か分からず、
            // 2026-12-14 の確認では紹介動画の README も共通の記録を、2つのモデルとも「README.md だけ共通」と読んだ。
            // 長いパス（深い所）から2つまで。並びは表示の都合で、関係の強さの判定ではない。
            let mut paths = if r.paths.is_empty() { vec![r.path.clone()] } else { r.paths.clone() };
            paths.sort_by(|a, b| b.len().cmp(&a.len()).then(a.cmp(b)));
            let more = if paths.len() > 2 { tr!(" ほか{}", " +{}", paths.len() - 2) } else { String::new() };
            let shown: Vec<String> = paths.iter().take(2).map(|p| short(p, 60)).collect();
            tr!("`{}` {} {} {}（共通: {}{more}）", "`{}` {} {} {} (shared: {}{more})", r.id, r.created_at.get(..10).unwrap_or(&r.created_at), r.author, short(&r.topic, chars), shown.join(pick!("・", ", ")))
        })
        .collect();
    if total > rows.len() as i64 {
        out.push(tr!("ほか{}件", "{} more", total - rows.len() as i64));
    }
    out
}

/// 検索では短い印だけ（誰のどんな記録かは read_context が出す）。古い判断を今のものとして読まないための入口。
fn later_line(ws: &Workspace, v: &MemoryView) -> Option<String> {
    let (rows, total) = query::later_on_same_files(ws.conn(), &v.id, 1, ws.hub_cut()).ok()?;
    let newest = rows.first()?;
    let more = if total > 1 { tr!(" ほか{}件", " +{} more", total - 1) } else { String::new() };
    Some(tr!(" 〔同じ現物に後の記録:`{}`{more}〕", " [later record on the same files:`{}`{more}]", newest.id))
}

fn source_line(ws: &Workspace, v: &MemoryView, anchors: &[am_store::query::StoredAnchor]) -> Option<String> {
    let src = v.source_ref.as_ref()?;
    // source_ref 由来の同じ取手を表示している時だけ省く。別出典は残す。
    if anchors.iter().take(2).any(|a| a.raw == *src && matches!(a.anchor, am_domain::Anchor::File { .. })) {
        return None;
    }
    let root = ws.root.as_ref().map(|r| r.to_string_lossy().replace('\\', "/"));
    let norm = src.replace('\\', "/");
    let norm = norm.strip_prefix("file:///").unwrap_or(&norm);
    let shown = root.as_ref().and_then(|r| norm.strip_prefix(&format!("{r}/"))).unwrap_or(norm);
    Some(format!("source: {shown}"))
}

fn learned_line(l: &[(String, f64)]) -> Option<String> {
    if l.is_empty() {
        return None;
    }
    let tags = l.iter().take(4).map(|(t, s)| format!("#{t}{}", dots(*s))).collect::<Vec<_>>().join(" ");
    Some(tr!("**学習tags:** {tags}（使われた実績。事実の保証ではない）", "**Learned tags:** {tags} (from use; not a guarantee of fact)"))
}

fn set_focus(ws: &Workspace, s: &mut Session, goal: Option<String>) -> Result<bool, String> {
    let Some(g) = goal else { return Ok(false) };
    if g == "none" || g.is_empty() {
        let changed = s.focus.is_some();
        s.focus = None;
        return Ok(changed);
    }
    let t = Tree::load(ws).map_err(err)?;
    if t.get(&g).is_none() {
        return Err(tr!("札が無い: {g}（show_goals で一覧）", "No such card: {g} (list: show_goals)"));
    }
    if t.get(&g).is_some_and(|g| g.state != "posted") {
        return Err(tr!("札 {g} は下ろされている。閲覧は show_goals(id=\"{g}\")", "Card {g} is closed. View it with show_goals(id=\"{g}\")"));
    }
    let changed = s.focus.as_deref() != Some(g.as_str());
    s.focus = Some(g);
    Ok(changed)
}
