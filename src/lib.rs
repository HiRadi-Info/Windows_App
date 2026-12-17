//! 1620kHz Windows App の Rust 実装。
//!
//! UI と WebView2 の統合は [`window`] / [`webview`] にあり、それ以外の
//! バージョン比較・設定・自動更新・プロトコル処理は単体テストしやすい
//! モジュールに分離しています。

pub mod autostart;
pub mod logging;
pub mod protocol;
pub mod settings;
pub mod single_instance;
pub mod tray;
pub mod updater;
pub mod version;
pub mod version_dialog;
pub mod webview;
pub mod window;
