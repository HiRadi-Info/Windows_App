//! ページとのメッセージプロトコルと、サイト側 API のレスポンス解釈。

use serde_json::Value;

use crate::version::{VERSION, is_newer_version};

pub const PAGE_URL: &str = "https://highwayradio.f5.si/";
pub const VERSION_API_URL: &str = "https://highwayradio.f5.si/api/web-app/version";
pub const DOWNLOAD_BASE: &str =
	"https://github.com/sagashi0120/1620kHz_Windows_App/releases/download";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WebCommand {
	EnableShortcut,
	DisableShortcut,
	QueryShortcutState,
	EnableAutoStart,
	DisableAutoStart,
	ShowPopupVersion,
	ApplyUpdate(String),
	Unknown,
}

/// C# 版 `message.StartsWith(PAGE_URL)` と同じ判定。
pub fn is_trusted_message_source(source: &str) -> bool {
	source.starts_with(PAGE_URL)
}

pub fn parse_web_command(message: &str) -> WebCommand {
	match message {
		"enableShortcut" => WebCommand::EnableShortcut,
		"disableShortcut" => WebCommand::DisableShortcut,
		"queryShortcutState" => WebCommand::QueryShortcutState,
		"enableAutoStart" => WebCommand::EnableAutoStart,
		"disableAutoStart" => WebCommand::DisableAutoStart,
		"showPopupVersion" => WebCommand::ShowPopupVersion,
		_ => match message.strip_prefix("applyUpdate:") {
			Some(path) => WebCommand::ApplyUpdate(path.trim().to_string()),
			None => WebCommand::Unknown,
		},
	}
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VersionCheck {
	/// 新しいバージョンが見つかった。
	Newer(String),
	/// 現在が最新。
	UpToDate,
	/// `status` が true でない、または data が空。
	Unavailable,
}

/// バージョン確認 API のレスポンスを解釈する。
/// 通信・JSON 形式の異常は `Err(メッセージ)` になり、画面には通信エラーとして出す。
pub fn interpret_version_response(
	body: &str,
	current_numeric: &str,
) -> Result<VersionCheck, String> {
	let root: Value = serde_json::from_str(body).map_err(|error| error.to_string())?;
	let object = root
		.as_object()
		.ok_or_else(|| "レスポンスのルートが JSON オブジェクトではありません".to_string())?;

	let status = object.get("status").and_then(Value::as_bool) == Some(true);
	if !status {
		return Ok(VersionCheck::Unavailable);
	}

	let latest = match object.get("data") {
		None | Some(Value::Null) => None,
		Some(Value::String(text)) => Some(text.as_str()),
		Some(_) => return Err("data が文字列ではありません".to_string()),
	};
	let Some(latest) = latest.filter(|text| !text.trim().is_empty()) else {
		return Ok(VersionCheck::Unavailable);
	};

	if is_newer_version(current_numeric, latest).map_err(|error| error.to_string())? {
		Ok(VersionCheck::Newer(latest.to_string()))
	} else {
		Ok(VersionCheck::UpToDate)
	}
}

pub fn download_url(version: &str) -> String {
	format!("{DOWNLOAD_BASE}/{version}/1620kHz-Windows-App.exe")
}

/// ドキュメント生成時に注入する初期状態スクリプト。
pub fn app_info_init_script(shortcut: bool, auto_start: bool) -> String {
	format!(
		"window.APP_INFO_WEBVIEW = Object.freeze({{version:'{VERSION}',shortcut:{shortcut},autoStart:{auto_start}}});"
	)
}

/// 状態変化時にページ内へ注入するスクリプト。
pub fn app_state_update_script(shortcut: bool, auto_start: bool) -> String {
	let state = bool_js(shortcut);
	let auto_start = bool_js(auto_start);
	format!(
		"window.APP_INFO_WEBVIEW = Object.freeze({{version:'{VERSION}',shortcut:{state},autoStart:{auto_start}}});\nwindow.dispatchEvent(new CustomEvent('appinfochange',{{detail:{{shortcut:{state},autoStart:{auto_start}}}}}));"
	)
}

fn bool_js(value: bool) -> &'static str {
	if value { "true" } else { "false" }
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn trusted_source_matches_site_prefix_only() {
		assert!(is_trusted_message_source("https://highwayradio.f5.si/"));
		assert!(is_trusted_message_source(
			"https://highwayradio.f5.si/settings.html"
		));
		assert!(!is_trusted_message_source(
			"https://highwayradio.f5.si.evil.example/"
		));
		assert!(!is_trusted_message_source("http://highwayradio.f5.si/"));
		assert!(!is_trusted_message_source(
			"https://example.com/https://highwayradio.f5.si/"
		));
		assert!(!is_trusted_message_source(""));
	}

	#[test]
	fn parses_all_web_commands() {
		assert_eq!(
			parse_web_command("enableShortcut"),
			WebCommand::EnableShortcut
		);
		assert_eq!(
			parse_web_command("disableShortcut"),
			WebCommand::DisableShortcut
		);
		assert_eq!(
			parse_web_command("queryShortcutState"),
			WebCommand::QueryShortcutState
		);
		assert_eq!(
			parse_web_command("enableAutoStart"),
			WebCommand::EnableAutoStart
		);
		assert_eq!(
			parse_web_command("disableAutoStart"),
			WebCommand::DisableAutoStart
		);
		assert_eq!(
			parse_web_command("showPopupVersion"),
			WebCommand::ShowPopupVersion
		);
		assert_eq!(
			parse_web_command("applyUpdate:  C:\\Temp\\new app.exe "),
			WebCommand::ApplyUpdate("C:\\Temp\\new app.exe".to_string())
		);
		assert_eq!(parse_web_command("unknown"), WebCommand::Unknown);
		assert_eq!(parse_web_command("enableShortcut "), WebCommand::Unknown);
	}

	#[test]
	fn update_available_uses_numeric_comparison() {
		let result =
			interpret_version_response(r#"{"status":true,"data":"0.5.1"}"#, "0.5.0").unwrap();
		assert_eq!(result, VersionCheck::Newer("0.5.1".to_string()));
		assert_eq!(
			download_url("0.5.1"),
			"https://github.com/sagashi0120/1620kHz_Windows_App/releases/download/0.5.1/1620kHz-Windows-App.exe"
		);
	}

	#[test]
	fn same_or_older_version_is_up_to_date() {
		for version in ["0.5.0", "0.4.9", "0.5", "not-a-version"] {
			let body = format!(r#"{{"status":true,"data":"{version}"}}"#);
			let result = interpret_version_response(&body, "0.5.0").unwrap();
			assert_eq!(result, VersionCheck::UpToDate, "version={version}");
		}
	}

	#[test]
	fn unavailable_when_status_false_or_data_empty() {
		for body in [
			r#"{"status":false,"data":"9.9.9"}"#,
			r#"{"data":"9.9.9"}"#,
			r#"{"status":true,"data":""}"#,
			r#"{"status":true,"data":"   "}"#,
			r#"{"status":true}"#,
			r#"{"status":true,"data":null}"#,
		] {
			assert_eq!(
				interpret_version_response(body, "0.5.0").unwrap(),
				VersionCheck::Unavailable,
				"body={body}"
			);
		}
	}

	#[test]
	fn malformed_api_responses_are_errors() {
		for body in [
			"not json",
			"[]",
			"null",
			r#"{"status":true,"data":42}"#,
			r#"{"status":true,"data":"1.2.3.4.5"}"#,
		] {
			assert!(
				interpret_version_response(body, "0.5.0").is_err(),
				"body={body}"
			);
		}
	}

	#[test]
	fn scripts_include_version_and_current_state() {
		let script = app_info_init_script(true, false);
		assert!(script.contains(&format!("version:'{VERSION}'")));
		assert!(script.contains("shortcut:true"));
		assert!(script.contains("autoStart:false"));
		assert!(script.contains("Object.freeze"));

		let update = app_state_update_script(false, true);
		assert!(update.contains("shortcut:false"));
		assert!(update.contains("autoStart:true"));
		assert!(update.contains("appinfochange"));
		assert!(update.contains("detail:{shortcut:false,autoStart:true}"));
	}
}
