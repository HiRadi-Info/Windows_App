//! HKCU の Run キーによる Windows 起動時の自動起動。

use std::path::Path;

use windows::{
	Win32::{
		Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS},
		System::Registry::{
			HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW,
			RegSetKeyValueW,
		},
	},
	core::w,
};

use crate::debug_log;

pub const AUTO_START_REG_PATH: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
pub const AUTO_START_VALUE_NAME: &str = "1620kHz-Windows-App";

pub fn auto_start_command(executable: &Path) -> String {
	format!("\"{}\"", executable.display())
}

fn current_auto_start_command() -> Result<String, String> {
	let executable = std::env::current_exe().map_err(|error| error.to_string())?;
	Ok(auto_start_command(&executable))
}

fn read_value() -> Result<Option<String>, String> {
	let mut buffer = [0u16; 32_768];
	let mut size = u32::try_from(buffer.len() * std::mem::size_of::<u16>())
		.map_err(|error| error.to_string())?;
	let status = unsafe {
		RegGetValueW(
			HKEY_CURRENT_USER,
			w!(r"Software\Microsoft\Windows\CurrentVersion\Run"),
			w!("1620kHz-Windows-App"),
			RRF_RT_REG_SZ,
			None,
			Some(buffer.as_mut_ptr().cast()),
			Some(&mut size),
		)
	};
	if status == ERROR_FILE_NOT_FOUND {
		return Ok(None);
	}
	if status != ERROR_SUCCESS {
		return Err(format!(
			"Run キーの読み取りに失敗しました (Win32 error {})",
			status.0
		));
	}

	let mut len = (size as usize / std::mem::size_of::<u16>()).min(buffer.len());
	while len > 0 && buffer[len - 1] == 0 {
		len -= 1;
	}
	Ok(Some(String::from_utf16_lossy(&buffer[..len])))
}

fn write_value(command: &str) -> Result<(), String> {
	if command.contains('\0') {
		return Err("自動起動コマンドに NUL 文字は使えません".to_string());
	}
	let wide: Vec<u16> = command.encode_utf16().chain(std::iter::once(0)).collect();
	let byte_len = u32::try_from(wide.len() * std::mem::size_of::<u16>())
		.map_err(|error| error.to_string())?;
	let status = unsafe {
		RegSetKeyValueW(
			HKEY_CURRENT_USER,
			w!(r"Software\Microsoft\Windows\CurrentVersion\Run"),
			w!("1620kHz-Windows-App"),
			REG_SZ.0,
			Some(wide.as_ptr().cast()),
			byte_len,
		)
	};
	if status != ERROR_SUCCESS {
		return Err(format!(
			"Run キーへの書き込みに失敗しました (Win32 error {})",
			status.0
		));
	}
	Ok(())
}

fn delete_value() -> Result<(), String> {
	let status = unsafe {
		RegDeleteKeyValueW(
			HKEY_CURRENT_USER,
			w!(r"Software\Microsoft\Windows\CurrentVersion\Run"),
			w!("1620kHz-Windows-App"),
		)
	};
	if status == ERROR_SUCCESS || status == ERROR_FILE_NOT_FOUND {
		Ok(())
	} else {
		Err(format!(
			"Run キーの削除に失敗しました (Win32 error {})",
			status.0
		))
	}
}

/// 値が存在すれば自動起動は有効。読み取り失敗は C# 版と同じく無効扱い。
pub fn is_enabled() -> bool {
	match read_value() {
		Ok(value) => value.is_some(),
		Err(message) => {
			debug_log!("IsAutoStartEnabled EXCEPTION: {message}");
			false
		}
	}
}

pub fn enable() -> bool {
	let command = match current_auto_start_command() {
		Ok(command) => command,
		Err(message) => {
			debug_log!("EnableAutoStart EXCEPTION: {message}");
			return false;
		}
	};
	match write_value(&command) {
		Ok(()) => {
			debug_log!("EnableAutoStart: {command}");
			true
		}
		Err(message) => {
			debug_log!("EnableAutoStart EXCEPTION: {message}");
			false
		}
	}
}

pub fn disable() -> bool {
	match delete_value() {
		Ok(()) => {
			debug_log!("DisableAutoStart");
			true
		}
		Err(message) => {
			debug_log!("DisableAutoStart EXCEPTION: {message}");
			false
		}
	}
}

/// exe が移動した後も、自動起動が有効なら登録パスを現在位置へ合わせる。
pub fn refresh_path_if_needed() {
	let current = match read_value() {
		Ok(Some(value)) => value,
		Ok(None) => return,
		Err(message) => {
			debug_log!("RefreshAutoStartPathIfNeeded EXCEPTION: {message}");
			return;
		}
	};
	let command = match current_auto_start_command() {
		Ok(command) => command,
		Err(message) => {
			debug_log!("RefreshAutoStartPathIfNeeded EXCEPTION: {message}");
			return;
		}
	};
	if current.to_lowercase() != command.to_lowercase() {
		match write_value(&command) {
			Ok(()) => debug_log!("AutoStart path refreshed: {command}"),
			Err(message) => {
				debug_log!("RefreshAutoStartPathIfNeeded EXCEPTION: {message}");
			}
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn command_is_quoted_executable_path() {
		assert_eq!(
			auto_start_command(Path::new(r"C:\Apps\1620kHz-Windows-App.exe")),
			r#""C:\Apps\1620kHz-Windows-App.exe""#
		);
	}

	#[test]
	fn registry_constants_match_original() {
		assert_eq!(AUTO_START_VALUE_NAME, "1620kHz-Windows-App");
		assert_eq!(
			AUTO_START_REG_PATH,
			r"Software\Microsoft\Windows\CurrentVersion\Run"
		);
	}
}
