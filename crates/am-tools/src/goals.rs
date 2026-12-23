//! 目標の札のツリー（設計案v2 §4・§8）。全体も差分も、同じ正本（goalsとgoal_*イベント）から作る。

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use am_domain::Basis;
use am_store::query::{self, GoalRow};

use crate::ctx::{Held, Level, Session, Workspace};
use crate::render::estimate_tokens;

/// C0・C1で、差分だけに頼らず全体を出し直す条件（§8.2）。
pub const REFRESH_AFTER: Duration = Duration::from_secs(30 * 60);
const REFRESH_CHANGES: usize = 10;

/// 常時見える二つのスローガン。詳細ツリーの表示済み判定とは独立。
pub fn summary(ws: &Workspace, s: &Session) -> am_store::Result<String> {
    let t = Tree::load(ws)?;
    let posted: Vec<_> = t.goals.iter().filter(|g| g.state == "posted").collect();
    let pins = query::pinned_count(ws.conn())?;
    if posted.is_empty() && pins == 0 {
        return Ok(String::new());
    }
    let pins = if pins > 0 { tr!("・貼り紙{pins}件", " · notices {pins}") } else { String::new() };
    // 全体目標が幾つも掲げられている部屋（実利用の部屋は29件）では、最初に掲げた物ではなく、最近動いた物を出す（V6）。
    let overall = t.overall_by_activity(&last_moves(ws)?);
    let a = match overall.first() {
        Some((g, _)) if overall.len() > 1 => tr!("{} {} ほか{}件", "{} {} (+{} more)", g.id, g.title, overall.len() - 1),
        Some((g, _)) => format!("{} {}", g.id, g.title),
        None => pick!("未設定", "not set").into(),
    };
    let work = s.focus.as_deref().and_then(|id| t.get(id)).map(|g| format!("{} {}", g.id, g.title)).unwrap_or_else(|| pick!("未選択", "none").into());
    // 掲げたまま動きの無い札は、他のAgentには今も進行中に見える。最後の動き（掲示か、札に付いた記録）からの日数だけを添える。
    let quiet = posted
        .iter()
        .map(|g| {
            let linked = query::goal_links(ws.conn(), &g.id).ok().and_then(|l| l.last().map(|x| x.1.clone())).unwrap_or_default();
            crate::useful::days_since(std::cmp::max(&linked, &g.posted_at))
        })
        .fold(0.0, f64::max);
    let quiet = if quiet >= 1.0 { tr!("・最も長く動きの無い札は{}日前から", " · quietest card idle for {} d", quiet as i64) } else { String::new() };
    // 案内を会話に入れないclientにも、検索のたびに部屋の見出しと入口（show_board）が届く。
    Ok(tr!("全体: {a} / 自分の作業先: {work}（掲示{}件{quiet}{pins}・部屋の今は show_board）", "Overall: {a} / Your work target: {work} ({} posted{quiet}{pins} · room now: show_board)", posted.len()))
}

/// 札ごとの最後の動き：掲示・下ろし・最後の報告（goal_links）の新しい方。
pub fn last_moves(ws: &Workspace) -> am_store::Result<HashMap<String, String>> {
    let links = query::goal_last_links(ws.conn())?;
    let goals = query::goals(ws.conn())?;
    Ok(goals
        .into_iter()
        .map(|g| {
            let mut t = g.posted_at.clone();
            for x in [g.closed_at.as_ref(), links.get(&g.id)].into_iter().flatten() {
                if *x > t {
                    t = x.clone();
                }
            }
            (g.id, t)
        })
        .collect())
}

pub struct Tree {
    pub goals: Vec<GoalRow>,
    by_id: HashMap<String, usize>,
    children: HashMap<Option<String>, Vec<usize>>,
}

