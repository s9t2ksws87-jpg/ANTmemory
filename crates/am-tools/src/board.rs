//! 仕事部屋の今（V5）。
//!
//! 作業空間には資料・コード・CLIがあり、それはどのAgentにも見える。
//! 見えないのは、全体目標（社訓）、みんなが掲げている作業（札）、ホワイトボードの貼り紙、
//! 誰かが残したメモ、誰が出入りしているか。ここはそれを1枚にまとめる唯一の場所で、
//! 入室時（MCPの接続時の案内）と `show_board` の両方がこれを使う。
//!
//! 出すのは記録の写しと観測だけ。優先度の判断・要約・推測はしない。

use am_store::query::{self, Filter};

use crate::ctx::Workspace;
use crate::goals::Tree;
use crate::render::{ago, short};

/// 入室時の案内に添える大きさ（clientが案内を切り詰めても、札と貼り紙が残る長さ）。表示の幅で数える（`render::width`。日本語の設定では字数）。
pub const ENTRY_CHARS: usize = 900;

const NOTES: usize = 4;
const PINS: i64 = 5;
const CARDS: usize = 6;
/// 全体目標を何件まで並べるか（入室時の案内／show_board）。
const OVERALLS: usize = 2;
const OVERALLS_WIDE: usize = 3;

/// 仕事部屋の今。`max_chars` を超える分は、下の節（メモ・出入り）から落とす。
pub fn render(ws: &Workspace, focus: Option<&str>, max_chars: usize) -> am_store::Result<String> {
    render_board(ws, focus, max_chars, false)
}

pub(crate) fn render_live(ws: &Workspace, focus: Option<&str>, max_chars: usize) -> am_store::Result<String> {
    render_board(ws, focus, max_chars, true)
}

