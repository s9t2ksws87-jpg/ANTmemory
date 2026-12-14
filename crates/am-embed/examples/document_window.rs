//! 実モデルで先頭800文字より後の違いがvectorへ反映されるかと、入力拡張の費用を見る。
use am_embed::{dot, prepare_legacy_text, Embedder};
use std::path::Path;
use std::time::Instant;

fn main() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap();
    let e = Embedder::load(&root.join("models/ruri-v3-70m")).expect("ruri-v3-70m and ONNX Runtime are required");
    let prefix = "画面上の一覧を確認して、記録した操作の順序を調べた。".repeat(130);
    let a = format!("{prefix}\n結論：坂道での接地振動はヒステリシスを導入して抑える。");
    let b = format!("{prefix}\n結論：メールの添付ファイルは暗号化して保存する。");
    assert_eq!(prepare_legacy_text("記録", &[], &a), prepare_legacy_text("記録", &[], &b));
    let prepared_a = e.prepare_document("記録", &[], &a);
    let prepared_b = e.prepare_document("記録", &[], &b);
    let va = e.embed_document(&prepared_a).unwrap();
    let vb = e.embed_document(&prepared_b).unwrap();
    assert_ne!(va, vb, "先頭が同じでも結論の違いがvectorに残る");
    let query = e.embed_query("坂道で接地振動を抑えるためのヒステリシス").unwrap();
    let bench = |text: &str| {
        let start = Instant::now();
        for _ in 0..3 { e.embed_document(text).unwrap(); }
        start.elapsed().as_secs_f64() * 1000.0 / 3.0
    };
    println!("model_id={}", e.model_id());
    println!("tail_changes_vector=true");
    println!("matching_tail_cosine={}", dot(&query, &va));
    println!("other_tail_cosine={}", dot(&query, &vb));
    println!("legacy_800_mean_ms={}", bench(&prepare_legacy_text("記録", &[], &a)));
    println!("modern_head_tail_mean_ms={}", bench(&prepared_a));
    println!("prepared_utf16_units={}", prepared_a.encode_utf16().count());
}
