//! 表示の部品。v3の search-output.mjs の見積りと抜粋を移したもの。

use crate::terms::query_terms;

/// tokenの概算。ASCII は 2.8 字で 1token、それ以外（日本語・全角の記号など）は 1 字（UTF-16 の単位）で 1.16token。
///
/// V6（2026-12-15）で実際の token に合わせた。v3 からの式（CJK 1 字=1、他 4 字=1）は、Claude Code（Opus 5.5）の
/// 会話記録の usage で数えた実 token より 3〜5 割少なかった（接続時の案内 996 字：式 603・実 788、検索 1 回 1,412 字：式 839・実 1,177、
/// 道具の定義の英語の JSON 3,734 字：式 1,028・実 1,487）。全角の括弧・コロンを 4 字=1 に数え、id・パス・英語も軽く見ていた。
/// 日本語・英語・JSON の 7 つの実測に 2 つの係数を合わせ、誤差は −11〜+6%。
/// 他の Agent（GPT・Gemini）の tokenizer では数えていない。千分率の整数で計算し、同じ文字列には常に同じ値を返す。
/// 各toolの既定の応答の大きさ（実 token）。
/// V6（2026-12-15）で見積式を実 token に合わせた時、出す量は前と変えないよう、前の値（1000 など）を 1.4 倍にした。
/// 1.4 は検索の結果で測った比（実 1,177 ÷ 旧式 839）。前の値のまま新しい式にすると、実利用の部屋の写しで検索の既定が
/// 4件中3件→2件に減り（`search_context("トレーラー")`）、試験（Sonnet・Hermes の3回）では検索の回数が 3〜4 → 5 回に増えて、
/// toolの応答の合計は減らなかった（12,764〜16,833字。前の式で 14,572〜18,607字）。
/// 開かれた記録の順位は 1位153・2位73・3位53・4位35件（実利用の部屋 442件）で、3・4位も読まれている。
pub mod budget {
    pub const SEARCH: usize = 1400;
    pub const SEARCH_FULL: usize = 5600;
    pub const BOARD: usize = 1300;
    pub const GOALS: usize = 1700;
    pub const LIST: usize = 1700;
    pub const HISTORY: usize = 2800;
    pub const ANCHORS: usize = 2800;
    pub const STATE: usize = 1400;
    pub const UNKNOWNS: usize = 1400;
}

pub fn estimate_tokens(text: &str) -> usize {
    let mut ascii = 0usize;
    let mut wide = 0usize;
    for c in text.chars() {
        if c.is_ascii() {
            ascii += 1;
        } else {
            wide += c.len_utf16();
        }
    }
    (wide * 1160 + ascii * 357).div_ceil(1000)
}

/// UTF-16の位置で区切った本文。表示の `[start:end]` はv3と同じくUTF-16の位置。
pub struct Utf16Text {
    units: Vec<u16>,
}

impl Utf16Text {
    pub fn new(s: &str) -> Self {
        Utf16Text { units: s.encode_utf16().collect() }
    }
    pub fn len(&self) -> usize {
        self.units.len()
    }
    pub fn is_empty(&self) -> bool {
        self.units.is_empty()
    }
    pub fn slice(&self, a: usize, b: usize) -> String {
        String::from_utf16_lossy(&self.units[a.min(self.len())..b.min(self.len())])
    }
    /// 指定位置を次の文字境界へ。部分読取りでもサロゲートを割らない。
    pub fn boundary(&self, i: usize) -> usize {
        let i = i.min(self.len());
        if self.is_low_surrogate(i) {
            i + 1
        } else {
            i
        }
    }
    fn is_low_surrogate(&self, i: usize) -> bool {
        self.units.get(i).is_some_and(|u| (0xDC00..=0xDFFF).contains(u))
    }

    /// 文の途中で切る終わりを、近い区切りの直後まで戻す（V6）。区切りが無ければそのまま。
    /// 抜粋が「編集の場（Premiere・D」のように語の途中で切れ、続きを読みに行く手間が増えていた（2026-12-14 claude-code）。
    /// 戻すのは `lo..end` の長さの3割まで（中身を削りすぎない）。強い区切り（文末・改行）→読点→中黒・空白・閉じ括弧の順に探す。
    pub fn soft_end(&self, lo: usize, end: usize) -> usize {
        let end = end.min(self.len());
        let window = (end.saturating_sub(lo)) * 3 / 10;
        for class in SOFT_BREAKS {
            if let Some(i) = (end.saturating_sub(window).max(lo + 1)..=end).rev().find(|i| self.units.get(i - 1).is_some_and(|u| class.contains(u))) {
                return i;
            }
        }
        end
    }