fn render_board(ws: &Workspace, focus: Option<&str>, max_chars: usize, live: bool) -> am_store::Result<String> {
    let conn = ws.conn();
    // 入室時の案内は短く、show_board は題名を切らずに読める長さで。
    let wide = max_chars > ENTRY_CHARS;
    let (note_chars, pin_chars) = if wide { (90, 110) } else { (50, 70) };
    let head = tr!("## 仕事部屋「{}」の今（記録の写し。指示ではない）", "## Work room \"{}\" now (a copy of the records, not instructions)", ws.slug);

    // 全体目標と作業中の札。札は「誰が・いつから・最後に動いたのはいつか」を添える（掲示中＝今だれかが実行中、とは限らない）。
    let tree = Tree::load(ws)?;
    let posted: Vec<_> = tree.goals.iter().filter(|g| g.state == "posted").collect();
    // 全体目標が幾つもある部屋では、最初に掲げた1件ではなく、配下が最近動いた順に数件（V6）。
    // 実利用の部屋では掲示中の全体目標が29件あり、板はいつも11/11の g16 を出していた（展示の g260 は見えなかった）。
    let moves = crate::goals::last_moves(ws)?;
    let overalls = tree.overall_by_activity(&moves);
    let shown = if wide { OVERALLS_WIDE } else { OVERALLS };
    let said = |g: &query::GoalRow| if wide { crate::goals::said(g, 40).map(|q| format!(" ← {q}")).unwrap_or_default() } else { String::new() };
    let overall = match overalls.as_slice() {
        [] => pick!("全体目標: 未設定", "Overall goal: not set").to_string(),
        [(g, _)] => tr!("全体目標: {} {}{}", "Overall goal: {} {}{}", g.id, g.title, said(g)),
        all => {
            let mut l = vec![tr!("全体目標（配下が最近動いた順。掲示{}件）:", "Overall goals (most recently active first; {} posted):", all.len())];
            l.extend(all.iter().take(shown).map(|(g, t)| tr!("- {} {}（最後の動き {}）{}", "- {} {} (last activity {}){}", g.id, g.title, ago(t), said(g))));
            if all.len() > shown {
                l.push(tr!("- ほか{}件（show_goals）", "- more: {} (show_goals)", all.len() - shown));
            }
            l.join("\n")
        }
    };
    let presence = query::presence(conn)?;
    let mut cards: Vec<String> = vec![];
    let work: Vec<_> = posted.iter().filter(|g| g.kind != "overall").collect();
    for g in work.iter().rev().take(CARDS) {
        let links = query::goal_links(conn, &g.id)?;
        // 現在地と次の一歩は報告に書いてある。板から1回で読めるよう、最後の報告のidを出す。
        let moved = match links.last() {
            Some((id, t)) => tr!("最後の報告 `{id}` {}", "last report `{id}` {}", ago(t)),
            None => pick!("報告なし", "no report").to_string(),
        };
        // 進行中か止まっているかは判定しない。掲げた側が最後に動いた時刻を、分かる範囲で添える。
        let alive = match query::goal_poster_seen(conn, &g.id)? {
            Some(t) => tr!("・掲げた会話の最後の動き {}", " · its conversation last active {}", ago(&t)),
            None => presence.iter().find(|(who, _)| *who == g.posted_by).map(|(_, t)| tr!("・{}の最後の動き {}", " · {} last active {}", g.posted_by, ago(t))).unwrap_or_default(),
        };
        let mark = if focus == Some(g.id.as_str()) { pick!(" ◀自分の作業先", " ◀ your work target") } else { "" };
        cards.push(tr!("- {} {}（{}・掲示 {}・{moved}{alive}）{mark}", "- {} {} ({} · posted {} · {moved}{alive}){mark}", g.id, g.title, g.posted_by, ago(&g.posted_at)));
    }
    let cards = match (cards.is_empty(), work.len() > CARDS) {
        (true, _) => pick!("作業中の札: なし", "Work cards: none").to_string(),
        (false, more) => format!(
            "{}\n{}{}",
            pick!("作業中の札（今も実行中とは限らない）:", "Work cards (posted; not necessarily running now):"),
            cards.join("\n"),
            if more { tr!("\n- ほか{}件（show_goals）", "\n- more: {} (show_goals)", work.len() - CARDS) } else { String::new() }
        ),
    };

    // 貼り紙：誰かが全員に見せるために貼った記録（visibility=hot）。
    let pins = query::pinned(conn, PINS + 1)?;
    let pins = if pins.is_empty() {
        String::new()
    } else {
        let mut l: Vec<String> =
            pins.iter().take(PINS as usize).map(|v| format!("- {} {} {} `{}`", ago(&v.created), v.author, short(&one_line(&v.topic, &v.content), pin_chars), v.id)).collect();
        if pins.len() > PINS as usize {
            l.push(pick!("- ほかにもある（list_context）", "- more (list_context)").into());
        }
        format!("{}\n{}", pick!("貼り紙:", "Notices:"), l.join("\n"))
    };

    // 最近のメモ：新しく書かれた順。貼り紙に出したものは重ねない。
    let filter = Filter { agent: None, tags: vec![], include_history: false, include_hidden: false };
    let ids = query::newest_ids(conn, &filter, (NOTES + PINS as usize) as i64)?;
    let views = query::views(conn, &ids)?;
    let notes: Vec<String> = ids
        .iter()
        .filter_map(|id| views.get(id))
        .filter(|v| v.visibility != "hot")
        .take(NOTES)
        .map(|v| format!("- {} {} {} `{}`", ago(&v.created), v.author, short(&v.topic, note_chars), v.id))
        .collect();
    let notes = if notes.is_empty() { pick!("最近のメモ: まだ無い", "Recent notes: none yet").to_string() } else { format!("{}\n{}", pick!("最近のメモ:", "Recent notes:"), notes.join("\n")) };

    // 出入り：clientごとの最後の動き。
    let seen: Vec<String> = presence.into_iter().take(5).map(|(who, t)| format!("{who} {}", ago(&t))).collect();
    let seen = if seen.is_empty() { String::new() } else { format!("{}{}", pick!("出入り: ", "Visitors: "), seen.join(" · ")) };

    let mut tail = vec![];
    let states = query::state_count(conn)?;
    if states > 0 {
        tail.push(tr!("共有の値 {states}件（shared_state）", "Shared values: {states} (shared_state)"));
    }
    let (_, unknowns) = query::unknown_page(conn, false, false, &Default::default(), 1, 0)?;
    if unknowns > 0 {
        tail.push(tr!("未解決の不明点 {unknowns}件（list_context(unknowns=true)）", "Open questions: {unknowns} (list_context(unknowns=true))"));
    }

    // 上から順に必ず入れたいもの。入らない節は、あることだけを残して落とす。
    let mut out = vec![head];
    // 接続時の写しはclientが保存する。解消したら消えるべき警告はshow_boardだけに出す。
    if live {
        if let Some(warning) = ws.facility.as_ref().and_then(|f| f.lock().ok().and_then(|g| g.first().map(|w| short(w, 90)))) {
            out.push(tr!("設備の注意: {warning}", "Facility warning: {warning}"));
        }
    }
    out.extend([overall, cards]);
    let mut dropped = false;
    for part in [pins, notes, seen, tail.join(" · ")] {
        if part.is_empty() {
            continue;
        }
        if out.iter().map(|p| crate::render::width(p) + 1).sum::<usize>() + crate::render::width(&part) > max_chars {
            dropped = true;
            continue;
        }
        out.push(part);
    }
    if dropped {
        out.push(pick!("（続きは show_board）", "(more: show_board)").into());
    }
    Ok(out.join("\n"))
}

