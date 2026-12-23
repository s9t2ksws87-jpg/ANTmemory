//! 掲示中の全体目標の整理（保守用。Agentの道具ではない）。
//!
//! V6まで、一回の依頼も全体目標になっていた（実利用の部屋で掲示中115件）。残す物は作者が決め、ここはそれを反映するだけ。
//! 残さない札は作業の札にする。配下の作業がすべて終わっていれば、そのまま完了として下ろす。発言・配下・履歴は消さない。

use am_domain::{ApplyCtx, Command, GoalClose};
use am_store::Store;
use am_tools::goals::{last_moves, said, Tree};

pub fn run(slug: &str, keep: &[String], reason: Option<&str>, apply: bool) -> anyhow::Result<()> {
    let db = crate::ipc::layout()?.store_dir(slug).join("v4.db");
    let store = Store::open(&db, !apply)?;
    let mut ws = am_tools::Workspace::new(slug, None, store, None, None, &crate::ipc::build_id())?;
    let tree = Tree::load(&ws)?;
    let moves = last_moves(&ws)?;
    let overall = tree.overall_by_activity(&moves);
    let known: Vec<&str> = overall.iter().map(|(g, _)| g.id.as_str()).collect();
    if let Some(bad) = keep.iter().find(|k| !known.contains(&k.as_str())) {
        anyhow::bail!("{}", tr!("掲示中の全体目標に無い: {bad}", "Not a posted overall goal: {bad}"));
    }
    anyhow::ensure!(!apply || (!keep.is_empty() && reason.is_some()), "{}", pick!("--apply には --keep と --reason（ユーザーの言葉）が要る", "--apply needs --keep and --reason (the user's words)"));
    let mut plan: Vec<(String, bool)> = vec![];
    for (g, _) in &overall {
        let kids = tree.kids(Some(&g.id));
        let finished = !kids.is_empty() && tree.posted_descendants(&g.id).is_empty();
        let kept = keep.contains(&g.id);
        let mark = match (kept, finished) {
            (true, _) => pick!("残す", "keep"),
            (false, true) => pick!("作業の札にして完了", "work card, done"),
            (false, false) => pick!("作業の札にする", "work card"),
        };
        println!("{mark}\t{}\t{}\t{}\t{}\t{}", g.id, g.posted_at.get(..10).unwrap_or(&g.posted_at), g.posted_by, g.title, said(g, 200).unwrap_or_default());
        if !kept {
            plan.push((g.id.clone(), finished));
        }
    }
    println!("{}", tr!("掲示中 {}件、残す {}件", "{} posted, {} kept", overall.len(), keep.len()));
    if !apply {
        return Ok(());
    }
    let why = reason.unwrap_or_default();
    let cx = ApplyCtx { actor: "maintenance".into(), build: crate::ipc::build_id(), ..Default::default() };
    for (id, finished) in plan {
        let _d = ws.apply(&cx, Command::DemoteGoal { id: id.clone(), reason: why.into() })?;
        if finished {
            let reason = tr!("配下の作業がすべて終わっている。整理：{why}", "All work under it is finished. Tidied: {why}");
            let _c = ws.apply(&cx, Command::CloseGoal { id, how: GoalClose::Done, reason: Some(reason), utterance: None })?;
        }
    }
    println!("{}", pick!("反映した", "applied"));
    Ok(())
}