    /// 文の途中から始まる抜粋の始まりを、近い区切りの直後まで進める（V6）。`start..hi` の3割まで。
    pub fn soft_start(&self, start: usize, hi: usize) -> usize {
        let hi = hi.min(self.len());
        let window = (hi.saturating_sub(start)) * 3 / 10;
        for class in SOFT_BREAKS {
            if let Some(i) = (start..(start + window).min(hi)).find(|i| self.units.get(*i).is_some_and(|u| class.contains(u))) {
                return i + 1;
            }
        }
        start
    }
}

/// 区切りの強さの順。どれもBMPの1単位なので、サロゲートを割らない。
const SOFT_BREAKS: [&[u16]; 3] = [
    &[0x3002, 0xFF01, 0xFF1F, 0x21, 0x3F, 0x0A],                        // 。！？!?改行
    &[0x3001, 0xFF0C, 0x2C, 0xFF1B, 0x3B, 0xFF1A, 0x3A],                // 、，,；;：:
    &[0x30FB, 0x20, 0x3000, 0xFF09, 0x29, 0x300D, 0x300F, 0x3011, 0x5D], // ・ 空白 全角空白 ）)」』】]
];

pub struct Excerpt {
    pub complete: bool,
    pub ranges: Vec<(usize, usize)>,
}

fn caveat_index(s: &str) -> Option<usize> {
    // 英語の記録の注意書きも拾う（V6）。言語の設定に依らない（日本語の部屋に英語の記録があっても同じ）。
    const WORDS: &[&str] = &[
        "未決定", "未調査", "未確認", "未修正", "未接続", "未対応", "ではない", "混同しない", "禁止", "ただし", "stop", "unknown", // 照合
        "unverified", "not verified", "not confirmed", "not yet", "however", "do not", "don't", "must not", "tbd",
    ];
    let folded = s.to_lowercase();
    WORDS.iter().filter_map(|w| folded.find(w)).min().map(|byte| folded[..byte].encode_utf16().count())
}