impl Tree {
    pub fn load(ws: &Workspace) -> am_store::Result<Tree> {
        let goals = query::goals(ws.conn())?;
        let by_id = goals.iter().enumerate().map(|(i, g)| (g.id.clone(), i)).collect();
        let mut children: HashMap<Option<String>, Vec<usize>> = HashMap::new();
        for (i, g) in goals.iter().enumerate() {
            children.entry(g.parent.clone()).or_default().push(i);
        }
        // 全体目標を先に、その後は掲げた順。
        for v in children.values_mut() {
            v.sort_by(|a, b| (goals[*a].kind != "overall", &goals[*a].posted_at).cmp(&(goals[*b].kind != "overall", &goals[*b].posted_at)));
        }
        Ok(Tree { goals, by_id, children })
    }

    /// 最上位の札を、配下で最後に動いた時刻の新しい順に並べ替える（V6）。
    /// 掲げた順のままだと、一覧の1ページ目が何週間も前の札で埋まっていた（実利用の部屋の show_goals）。
    pub fn roots_by_activity(&mut self, moves: &HashMap<String, String>) {
        let mut roots = self.children.remove(&None).unwrap_or_default();
        let last: HashMap<usize, String> = roots.iter().map(|i| (*i, self.subtree_last(&self.goals[*i].id, moves))).collect();
        // 全体目標を先に、その後に親の無い作業の札（V7。俯瞰と目の前の物を混ぜない）。
        let work = |i: &usize| self.goals[*i].kind != "overall";
        roots.sort_by(|a, b| work(a).cmp(&work(b)).then(last[b].cmp(&last[a])).then(self.goals[*b].posted_at.cmp(&self.goals[*a].posted_at)));
        self.children.insert(None, roots);
    }

    /// 札と配下で、最後に動いた時刻（掲示・下ろし・報告の新しい方）。判定ではなく観測の時刻。
    pub fn subtree_last(&self, id: &str, moves: &HashMap<String, String>) -> String {
        self.subtree_ids(id).iter().filter_map(|g| moves.get(g)).max().cloned().unwrap_or_default()
    }

    /// 掲示中の全体目標を、配下で最後に動いた順に。
    pub fn overall_by_activity(&self, moves: &HashMap<String, String>) -> Vec<(&GoalRow, String)> {
        let mut v: Vec<(&GoalRow, String)> =
            self.goals.iter().filter(|g| g.state == "posted" && g.kind == "overall").map(|g| (g, self.subtree_last(&g.id, moves))).collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then(b.0.posted_at.cmp(&a.0.posted_at)));
        v
    }

    pub fn get(&self, id: &str) -> Option<&GoalRow> {
        self.by_id.get(id).map(|i| &self.goals[*i])
    }

    pub fn kids(&self, id: Option<&str>) -> Vec<&GoalRow> {
        self.children.get(&id.map(String::from)).map(|v| v.iter().map(|i| &self.goals[*i]).collect()).unwrap_or_default()
    }

    /// 根からの経路（`g1 徒競走 › g2 こんにゃく`）。
    pub fn path(&self, id: &str) -> String {
        let mut chain = vec![];
        let mut cur = self.get(id);
        let mut guard = 0;
        while let Some(g) = cur {
            chain.push(format!("{} {}", g.id, g.title));
            cur = g.parent.as_deref().and_then(|p| self.get(p));
            guard += 1;
            if guard > 50 {
                break;
            }
        }
        chain.reverse();
        chain.join(" › ")
    }

    pub fn subtree_ids(&self, id: &str) -> HashSet<String> {
        let mut out = HashSet::new();
        let mut stack = vec![id.to_string()];
        while let Some(x) = stack.pop() {
            if out.insert(x.clone()) {
                stack.extend(self.kids(Some(&x)).into_iter().map(|g| g.id.clone()));
            }
        }
        out
    }

    /// 掲示中の札が配下にある（自身を除く）。
    pub fn posted_descendants(&self, id: &str) -> Vec<String> {
        let mut v: Vec<String> = self.subtree_ids(id).into_iter().filter(|x| x != id && self.get(x).is_some_and(|g| g.state == "posted")).collect();
        v.sort();
        v
    }

    /// 一覧に出すか。掲示中・今回変化した・配下に掲示中の札がある（下ろした親の下の作業を隠さない。R3）。
    pub fn visible(&self, g: &GoalRow, changes: &HashMap<String, String>) -> bool {
        g.state == "posted" || changes.contains_key(&g.id) || !self.posted_descendants(&g.id).is_empty()
    }

    /// 根（焦点の札、無ければ最上位）。
    pub fn root_of(&self, id: &str) -> String {
        let mut cur = id.to_string();
        while let Some(p) = self.get(&cur).and_then(|g| g.parent.clone()) {
            cur = p;
        }
        cur
    }
}