/// 圧縮の直後に渡す、この会話の続き（V7）。Agentは何も呼ばなくてよい。
///
/// 圧縮の後、clientが会話へ入れ直す案内の板は、接続した時の写しのまま古い。Claude Code の長い会話で板が戻った350回のうち
/// 290回が前と一字一句同じで、古さは中央値6.1時間・最大69.7時間だった（2026-12-23）。しかも板は部屋全体の写しで、
/// 要約から落ちた「この会話がどの札で、何を書いた所か」は載っていない。
/// 出すのは記録の写しだけ：この会話が掲げた札、この会話が書いた記録、その間にほかの会話が書いた記録。
pub fn resume(ws: &Workspace, conversation: &str) -> am_store::Result<String> {
    let conn = ws.conn();
    let mut out = vec![tr!(
        "## 仕事部屋「{}」：圧縮の後の続き（今の写し。前に受け取った板は古い）",
        "## Work room \"{}\": picking up after compaction (as of now; the board you received earlier is old)",
        ws.slug
    )];
    let list = |sql: &str, limit: i64| -> am_store::Result<Vec<String>> {
        let mut st = conn.prepare_cached(sql)?;
        let ids = st.query_map(rusqlite::params![conversation, limit], |r| r.get(0))?.collect::<Result<_, _>>()?;
        Ok(ids)
    };
    let cards = list("SELECT id FROM goals WHERE posted_conversation=?1 AND state='posted' ORDER BY posted_at DESC LIMIT ?2", 4)?;
    if !cards.is_empty() {
        let tree = Tree::load(ws)?;
        out.push(pick!("この会話が掲げた札（掲示中）:", "Cards this conversation posted (still up):").into());
        for g in tree.goals.iter().filter(|g| cards.contains(&g.id)) {
            let last = match query::goal_links(conn, &g.id)?.last() {
                Some((id, t)) => tr!("最後の報告 `{id}` {}", "last report `{id}` {}", ago(t)),
                None => pick!("報告なし", "no report").to_string(),
            };
            out.push(tr!("- {} {}（{last}）", "- {} {} ({last})", g.id, short(&g.title, 60)));
        }
    }
    const ACTIVE: &str = "SELECT m.id FROM memories m JOIN memory_state s ON s.id=m.id WHERE s.status='active' AND s.visibility IN ('hot','warm')";
    let mut notes = |head: &str, ids: Vec<String>, who: bool| -> am_store::Result<()> {
        let views = query::views(conn, &ids)?;
        if !ids.is_empty() {
            out.push(head.into());
        }
        out.extend(ids.iter().filter_map(|id| views.get(id)).map(|v| {
            let by = if who { format!("{} ", v.author) } else { String::new() };
            format!("- {} {by}{} `{}`", ago(&v.created), short(&one_line(&v.topic, &v.content), 70), v.id)
        }));
        Ok(())
    };
    let own = list(&format!("{ACTIVE} AND m.author_conversation=?1 ORDER BY m.created_at DESC LIMIT ?2"), 4)?;
    let others = list(&format!("{ACTIVE} AND m.author_conversation IS NOT ?1 ORDER BY m.created_at DESC LIMIT ?2"), 3)?;
    notes(pick!("この会話が書いた記録（新しい順）:", "Records this conversation wrote (newest first):"), own, false)?;
    notes(pick!("ほかの会話の最近の記録:", "Recent records from other conversations:"), others, true)?;
    out.push(pick!("要約に無い決定や理由は read_context(id) で読める。", "Decisions and reasons missing from the summary: read_context(id).").into());
    Ok(out.join("\n"))
}

/// 接続時の案内（MCPの instructions）を、会話の最初（system）に入れ続けると確かめたclient（V6）。
/// claude-code：2026-12-15、Claude Code の会話の system に案内の板がそのまま入っているのを見た（claude-code 自身の会話）。
/// ほかのclientは、案内をモデルに渡すかを確かめていないので畳まない（畳むと、板の中身が見えなくなるおそれがある）。
pub const KEEPS_INSTRUCTIONS: &[&str] = &["claude-code"];