/// 問いの語を含む文と、制約（ただし・禁止・未確認…）を含む文を、原文のまま抜き出す。
pub fn query_excerpts(content: &str, query: &str, limit: usize) -> Excerpt {
    let text = Utf16Text::new(content);
    if text.len() <= limit {
        return Excerpt { complete: true, ranges: vec![(0, text.len())] };
    }
    let terms = query_terms(query);
    let is_end = |c: char| matches!(c, '。' | '！' | '？' | '!' | '?' | '\n');
    // 文：終わりの記号以外が続き、その後に終わりの記号が続く区間（v3の正規表現と同じ）。
    struct Sent {
        start: usize,
        end: usize,
        hits: Vec<String>,
        caveat: Option<usize>,
    }
    let mut sents: Vec<Sent> = vec![];
    let chars: Vec<char> = content.chars().collect();
    let mut pos16 = 0usize;
    let mut i = 0usize;
    while i < chars.len() {
        if is_end(chars[i]) {
            pos16 += chars[i].len_utf16();
            i += 1;
            continue;
        }
        let start = pos16;
        let mut s = String::new();
        while i < chars.len() && !is_end(chars[i]) {
            s.push(chars[i]);
            pos16 += chars[i].len_utf16();
            i += 1;
        }
        while i < chars.len() && is_end(chars[i]) {
            s.push(chars[i]);
            pos16 += chars[i].len_utf16();
            i += 1;
        }
        let folded = s.to_lowercase();
        // 文書番号などの短い語がhashの内部に偶然現れても、判断本文より上へ出さない。
        let contains = |term: &str| folded.match_indices(term).any(|(start, _)| {
            if !term.is_ascii() { return true; }
            let part = |c: char| c.is_ascii_alphanumeric() || c == '_';
            folded[..start].chars().next_back().is_none_or(|c| !part(c))
                && folded[start + term.len()..].chars().next().is_none_or(|c| !part(c))
        });
        sents.push(Sent { start, end: pos16, hits: terms.iter().filter(|t| contains(t)).cloned().collect(), caveat: caveat_index(&s) });
    }
    if sents.is_empty() {
        sents.push(Sent { start: 0, end: text.len(), hits: vec![], caveat: None });
    }
    let weight = |s: &Sent| s.hits.iter().map(|t| t.encode_utf16().count().min(8)).sum::<usize>();
    // 同点は先に現れた文（JSの安定sortと同じ）。
    let mut best = 0usize;
    for (k, s) in sents.iter().enumerate() {
        if weight(s) > weight(&sents[best]) {
            best = k;
        }
    }
    let mut constraint: Option<usize> = None;
    for (k, s) in sents.iter().enumerate().filter(|(_, s)| s.caveat.is_some()) {
        constraint = match constraint {
            None => Some(k),
            Some(c) => {
                let (wc, wk) = (weight(&sents[c]), weight(s));
                // 重みが大きい方、同じなら後ろの文。
                if wk > wc || (wk == wc && s.start > sents[c].start) {
                    Some(k)
                } else {
                    Some(c)
                }
            }
        };
    }
    let mut chosen = vec![best];
    if let Some(c) = constraint.filter(|c| *c != best) {
        chosen.push(c);
    }
    // 質問・見出しだけの一致で余った枠には、続く結果も原文のまま入れる。
    // 制約文の枠は残す。半端な48文字を二つ作るより一続きの文脈を優先する。
    let allowance = limit / chosen.len();
    let mut ranges = vec![];
    for &k in &chosen {
        let s = &sents[k];
        let (mut start, mut end) = (s.start, s.end);
        // 見出しの行（「## 未確認」など）だけでは中身が無い。続く1文まで含める。
        if text.slice(start, end).trim_start().starts_with('#') {
            if let Some(next) = sents.get(k + 1) {
                end = next.end;
            }
        }
        let mut next = k + 1;
        while let Some(n) = sents.get(next) {
            if n.start - start >= allowance || chosen.iter().any(|&c| c != k && sents[c].start < n.end && sents[c].start >= start) {
                break;
            }
            end = n.end.min(start + allowance);
            next += 1;
        }
        if end - start > allowance {
            let focus = if Some(k) == constraint {
                s.caveat.unwrap_or(0)
            } else {
                let raw = text.slice(start, end).to_lowercase();
                s.hits.first().and_then(|h| raw.find(h.as_str()).map(|b| raw[..b].encode_utf16().count())).unwrap_or(0)
            };
            start = (start + focus.saturating_sub(allowance / 3)).max(start);
            end = end.min(start + allowance);
        }
        // サロゲートの組を、抜粋の境目で割らない。
        if start > 0 && text.is_low_surrogate(start) {
            start += 1;
        }
        if end < text.len() && text.is_low_surrogate(end) {
            end -= 1;
        }
        // 文の途中で切れた端は、近い区切りまで寄せる（V6）。文の境目ならそのまま。
        if end < text.len() && !sents.iter().any(|x| x.end == end) {
            end = text.soft_end(start, end);
        }
        if start > 0 && !sents.iter().any(|x| x.start == start) {
            let moved = text.soft_start(start, end);
            if moved < end {
                start = moved;
            }
        }
        ranges.push((start, end));
    }
    ranges.sort();
    Excerpt { complete: false, ranges }
}

/// 強度を ●●○ で表す（最大3.0）。
pub fn dots(strength: f64) -> String {
    let n = ((strength / 3.0) * 3.0).round().clamp(1.0, 3.0) as usize;
    format!("{}{}", "●".repeat(n), "○".repeat(3 - n))
}

/// 保存内容ではなく表示用の短い1行。Rawを変更しない。
pub fn short(text: &str, chars: usize) -> String {
    let take = fit_chars(text, chars);
    let mut it = text.chars();
    let mut out: String = it.by_ref().take(take).map(|c| if c.is_whitespace() { ' ' } else { c }).collect();
    if it.next().is_some() {
        out.push('…');
    }
    out
}