/// 全体目標の根拠になったユーザーの言葉（照合した引用）。題はAgentが付けるので、並べて人がずれに気づけるようにする（V7）。
pub fn said(g: &GoalRow, chars: usize) -> Option<String> {
    let quote = g.basis.iter().find_map(|b| match b {
        am_domain::Basis::Utterance { quote, .. } => Some(quote),
        _ => None,
    })?;
    Some(tr!("「{}」", "\"{}\"", crate::render::short(&crate::utter::norm(quote), chars)))
}

pub fn state_mark(g: &GoalRow) -> String {
    match g.state.as_str() {
        "done" => pick!("✓完了", "✓done").into(),
        "dropped" => pick!("✗不要", "✗dropped").into(),
        "merged" => tr!("→統合 {}", "→merged into {}", g.merged_into.clone().unwrap_or_default()),
        _ => String::new(),
    }
}

fn line(t: &Tree, g: &GoalRow, depth: usize, focus: Option<&str>, change: Option<&str>) -> String {
    let kind = if g.kind == "overall" { pick!("（全体）", " (overall)") } else { "" };
    let kids = t.kids(Some(&g.id));
    let all_done = !kids.is_empty() && kids.iter().all(|k| k.state == "done");
    let mut s = format!("{}- {} {}{kind}", "  ".repeat(depth), g.id, g.title);
    let mark = state_mark(g);
    if !mark.is_empty() {
        s.push_str(&format!(" {mark}"));
    }
    if all_done && g.state == "posted" {
        s.push_str(pick!(" [子は全て完了]", " [all children done]"));
    }
    let closed = kids.iter().filter(|k| k.state != "posted").count();
    if closed > 0 && g.state == "posted" {
        s.push_str(&tr!(" (下ろした子{closed})", " ({closed} children closed)"));
    }
    if let Some(q) = (g.kind == "overall" && g.state == "posted").then(|| said(g, 40)).flatten() {
        s.push_str(&format!(" ← {q}"));
    }
    if focus == Some(g.id.as_str()) {
        s.push_str(pick!(" ◀焦点", " ◀ focus"));
    }
    if let Some(c) = change {
        s.push_str(&tr!(" 〔{c}〕", " [{c}]"));
    }
    s
}

pub struct Rendered {
    pub text: String,
    pub complete: bool,
}

