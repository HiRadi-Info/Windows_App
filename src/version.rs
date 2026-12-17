//! アプリのバージョン表記と比較。

use std::fmt;

/// `Cargo.toml` の package.version。リリーススクリプトもここを更新する。
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// C# 版の `NumericVersion` と同じく、先頭の `数字(.数字)*` を取り出す。
/// 数字で始まらない場合は元の文字列をそのまま返す。
pub fn numeric_version(version: &str) -> &str {
	let prefix = numeric_prefix(version);
	if prefix.is_empty() { version } else { prefix }
}

fn numeric_prefix(value: &str) -> &str {
	let bytes = value.as_bytes();
	if bytes.is_empty() || !bytes[0].is_ascii_digit() {
		return "";
	}

	let mut end = 0;
	while end < bytes.len() && bytes[end].is_ascii_digit() {
		end += 1;
	}
	while end + 1 < bytes.len() && bytes[end] == b'.' && bytes[end + 1].is_ascii_digit() {
		end += 2;
		while end < bytes.len() && bytes[end].is_ascii_digit() {
			end += 1;
		}
	}
	&value[..end]
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionParseError(&'static str);

impl fmt::Display for VersionParseError {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.write_str(self.0)
	}
}

impl std::error::Error for VersionParseError {}

/// .NET の `Version.Parse` と同じく 2〜4 個の数値要素を比較する。
/// 省略された要素は内部的に -1 として扱う（`1.0 < 1.0.0`）。
fn parse_version(value: &str) -> Result<[i64; 4], VersionParseError> {
	let prefix = numeric_prefix(value);
	if prefix.is_empty() {
		return Ok([0, 0, -1, -1]);
	}
	let parts: Vec<&str> = prefix.split('.').collect();
	if !(2..=4).contains(&parts.len()) {
		return Err(VersionParseError(
			"バージョンは 2〜4 個の数値要素で指定してください",
		));
	}
	let mut result = [-1i64; 4];
	for (index, part) in parts.iter().enumerate() {
		let number = part
			.parse::<i32>()
			.map_err(|_| VersionParseError("バージョンの数値を解釈できません"))?;
		if number < 0 {
			return Err(VersionParseError("バージョンの数値が負数です"));
		}
		result[index] = i64::from(number);
	}
	Ok(result)
}

/// サイトから取得したバージョンが現在のバージョンより新しいかを返す。
pub fn is_newer_version(current: &str, latest: &str) -> Result<bool, VersionParseError> {
	let current = parse_version(current)?;
	let latest = parse_version(latest)?;
	Ok(latest > current)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn numeric_version_drops_build_suffix() {
		assert_eq!(numeric_version("0.5.0+--WebViewNative"), "0.5.0");
		assert_eq!(numeric_version("0.4.3"), "0.4.3");
		assert_eq!(numeric_version("12.34.56.78-beta"), "12.34.56.78");
	}

	#[test]
	fn numeric_version_without_leading_digits_keeps_input() {
		assert_eq!(numeric_version("v1.2.3"), "v1.2.3");
	}

	#[test]
	fn newer_version_comparisons() {
		assert!(is_newer_version("0.5.0", "0.5.1").unwrap());
		assert!(is_newer_version("0.5.0", "0.6.0").unwrap());
		assert!(is_newer_version("0.5.0", "1.0.0").unwrap());
		assert!(!is_newer_version("0.5.0", "0.5.0").unwrap());
		assert!(!is_newer_version("0.5.0", "0.4.9").unwrap());
		assert!(is_newer_version("0.5.0", "0.5.0.1").unwrap());
	}

	#[test]
	fn version_without_digits_falls_back_to_zero() {
		assert!(!is_newer_version("0.5.0", "unknown").unwrap());
		assert!(is_newer_version("unknown", "0.0.0.1").unwrap());
	}

	#[test]
	fn malformed_versions_return_error() {
		assert!(is_newer_version("0.5.0", "1.2.3.4.5").is_err());
		assert!(is_newer_version("0.5.0", "1").is_err());
	}
}
