//! Read-only calibration probe: cargo run -p am-tools --example search_scores -- <root> <db> <query>...
use std::path::PathBuf;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 3 { return Err("expected <ANTmemory root> <db> <query>...".into()); }
    let root = PathBuf::from(&args[0]);
    let embed = am_embed::Embedder::load(&am_embed::default_model_dir(&root))?;
    let db = rusqlite::Connection::open_with_flags(&args[1], rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let vectors = am_store::query::vectors(&db, embed.model_id(), &Default::default())?;
    for query in &args[2..] {
        let q = embed.embed_query(query)?;
        let mut scores: Vec<_> = vectors.iter().map(|(id, v)| (id, am_embed::dot(&q, &am_embed::from_blob(v)) as f64)).collect();
        scores.sort_by(|a,b| b.1.total_cmp(&a.1));
        let mean = scores.iter().map(|s| s.1).sum::<f64>() / scores.len().max(1) as f64;
        let sd = (scores.iter().map(|s| (s.1 - mean).powi(2)).sum::<f64>() / scores.len().max(1) as f64).sqrt();
        println!("{}", serde_json::json!({"query":query,"count":scores.len(),"mean":mean,"sd":sd,"top":scores.iter().take(5).collect::<Vec<_>>() }));
    }
    Ok(())
}