/// 掲げている札を深さ優先で出す。予算に入らない枝は、数と開き方を明示する（§8.3）。
pub fn render_full(t: &Tree, root: Option<&str>, focus: Option<&str>, changes: &HashMap<String, String>, budget: usize) -> Rendered {
    let mut lines: Vec<String> = vec![];
    let mut used = 0usize;
    let mut omitted: Vec<(String, usize)> = vec![];
    let tops: Vec<&GoalRow> = match root {
        Some(r) => t.get(r).into_iter().collect(),
        None => t.kids(None).into_iter().filter(|g| t.visible(g, changes)).collect(),
    };
    #[allow(clippy::too_many_arguments)]
    fn walk<'a>(
        t: &'a Tree,
        g: &'a GoalRow,
        depth: usize,
        focus: Option<&str>,
        changes: &HashMap<String, String>,
        budget: usize,
        used: &mut usize,
        lines: &mut Vec<String>,
        omitted: &mut Vec<(String, usize)>,
    ) {
        let l = line(t, g, depth, focus, changes.get(&g.id).map(|s| s.as_str()));
        let cost = estimate_tokens(&l) + 1;
        if *used + cost > budget {
            fn count(t: &Tree, g: &GoalRow, changes: &HashMap<String, String>) -> usize {
                1 + t.kids(Some(&g.id)).into_iter().filter(|k| t.visible(k, changes)).map(|k| count(t, k, changes)).sum::<usize>()
            }
            omitted.push((g.id.clone(), count(t, g, changes)));
            return;
        }
        *used += cost;
        lines.push(l);
        for k in t.kids(Some(&g.id)) {
            // 下ろした札は、今回変化したものと、配下に掲示中の札があるものだけ出す（普段は親の行に数で出す）。
            if !t.visible(k, changes) {
                continue;
            }
            walk(t, k, depth + 1, focus, changes, budget, used, lines, omitted);
        }
    }
    for g in tops {
        walk(t, g, 0, focus, changes, budget, &mut used, &mut lines, &mut omitted);
    }
    let complete = omitted.is_empty();
    if !complete {
        let total: usize = omitted.iter().map(|(_, n)| n).sum();
        let detail = omitted.iter().take(3).map(|(id, n)| if *n == 1 { id.clone() } else { tr!("{id}(ほか子{}札)", "{id}(+{} child cards)", n - 1) }).collect::<Vec<_>>().join(" ");
        let first = &omitted[0].0;
        lines.push(tr!("残り{total}札: {detail} → show_goals(id=\"{first}\")", "{total} more cards: {detail} → show_goals(id=\"{first}\")"));
    }
    Rendered { text: lines.join("\n"), complete }
}

/// 候補（未確認）の行。正式な札とは分けて出す。
/// 引用が空なら、候補に留めた理由を出す（V6）。前は「← 引用「」」とだけ出て、何の候補か読めなかった。
pub fn proposals(ws: &Workspace) -> Vec<String> {
    let open = query::open_proposals(ws.conn()).unwrap_or_default();
    if open.is_empty() {
        return vec![];
    }
    let goals = query::goals(ws.conn()).unwrap_or_default();
    let title = |id: &str| goals.iter().find(|g| g.id == id).map(|g| format!(" {}", g.title)).unwrap_or_default();
    let why = |p: &query::ProposalRow| {
        if p.quote.trim().is_empty() {
            tr!("← 引用なし（{}）", "← no quote ({})", crate::render::short(p.reason.as_deref().unwrap_or(pick!("理由の記載なし", "no reason given")), 40))
        } else {
            tr!("← 引用「{}」", "← quote \"{}\"", crate::render::short(&p.quote, 60))
        }
    };
    // 片付けの手がかり（観測だけ）：同じ引用の前の候補と、引用が重なる掲示中の全体目標（V5の間に残った p1=p2・p4=p5・p7→g260）。
    let overlap = |a: &str, b: &str| {
        let (a, b) = (crate::utter::norm(a), crate::utter::norm(b));
        !a.is_empty() && !b.is_empty() && (a.contains(&b) || b.contains(&a))
    };
    let seen_as = |p: &query::ProposalRow| -> String {
        if p.action != "post" || p.quote.trim().is_empty() {
            return String::new();
        }
        let mut notes = vec![];
        if let Some(first) = open.iter().find(|q| q.action == "post" && q.created_at < p.created_at && crate::utter::norm(&q.quote) == crate::utter::norm(&p.quote)) {
            notes.push(tr!("{}と同じ引用", "same quote as {}", first.id));
        }
        let posted: Vec<&str> = goals
            .iter()
            .filter(|g| g.kind == "overall" && g.state == "posted")
            .filter(|g| g.basis.iter().any(|b| matches!(b, am_domain::Basis::Utterance { quote, .. } if overlap(quote, &p.quote))))
            .map(|g| g.id.as_str())
            .collect();
        if !posted.is_empty() {
            notes.push(tr!("引用の重なる全体目標 {} が掲示中", "overall goal {} with an overlapping quote is posted", posted.join(pick!("・", ", "))));
        }
        if notes.is_empty() { String::new() } else { tr!(" 〔{}〕", " [{}]", notes.join(pick!("。", "; "))) }
    };
    let mut out: Vec<String> = open
        .iter()
        .map(|p| match p.action.as_str() {
            "close" => {
                let g = p.goal_id.clone().unwrap_or_default();
                tr!("- 下ろす候補（未確認）: {} {g}{}（{}） {}", "- Proposed close (unconfirmed): {} {g}{} ({}) {}", p.id, title(&g), p.proposed_by, why(p))
            }
            _ => tr!("- 候補（未確認）: {} {}（{}） {}{}", "- Proposal (unconfirmed): {} {} ({}) {}{}", p.id, p.title.clone().unwrap_or_default(), p.proposed_by, why(p), seen_as(p)),
        })
        .collect();
    out.push(pick!("（要らなくなった候補は close_goal(id=\"p…\", reason=…) で片付く。行は消えない）", "(Settle a proposal that is no longer needed with close_goal(id=\"p…\", reason=…); its line is kept.)").into());
    out
}