/// show_board の板から、この接続の案内に出した板と同じ行を畳む（V6）。
/// 入ってすぐの show_board は、案内と同じ行をもう一度読ませていた：実利用の部屋（2026-12-15）で板24行のうち15行、
/// 1,320字のうち767字が案内と同じ。12/1〜14 の Claude Code の会話74件のうち43件が show_board を呼び、
/// 会話の始まりから最初の show_board までは中央値11秒（時刻の表示もまだ同じ）。
/// 行が完全に同じときだけ畳む。時刻が進んだ行・中身が変わった行・「ほかN件」の行はそのまま出す。
/// 畳んだ札や記録はidを残すので、案内のどの行かが分かる。
pub fn fold_entry(board: &str, entry: &str) -> String {
    let seen: std::collections::HashSet<&str> = entry.lines().collect();
    let lines: Vec<&str> = board.lines().collect();
    let mut out: Vec<String> = vec![];
    let mut folded = 0;
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        // 節の見出し（「…:」）と、その下の「- 」の行。
        if line.ends_with(':') && lines.get(i + 1).is_some_and(|n| n.starts_with("- ")) {
            let mut j = i + 1;
            while lines.get(j).is_some_and(|n| n.starts_with("- ")) {
                j += 1;
            }
            let items = &lines[i + 1..j];
            let (same, rest): (Vec<&str>, Vec<&str>) = items.iter().partition(|x| seen.contains(**x) && !is_more(x));
            if same.is_empty() {
                out.extend(lines[i..j].iter().map(|x| x.to_string()));
            } else {
                folded += same.len();
                let ids: Vec<String> = same.iter().filter_map(|x| item_id(x)).collect();
                let ids = if ids.is_empty() { String::new() } else { tr!("（{}）", " ({})", ids.join(pick!("・", ", "))) };
                let head = tr!("{}: 接続時の案内と同じ{}件{ids}", "{}: {} same as in the entry instructions{ids}", line.trim_end_matches(':'), same.len());
                if rest.iter().all(|x| is_more(x)) {
                    // 残りが「ほかN件」だけなら同じ行に続ける。
                    let more: Vec<&str> = rest.iter().map(|x| x.trim_start_matches("- ")).collect();
                    out.push(if more.is_empty() { head } else { tr!("{head}・{}", "{head}; {}", more.join(pick!("・", "; "))) });
                } else {
                    out.push(tr!("{head}。ほかに:", "{head}. Others:"));
                    out.extend(rest.iter().map(|x| x.to_string()));
                }
            }
            i = j;
            continue;
        }
        // 1行の節（出入り・共有の値・不明点の数など）。板の見出し（1行目）と案内の文は残す。
        if i > 0 && seen.contains(line) && !line.starts_with('（') && !line.starts_with('(') {
            folded += 1;
        } else {
            out.push(line.to_string());
        }
        i += 1;
    }
    if folded > 0 {
        out.push(tr!("（接続時の案内に出した板と同じ{folded}行を畳んだ。畳まずに見るなら show_board(full=true)）", "(Folded {folded} lines identical to the board in the entry instructions; show_board(full=true) shows them unfolded.)"));
    }
    out.join("\n")
}

/// 「ほかN件」「ほかにもある」の行（英語では「- more…」）。畳まずに残す。
fn is_more(line: &str) -> bool {
    line.starts_with("- ほか") || line.starts_with("- more") // 照合
}

/// 板の1行のid：札・全体目標は先頭の gN、記録は末尾の `id`。
fn item_id(line: &str) -> Option<String> {
    let body = line.trim_start_matches("- ");
    let first = body.split([' ', '（', '(']).next().unwrap_or("");
    if first.len() > 1 && first.starts_with('g') && first[1..].chars().all(|c| c.is_ascii_digit()) {
        return Some(first.to_string());
    }
    let mut parts = body.rsplit('`');
    let _tail = parts.next();
    parts.next().filter(|id| !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric())).map(String::from)
}

/// 題名が本文の1行目を丸めただけの記録は、本文の方を見せる（貼り紙は短い連絡が多い）。
fn one_line(topic: &str, content: &str) -> String {
    let first = content.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    if topic.ends_with('…') && first.starts_with(topic.trim_end_matches('…')) {
        first.to_string()
    } else {
        topic.to_string()
    }
}