/// 表示の幅。日本語の設定では字数。英語の設定（V6）では ASCII を半分の幅に数える（全角=1・半角=0.5、切り上げ）。
/// 字数の上限（板の題名 50/90 字、題名の自動の 40 字など）は日本語の文で決めたもので、英語の文では同じ字数だと情報が半分以下になる
/// （"Report: cookie SameSite was the cause o…"）。半角を半分に数えても、token は日本語の時より増えない
/// （50 の幅 = 日本語 50 字 ≈ 58 token、英字 100 字 ≈ 36 token）。日本語の設定の振る舞いは変えない。
pub fn width(text: &str) -> usize {
    if !am_domain::lang::en() {
        return text.chars().count();
    }
    let (ascii, wide): (usize, usize) = text.chars().fold((0, 0), |(a, w), c| if c.is_ascii() { (a + 1, w) } else { (a, w + 1) });
    wide + ascii.div_ceil(2)
}

/// 表示の幅 `limit` に入る字数。
pub fn fit_chars(text: &str, limit: usize) -> usize {
    if !am_domain::lang::en() {
        return limit;
    }
    let mut half = 0usize; // 半角の単位で数える
    let mut n = 0usize;
    for c in text.chars() {
        half += if c.is_ascii() { 1 } else { 2 };
        if half > limit * 2 {
            break;
        }
        n += 1;
    }
    n
}

/// 小さな診断文を上限内へ収める。Raw本文の代わりに加工した本文を返す用途には使わない。
pub(crate) fn bounded_message(text: &str, budget: usize) -> String {
    let mut out = String::new();
    for c in text.chars() {
        out.push(c);
        if estimate_tokens(&out) > budget {
            out.pop();
            break;
        }
    }
    out
}