fn change_label(kind: &str, g: Option<&GoalRow>) -> String {
    match (kind, g) {
        ("goal_posted", _) => pick!("＋新規", "+new").into(),
        ("goal_edited", _) => pick!("✎変更", "✎edited").into(),
        ("goal_closed", Some(g)) => state_mark(g),
        _ => pick!("変化", "changed").into(),
    }
}

/// 札の節と、それを返したときに保持する版。
/// 保持版は、呼んだ側が実際にこの文字列を応答に入れたときだけ確定する（R2）。
pub struct Section {
    pub text: String,
    pub held: Option<Held>,
}

impl Section {
    /// 応答に入れたことを確定する。
    pub fn commit(self, s: &mut Session) -> String {
        s.held = self.held;
        self.text
    }
}

/// 札の節。初めて・焦点が変わった・圧縮の後は全体、その後は差分（C2）か、経路つきの変化（C0・C1）。
/// `quiet`（普段の検索）では、札が無ければ何も出さず、変化が無ければ焦点の1行だけにする。
pub fn section(ws: &Workspace, s: &Session, level: Level, force_full: bool, budget: usize, quiet: bool) -> am_store::Result<Section> {
    let mut t = Tree::load(ws)?;
    t.roots_by_activity(&last_moves(ws)?);
    let last = query::last_seq(ws.conn())?;
    let props = proposals(ws);
    let focus = s.focus.clone().filter(|f| t.get(f).is_some());
    let mut head = if quiet { pick!("## 札", "## Cards").to_string() } else { tr!("## 札 連携:{}", "## Cards link:{}", level.as_str()) };
    if let Some(f) = &focus {
        head.push_str(&tr!(" 焦点: {}", " focus: {}", t.path(f)));
    }
    if t.goals.is_empty() && props.is_empty() {
        if quiet {
            return Ok(Section { text: String::new(), held: Some(Held { seq: last, full_at: Instant::now(), complete: true, root: None }) });
        }
        return Ok(Section {
            text: tr!("{head}\n札なし。全体目標は未設定（推測で埋めない）。今回の依頼で進める。作業目標は post_goal で掲げられる", "{head}\nNo cards. No overall goal is set (do not guess one). Proceed with this request; a work goal can be posted with post_goal"),
            held: Some(Held { seq: last, full_at: Instant::now(), complete: true, root: None }),
        });
    }
    let root = focus.as_deref().map(|f| t.root_of(f));
    let held = s.held.clone().filter(|h| h.root == root);
    let events = match &held {
        Some(h) => query::goal_events_since(ws.conn(), h.seq)?,
        None => vec![],
    };
    let mut changes: HashMap<String, String> = HashMap::new();
    for (_, kind, subject) in &events {
        changes.insert(subject.clone(), change_label(kind, t.get(subject)));
    }
    let need_full = force_full
        || held.is_none()
        || !held.as_ref().is_some_and(|h| h.complete)
        || (level != Level::C2 && (held.as_ref().is_some_and(|h| h.full_at.elapsed() > REFRESH_AFTER) || changes.len() > REFRESH_CHANGES))
        || (level == Level::C2 && changes.len() > REFRESH_CHANGES * 3);
    let mut out = vec![head];
    let new_held = if need_full {
        let r = render_full(&t, root.as_deref(), focus.as_deref(), &changes, budget);
        out.push(r.text);
        Some(Held { seq: last, full_at: Instant::now(), complete: r.complete, root })
    } else if changes.is_empty() {
        let held = held.map(|h| Held { seq: last, ..h });
        if quiet && props.is_empty() {
            let text = focus.as_deref().map(|f| tr!("焦点の札: {}（変化なし。全体は show_goals）", "Focus card: {} (no change; all cards: show_goals)", t.path(f))).unwrap_or_default();
            return Ok(Section { text, held });
        }
        out.push(pick!("札: 前回の表示から変化なし（全体は show_goals）", "Cards: no change since last shown (all cards: show_goals)").to_string());
        held
    } else {
        // 差分。どの行にも親への経路を付け、下ろした札は印で分かるようにする。
        let scope: Option<HashSet<String>> = root.as_deref().map(|r| t.subtree_ids(r));
        let mut lines = vec![tr!("札の差分（前回の表示から{}件）:", "Card changes ({} since last shown):", changes.len())];
        for (id, label) in &changes {
            if scope.as_ref().is_some_and(|sc| !sc.contains(id)) {
                continue;
            }
            lines.push(tr!("- {} 〔{label}〕", "- {} [{label}]", t.path(id)));
        }
        out.push(lines.join("\n"));
        held.map(|h| Held { seq: last, ..h })
    };
    if !props.is_empty() {
        out.push(props.join("\n"));
    }
    // 普段の検索で、掲げている札が無い（下ろした札だけ）なら見出しも出さない。
    if quiet && out.iter().skip(1).all(|l| l.trim().is_empty()) {
        return Ok(Section { text: String::new(), held: new_held });
    }
    Ok(Section { text: out.join("\n"), held: new_held })
}

