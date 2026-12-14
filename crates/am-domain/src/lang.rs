//! 出力の言語（V6）。ANTmemory が組み立てる枠（見出し・案内・注意・エラー）を、日本語か英語で出す。
//!
//! 作者 2026-12-15「一応公開版の方は英語と日本語に設定で切り替え(検索に使っているモデルも英語用に変える。devのこっちで確認とかしておいて、公開版に反映する感じ。)」
//! 「dev版での英語対応(設定での切り替えができるようにする。一度dev版で完成後に公開版に反映させます)」
//!
//! - 設定は、環境変数 `ANT_MEMORY_LANG` → ANTmemory の root の `runtime/settings.json` の `"lang"` → 日本語（dev の既定）の順。
//!   `en` で英語、`ja`・ほかは日本語。プロセスの起動時に1回決める。
//!   設定ファイルを足した理由（Claude の読み）：daemon は最初に起動した client の環境を受け継ぎ、Claude Code の hook は
//!   client の環境で動く。環境変数だけだと、同じマシンのプロセスで言語が揃わないことがある。root のファイルなら、shim・daemon・
//!   hook・viewer が同じ物を読む。
//! - 訳すのは枠だけ。記録の本文・題名・札の名前（Agent やユーザーが書いた物）は訳さない。
//! - 検索のモデルも言語で選ぶ（`am-embed::model_dir`）。英語なら all-MiniLM-L6-v2 を先に探す。
//! - 試験は `set_thread` で、そのスレッドだけ言語を替える。

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lang {
    Ja,
    En,
}

impl Lang {
    /// 設定の値から。`en`（大文字小文字を問わない、`en-US` なども）だけが英語。
    pub fn parse(v: &str) -> Lang {
        let v = v.trim().to_ascii_lowercase();
        if v == "en" || v.starts_with("en-") || v.starts_with("en_") || v == "english" { Lang::En } else { Lang::Ja }
    }
    pub fn code(self) -> &'static str {
        match self {
            Lang::Ja => "ja",
            Lang::En => "en",
        }
    }
}

static PROCESS: OnceLock<Lang> = OnceLock::new();

thread_local! {
    static THREAD: Cell<Option<Lang>> = const { Cell::new(None) };
}

/// 今の言語。スレッドの指定（試験）→ `ANT_MEMORY_LANG` → 日本語。
pub fn current() -> Lang {
    if let Some(l) = THREAD.with(Cell::get) {
        return l;
    }
    *PROCESS.get_or_init(|| std::env::var("ANT_MEMORY_LANG").map(|v| Lang::parse(&v)).unwrap_or(Lang::Ja))
}

/// 設定ファイルの場所：`<ANTmemory の root>/runtime/settings.json`。中身は `{"lang": "en"}` のような JSON。
pub fn settings_path(antmemory_root: &Path) -> PathBuf {
    antmemory_root.join("runtime").join("settings.json")
}

/// 設定ファイルの `"lang"`。ファイルが無い・読めない・`lang` が無い時は `None`。
pub fn read_setting(antmemory_root: &Path) -> Option<Lang> {
    let text = std::fs::read_to_string(settings_path(antmemory_root)).ok()?;
    let v: serde_json::Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    v.get("lang").and_then(|l| l.as_str()).map(Lang::parse)
}

/// プロセスの始めに1回：`ANT_MEMORY_LANG` が無ければ、設定ファイルの言語にする。既に決まっていれば何もしない。
pub fn init_from_root(antmemory_root: &Path) {
    if std::env::var_os("ANT_MEMORY_LANG").is_some() {
        return;
    }
    if let Some(l) = read_setting(antmemory_root) {
        match PROCESS.set(l) {
            Ok(()) | Err(_) => {}
        }
    }
}

pub fn en() -> bool {
    current() == Lang::En
}

/// このスレッドだけ言語を替える（試験用）。`None` で設定に戻す。
pub fn set_thread(lang: Option<Lang>) {
    THREAD.with(|c| c.set(lang));
}

/// 日本語と英語の対から、今の言語の方を選ぶ。`pick!("作業中の札", "Work cards")`
#[macro_export]
macro_rules! pick {
    ($ja:expr, $en:expr $(,)?) => {
        if $crate::lang::en() { $en } else { $ja }
    };
}

/// 日本語と英語の書式の対から、今の言語で `format!` する。埋め込みの `{id}` も、後ろの引数も使える。
/// `tr!("札 {id} を掲げた", "Posted card {id}")`、`tr!("{}件", "{} items", n)`
#[macro_export]
macro_rules! tr {
    ($ja:literal, $en:literal $(,)?) => {
        if $crate::lang::en() { format!($en) } else { format!($ja) }
    };
    ($ja:literal, $en:literal, $($arg:tt)+) => {
        if $crate::lang::en() { format!($en, $($arg)+) } else { format!($ja, $($arg)+) }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_thread_override() {
        assert_eq!(Lang::parse("en"), Lang::En);
        assert_eq!(Lang::parse(" EN-us "), Lang::En);
        assert_eq!(Lang::parse("ja"), Lang::Ja);
        assert_eq!(Lang::parse("fr"), Lang::Ja);
        set_thread(Some(Lang::En));
        let n = 2;
        assert_eq!(crate::tr!("{n}件", "{n} items"), "2 items");
        assert_eq!(crate::pick!("札", "card"), "card");
        set_thread(Some(Lang::Ja));
        assert_eq!(crate::tr!("{n}件", "{n} items"), "2件");
        set_thread(None);
    }
}

#[cfg(test)]
mod settings_tests {
    use super::*;

    #[test]
    fn the_setting_file_gives_the_language() {
        let d = std::env::temp_dir().join(format!("am-lang-setting-{}", std::process::id()));
        std::fs::create_dir_all(d.join("runtime")).unwrap();
        assert_eq!(read_setting(&d), None);
        std::fs::write(settings_path(&d), "{\"lang\": \"en\"}").unwrap();
        assert_eq!(read_setting(&d), Some(Lang::En));
        // メモ帳が付ける BOM でも読める
        std::fs::write(settings_path(&d), "\u{feff}{\"lang\": \"ja\"}").unwrap();
        assert_eq!(read_setting(&d), Some(Lang::Ja));
        std::fs::write(settings_path(&d), "{\"other\": 1}").unwrap();
        assert_eq!(read_setting(&d), None);
        std::fs::remove_dir_all(&d).unwrap();
    }
}
