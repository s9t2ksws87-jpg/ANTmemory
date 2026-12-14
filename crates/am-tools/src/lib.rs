//! ANTmemory（V5）のtool層。MCPの1行を受け取り、storeへの命令と表示を作る。
//!
//! 通信（stdio・named pipe）とプロセスの管理は `am-cli` が持つ。ここはI/Oの経路を知らない。

// 出力の言語の切替（V6）：`pick!("日本語", "English")`、`tr!("{n}件", "{n} items")`。am_domain::lang を見る。
#[macro_use]
extern crate am_domain;

pub mod anchorview;
pub mod board;
pub mod ctx;
pub mod goals;
pub mod hooks;
pub mod hook_paths;
pub mod mcp;
pub mod render;
pub mod report_refs;
pub mod search;
pub mod terms;
pub mod tools;
pub mod useful;
pub mod utter;
pub mod workspace;

pub use ctx::{Level, Session, Workspace};