/// 根拠の表示（show_goals の詳細）。
pub fn basis_lines(ws: &Workspace, g: &GoalRow) -> Vec<String> {
    let mut out = vec![];
    for b in &g.basis {
        match b {
            Basis::Utterance { utterance_id, quote } => {
                let src = query::utterance(ws.conn(), utterance_id)
                    .ok()
                    .flatten()
                    .map(|(client, session, file, line, _)| tr!("{client} 会話{session} {file}:{line}", "{client} conversation {session} {file}:{line}"))
                    .unwrap_or_else(|| pick!("照合記録なし", "no match record").into());
                out.push(tr!("根拠: ユーザー発言（照合済み）「{quote}」 ← {src}", "Basis: the user's words (verified) \"{quote}\" ← {src}"));
            }
            Basis::UnverifiedQuote { quote } => out.push(tr!("根拠: 引用（会話ログで照合できなかった）「{quote}」", "Basis: quote (not found in the conversation log) \"{quote}\"")),
            Basis::Parent { goal_id } => out.push(tr!("根拠: 親の札 {goal_id}", "Basis: parent card {goal_id}")),
            Basis::Initiative { note, from } => {
                let f = from.as_deref().map(|x| tr!("（元の記憶 {x}）", " (from record {x})")).unwrap_or_default();
                out.push(tr!("根拠: Agentの判断「{note}」{f}", "Basis: the agent's judgment \"{note}\"{f}"));
            }
        }
    }
    if g.kind != "overall" {
        out.push(pick!("札の名前はAgentの言い換え。原文は根拠を辿る", "A card name is the agent's paraphrase; follow the basis for the original words").into());
    }
    out
}
