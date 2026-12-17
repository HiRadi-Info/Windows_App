//! `%LOCALAPPDATA%\1620kHz_Windows_App\settings.json` の読み書き。

use std::{
	fs,
	path::{Path, PathBuf},
};

use serde::Serialize;
use serde_json::Value;

pub const DATA_DIR_NAME: &str = "1620kHz_Windows_App";
pub const SETTINGS_FILE_NAME: &str = "settings.json";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSettings {
	pub shortcut_enabled: bool,
}

pub fn local_app_data_dir() -> PathBuf {
	match std::env::var_os("LOCALAPPDATA") {
		Some(base) if !base.is_empty() => PathBuf::from(base),
		_ => std::env::temp_dir(),
	}
}

pub fn data_dir() -> PathBuf {
	local_app_data_dir().join(DATA_DIR_NAME)
}

pub fn settings_path() -> PathBuf {
	data_dir().join(SETTINGS_FILE_NAME)
}

/// ファイルが無ければ既定値を返し、壊れた JSON などはエラーメッセージを返す。
/// C# 版と同じくプロパティ名は大文字小文字を区別せず、`null` は既定値として扱う。
pub fn load_from(path: &Path) -> Result<AppSettings, String> {
	let json = match fs::read_to_string(path) {
		Ok(json) => json,
		Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
			return Ok(AppSettings::default());
		}
		Err(error) => return Err(error.to_string()),
	};
	parse_settings(&json)
}

pub fn parse_settings(json: &str) -> Result<AppSettings, String> {
	let value: Value = serde_json::from_str(json).map_err(|error| error.to_string())?;
	if value.is_null() {
		return Ok(AppSettings::default());
	}
	let object = value
		.as_object()
		.ok_or_else(|| "設定ファイルのルートが JSON オブジェクトではありません".to_string())?;

	for (key, value) in object {
		if key.eq_ignore_ascii_case("shortcutEnabled") {
			return match value.as_bool() {
				Some(enabled) => Ok(AppSettings {
					shortcut_enabled: enabled,
				}),
				None => Err("shortcutEnabled が真偽値ではありません".to_string()),
			};
		}
	}
	Ok(AppSettings::default())
}

pub fn save_to(path: &Path, settings: &AppSettings) -> Result<(), String> {
	if let Some(parent) = path.parent() {
		fs::create_dir_all(parent).map_err(|error| error.to_string())?;
	}
	let json = serde_json::to_string_pretty(settings).map_err(|error| error.to_string())?;
	fs::write(path, json).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn default_is_disabled() {
		assert!(!AppSettings::default().shortcut_enabled);
	}

	#[test]
	fn parses_camel_case_and_case_insensitive_names() {
		assert!(
			parse_settings(r#"{"shortcutEnabled":true}"#)
				.unwrap()
				.shortcut_enabled
		);
		assert!(
			parse_settings(r#"{"ShortcutEnabled":true}"#)
				.unwrap()
				.shortcut_enabled
		);
		assert!(
			parse_settings(r#"{"SHORTCUTENABLED":true,"future":1}"#)
				.unwrap()
				.shortcut_enabled
		);
		assert!(
			!parse_settings(r#"{"shortcutEnabled":false}"#)
				.unwrap()
				.shortcut_enabled
		);
	}

	#[test]
	fn missing_and_null_use_defaults() {
		assert_eq!(parse_settings("{}").unwrap(), AppSettings::default());
		assert_eq!(parse_settings("null").unwrap(), AppSettings::default());
	}

	#[test]
	fn invalid_settings_are_errors() {
		assert!(parse_settings("").is_err());
		assert!(parse_settings("[]").is_err());
		assert!(parse_settings(r#"{"shortcutEnabled":"yes"}"#).is_err());
	}

	#[test]
	fn serialization_matches_original_camel_case_pretty_json() {
		let json = serde_json::to_string_pretty(&AppSettings {
			shortcut_enabled: true,
		})
		.unwrap();
		assert_eq!(json, "{\n  \"shortcutEnabled\": true\n}");
	}

	#[test]
	fn save_and_load_round_trip() {
		let dir =
			std::env::temp_dir().join(format!("highwayradio-settings-test-{}", std::process::id()));
		let _ = fs::remove_dir_all(&dir);
		let path = dir.join("nested").join("settings.json");
		assert_eq!(load_from(&path).unwrap(), AppSettings::default());
		save_to(
			&path,
			&AppSettings {
				shortcut_enabled: true,
			},
		)
		.unwrap();
		assert_eq!(
			load_from(&path).unwrap(),
			AppSettings {
				shortcut_enabled: true
			}
		);
		let text = fs::read_to_string(&path).unwrap();
		assert!(text.contains("\"shortcutEnabled\": true"));
		let _ = fs::remove_dir_all(&dir);
	}
}