/// 表示テキストのページ。UTF-16 offset を返し、長い1行の根拠も欠落なく辿れる。
pub fn page(text: &str, offset: usize, budget: usize, next_call: impl Fn(usize) -> String) -> (String, bool) {
    let t = Utf16Text::new(text);
    let start = t.boundary(offset);
    let rest = t.slice(start, t.len());
    if estimate_tokens(&rest) <= budget {
        return (rest, start == 0);
    }
    let mut lo = start;
    let mut hi = t.len();
    while lo < hi {
        let mid = lo + (hi - lo).div_ceil(2);
        let end = t.boundary(mid);
        let trial = format!("{}\n{}{}", t.slice(start, end), pick!("続き: ", "More: "), next_call(end));
        if estimate_tokens(&trial) <= budget {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    let end = t.boundary(lo);
    if end == start {
        return (bounded_message(pick!("予算不足。token_budgetを増やしてください", "Over budget. Increase token_budget"), budget), false);
    }
    (format!("{}\n{}{}", t.slice(start, end), pick!("続き: ", "More: "), next_call(end)), false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens() {
        assert_eq!(estimate_tokens(""), 0);
        assert_eq!(estimate_tokens("abcd"), 2); // 4×0.357=1.43
        assert_eq!(estimate_tokens(&"a".repeat(28)), 10); // 2.8 字で 1
        assert_eq!(estimate_tokens("記憶"), 3); // 2×1.16=2.32
        assert_eq!(estimate_tokens(&"記".repeat(100)), 116);
        assert_eq!(estimate_tokens("（）"), 3); // 全角の記号も日本語と同じ重さ
    }

    #[test]
    fn page_diagnostic_never_exceeds_a_tiny_or_zero_budget() {
        let raw = "原文🧠の長い本文。".repeat(20);
        for budget in 0..20 {
            let (text, complete) = page(&raw, 0, budget, |n| format!("read_context(id=\"0123456789\", start={n})"));
            assert!(estimate_tokens(&text) <= budget, "{budget}: {text}");
            assert!(!complete && !text.contains('\u{fffd}'));
        }
        assert_eq!(page(&raw, 0, 0, |_| "next".into()), (String::new(), false));
    }

    #[test]
    fn excerpts_pick_hit_and_caveat() {
        let body = format!("{}接地の閾値は0.3にした。{}ただし振動は未確認。{}", "前置き。".repeat(40), "間。".repeat(40), "後ろ。".repeat(40));
        let e = query_excerpts(&body, "接地 閾値", 120);
        assert!(!e.complete);
        let t = Utf16Text::new(&body);
        let parts: Vec<String> = e.ranges.iter().map(|(a, b)| t.slice(*a, *b)).collect();
        assert!(parts.iter().any(|p| p.contains("接地の閾値")), "{parts:?}");
        assert!(parts.iter().any(|p| p.contains("未確認")), "{parts:?}");
    }

    #[test]
    fn document_number_does_not_prefer_incidental_hash_digits() {
        let body = format!("hash a58b59c58d59e。{}文書58で判断を確認した。{}", "前置き。".repeat(80), "後書き。".repeat(80));
        let e = query_excerpts(&body, "58 59", 60);
        let t = Utf16Text::new(&body);
        let shown = e.ranges.iter().map(|(a, b)| t.slice(*a, *b)).collect::<Vec<_>>().join("\n");
        assert!(shown.contains("文書58") && !shown.contains("hash"), "{shown}");
    }

    #[test]
    fn question_match_uses_remaining_space_for_the_result() {
        let body = format!("検索時にコンテキストを圧迫しない？測定結果は初回1377、再送1166だった。{}ただし実Usageは未確認。", "説明が続く。".repeat(100));
        let e = query_excerpts(&body, "検索 コンテキスト 圧迫", 200);
        let t = Utf16Text::new(&body);
        let shown = e.ranges.iter().map(|(a, b)| t.slice(*a, *b)).collect::<Vec<_>>().join("\n");
        assert!(shown.contains("1377") && shown.contains("未確認"), "{shown}");
    }
}

#[cfg(test)]
mod soft_boundary_tests {
    use super::*;

    /// 実利用で語の途中で切れた形（2026-12-14、トレーラーの記録 c1b1e8dde8 の抜粋「Premiere・D」）を縮めた物。
    #[test]
    fn clipped_excerpt_ends_at_a_soft_break_not_inside_a_word() {
        let body = format!(
            "{}トレーラーの編集の場：Premiere・DaVinci・CapCut・Blenderの4つから選ぶ、比べた結果はまだ無い、Premiereが最有力{}",
            "前置き。".repeat(60),
            "。後書き。".repeat(60)
        );
        let e = query_excerpts(&body, "トレーラー 編集", 50);
        let t = Utf16Text::new(&body);
        let shown: Vec<String> = e.ranges.iter().map(|(a, b)| t.slice(*a, *b)).collect();
        let last = shown.last().unwrap();
        assert!(last.ends_with(['・', '、', '：']), "区切りで終わる: {shown:?}");
        assert!(!last.ends_with("Premiere・D") && !last.ends_with("DaV"), "{shown:?}");
    }

    #[test]
    fn soft_end_keeps_surrogates_and_moves_at_most_three_tenths() {
        let t = Utf16Text::new("あいうえお、かきくけこさしすせそたちつてと🧠なにぬねの");
        // 区切りが3割の範囲に無ければ動かさない。
        assert_eq!(t.soft_end(0, 20), 20);
        // 3割の範囲にある読点の直後まで戻す。
        assert_eq!(t.soft_end(0, 8), 6);
        assert_eq!(t.soft_start(3, 20), 6);
        // 戻す先は必ずBMPの区切りの直後なので、組の境目でない端を渡せば、組の中を返さない。
        for end in [21, 23, 25] {
            let got = t.soft_end(10, end);
            assert!(!t.is_low_surrogate(got) && got <= end, "{end} → {got}");
        }
    }
}

#[cfg(test)]
mod heading_tests {
    use super::*;

    #[test]
    fn heading_only_excerpt_takes_the_next_sentence() {
        let body = format!("{}\n## 未確認\n画面のちらつきが消えたかは見ていない。\n{}", "前置き。".repeat(60), "後書き。".repeat(60));
        let e = query_excerpts(&body, "ちらつき", 120);
        let t = Utf16Text::new(&body);
        let shown: Vec<String> = e.ranges.iter().map(|(a, b)| t.slice(*a, *b)).collect();
        assert!(shown.iter().all(|s| s.trim() != "## 未確認"), "{shown:?}");
    }
}

/// 「どれくらい前か」。記録の時刻（RFC3339）から今まで。読めない時刻は日付の部分をそのまま返す。
pub fn ago(ts: &str) -> String {
    let Ok(t) = chrono::DateTime::parse_from_rfc3339(ts) else { return ts.get(..10).unwrap_or(ts).to_string() };
    let secs = (chrono::Utc::now() - t.with_timezone(&chrono::Utc)).num_seconds().max(0);
    match secs {
        s if s < 60 => pick!("今", "just now").into(),
        s if s < 3600 => tr!("{}分前", "{} min ago", s / 60),
        s if s < 86_400 => tr!("{}時間前", "{} h ago", s / 3600),
        s => tr!("{}日前", "{} d ago", s / 86_400),
    }
}
