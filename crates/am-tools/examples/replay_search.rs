//! 過去の問いを、写しの部屋で流し直す（記録は書かない）。標準入力に {"id","query"} を1行ずつ、標準出力に候補と近さを1行ずつ。
//! 順位の式を変えるときに、前後を同じ問いで比べるための道具。使い方：`cargo run --release -p am-tools --example replay_search -- <v4.dbの写し> <ANTmemoryの置き場所>`

use std::io::{BufRead, Write};

use am_tools::search::{search, SearchArgs};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let (db, home) = (args.next().ok_or("db")?, args.next().ok_or("antmemory root")?);
    let store = am_store::Store::open(std::path::Path::new(&db), false)?;
    let e = am_embed::Embedder::load(&am_embed::model_dir(std::path::Path::new(&home)))?;
    let ws = am_tools::Workspace::new("replay", None, store, Some(std::sync::Arc::new(e)), None, "replay")?;
    let mut out = std::io::stdout().lock();
    for line in std::io::stdin().lock().lines() {
        let q: serde_json::Value = serde_json::from_str(&line?)?;
        let query = q["query"].as_str().unwrap_or("").to_string();
        let t = std::time::Instant::now();
        let r = search(&ws, &SearchArgs { query: query.clone(), filter: Default::default(), top_k: 1000, min_score: 0.0, mode: "hybrid".into() })?;
        let ms = t.elapsed().as_millis() as u64;
        let mut cos: Vec<f64> = vec![];
        if let Some(e) = &ws.embedder {
            let v = e.embed_query(&query)?;
            for (_, b) in am_store::query::vectors(ws.conn(), &ws.model_id, &Default::default())? {
                cos.push(am_embed::dot(&v, &am_embed::from_blob(&b)) as f64);
            }
        }
        let n = cos.len().max(1) as f64;
        let mean = cos.iter().sum::<f64>() / n;
        let sd = (cos.iter().map(|c| (c - mean).powi(2)).sum::<f64>() / n).sqrt();
        let hits: Vec<_> = r.hits.iter().map(|h| serde_json::json!([h.id, h.score, h.reasons])).collect();
        writeln!(out, "{}", serde_json::json!({"id": q["id"], "ms": ms, "terms": r.terms, "recent": r.semantic.recent, "hits": hits, "nothing": r.nothing, "absent": r.absent, "near": r.near,
            "cos": [cos.iter().copied().fold(0.0, f64::max), mean, sd]}))?;
    }
    Ok(())
}
