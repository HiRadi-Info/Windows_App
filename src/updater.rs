//! バージョン確認 API、インストーラー exe のダウンロード、差し替えバッチ。

use std::{
	ffi::OsStr,
	fs,
	io::{Read, Write},
	os::windows::process::CommandExt,
	path::{Path, PathBuf},
	process::{Command, Stdio},
	time::{Duration, SystemTime, UNIX_EPOCH},
};

use crate::{
	debug_log,
	protocol::{self, VersionCheck},
};

pub const UPDATE_DIR_NAME: &str = "HighwayRadioUpdate";
pub const UPDATE_EXE_NAME: &str = "1620kHz-Windows-App.exe";
const CHECK_TIMEOUT: Duration = Duration::from_secs(600);

fn http_agent() -> ureq::Agent {
	// ureq 3 の既定 TLS プロバイダーは rustls。このビルドでは Windows 標準の
	// 証明書ストアを使う native-tls を明示的に選択する。
	let tls_config = ureq::tls::TlsConfig::builder()
		.provider(ureq::tls::TlsProvider::NativeTls)
		.root_certs(ureq::tls::RootCerts::PlatformVerifier)
		.build();
	ureq::Agent::config_builder()
		.tls_config(tls_config)
		.timeout_global(Some(CHECK_TIMEOUT))
		.build()
		.into()
}

/// バージョン確認 API にアクセスし、現在のバージョンと比較する。
pub fn check_for_update(current_numeric: &str) -> Result<VersionCheck, String> {
	let agent = http_agent();
	let mut response = agent
		.get(protocol::VERSION_API_URL)
		.header("Accept", "application/json")
		.call()
		.map_err(|error| error.to_string())?;
	let body = response
		.body_mut()
		.read_to_string()
		.map_err(|error| error.to_string())?;
	protocol::interpret_version_response(&body, current_numeric)
}

/// 更新用 exe の保存先。C# 版と同じ `%TEMP%\HighwayRadioUpdate\...`。
pub fn update_executable_path() -> PathBuf {
	std::env::temp_dir()
		.join(UPDATE_DIR_NAME)
		.join(UPDATE_EXE_NAME)
}

/// ダウンロード先フォルダを空にして、保存先ファイルパスを返す。
pub fn prepare_update_target() -> Result<PathBuf, String> {
	let directory = std::env::temp_dir().join(UPDATE_DIR_NAME);
	if directory.exists() {
		let _ = fs::remove_dir_all(&directory);
	}
	fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
	Ok(directory.join(UPDATE_EXE_NAME))
}

/// 進捗コールバックに (受信済みバイト数, Content-Length) を渡しながらダウンロードする。
pub fn download_to<F>(url: &str, destination: &Path, mut progress: F) -> Result<(), String>
where
	F: FnMut(u64, Option<u64>) -> bool,
{
	if let Some(parent) = destination.parent() {
		fs::create_dir_all(parent).map_err(|error| error.to_string())?;
	}
	let agent = http_agent();
	let mut response = agent.get(url).call().map_err(|error| error.to_string())?;
	let total = response
		.headers()
		.get("Content-Length")
		.and_then(|value| value.to_str().ok())
		.and_then(|value| value.trim().parse::<u64>().ok());

	let mut file = fs::File::create(destination).map_err(|error| error.to_string())?;
	let mut reader = response.body_mut().as_reader();
	let mut buffer = [0u8; 81_920];
	let mut received = 0u64;
	loop {
		let read = reader
			.read(&mut buffer)
			.map_err(|error| error.to_string())?;
		if read == 0 {
			break;
		}
		file.write_all(&buffer[..read])
			.map_err(|error| error.to_string())?;
		received += read as u64;
		if !progress(received, total) {
			return Err("ダウンロードを中止しました".to_string());
		}
	}
	file.flush().map_err(|error| error.to_string())?;
	Ok(())
}

/// C# 版と同じ、旧プロセスの終了待ち・コピー再試行・再起動を行うバッチ。
pub fn build_update_batch(pid: u32, new_exe: &Path, current_exe: &Path) -> String {
	let new_exe = new_exe.display();
	let current_exe = current_exe.display();
	[
		"@echo off",
		"setlocal",
		"",
		&format!("set \"OLD_PID={pid}\""),
		&format!("set \"NEW_EXE={new_exe}\""),
		&format!("set \"CUR_EXE={current_exe}\""),
		"",
		":waitloop",
		"tasklist /FI \"PID eq %OLD_PID%\" 2>NUL | find \"%OLD_PID%\" >NUL",
		"if %errorlevel%==0 (",
		"	ping -n 2 127.0.0.1 >NUL",
		"	goto waitloop",
		")",
		"",
		"set /a COPY_TRIES=0",
		"",
		":copyretry",
		"copy /Y \"%NEW_EXE%\" \"%CUR_EXE%\" >NUL 2>&1",
		"if %errorlevel% neq 0 (",
		"	set /a COPY_TRIES+=1",
		"	if %COPY_TRIES% GEQ 30 (",
		"		echo Update failed: could not replace exe. > \"%TEMP%\\1620khz_update_error.txt\"",
		"		goto cleanup",
		"	)",
		"	ping -n 2 127.0.0.1 >NUL",
		"	goto copyretry",
		")",
		"",
		"start \"\" \"%CUR_EXE%\"",
		"",
		":cleanup",
		"del \"%~f0\"",
		"",
	]
	.join("\r\n")
}

/// 更新バッチを CP932 に変換する。表現できない文字がある場合は、化けたパスで
/// 更新を続行しないようエラーを返す。
pub fn try_encode_cp932(text: &str) -> Result<Vec<u8>, String> {
	let (encoded, _, had_errors) = encoding_rs::SHIFT_JIS.encode(text);
	if had_errors {
		return Err("更新用バッチで扱えない文字（CP932 非対応）がパスに含まれています".to_string());
	}
	Ok(encoded.into_owned())
}

fn new_batch_path() -> PathBuf {
	let nanos = SystemTime::now()
		.duration_since(UNIX_EPOCH)
		.unwrap_or_default()
		.as_nanos();
	std::env::temp_dir().join(format!("1620khz_update_{}_{nanos}.bat", std::process::id()))
}

fn normalize_for_compare(path: &Path) -> PathBuf {
	std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

/// 自動更新で適用する exe を検証し、正規化したパスを返す。
pub fn validate_update_source(new_exe: &str, current_exe: &Path) -> Result<PathBuf, String> {
	let trimmed = new_exe.trim();
	if trimmed.is_empty() {
		return Err("更新する exe のパスが空です".to_string());
	}
	let candidate = PathBuf::from(trimmed);
	if !candidate.is_file() {
		return Err(format!("新しい exe が見つかりません: {trimmed}"));
	}
	let new_abs = normalize_for_compare(&candidate);
	let current_abs = normalize_for_compare(current_exe);
	if new_abs
		.as_os_str()
		.to_string_lossy()
		.eq_ignore_ascii_case(&current_abs.as_os_str().to_string_lossy())
	{
		return Err("更新元の exe が現在の exe と同じパスです".to_string());
	}
	Ok(new_abs)
}

/// 差し替えバッチを `%TEMP%` に書き、非表示の cmd.exe で起動する。
/// 呼び出し側は成功後にアプリを終了させる必要がある。
pub fn request_apply_update(new_exe: &str, current_exe: &Path) -> Result<PathBuf, String> {
	let new_exe = validate_update_source(new_exe, current_exe)?;
	let batch = build_update_batch(std::process::id(), &new_exe, current_exe);
	let batch_path = new_batch_path();
	let encoded = try_encode_cp932(&batch)?;
	fs::write(&batch_path, encoded).map_err(|error| error.to_string())?;

	let command_line = format!("/c \"\"{}\"\"", batch_path.display());
	let child = Command::new(OsStr::new("cmd.exe"))
		.raw_arg(command_line)
		.stdin(Stdio::null())
		.stdout(Stdio::null())
		.stderr(Stdio::null())
		.creation_flags(windows::Win32::System::Threading::CREATE_NO_WINDOW.0)
		.spawn();
	if let Err(error) = child {
		let _ = fs::remove_file(&batch_path);
		return Err(error.to_string());
	}

	debug_log!(
		"Update: {} -> {} (pid={})",
		new_exe.display(),
		current_exe.display(),
		std::process::id()
	);
	Ok(batch_path)
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::{net::TcpListener, thread};

	#[test]
	fn batch_contains_original_wait_copy_retry_and_restart_steps() {
		let batch = build_update_batch(
			1234,
			Path::new(r"C:\Temp\HighwayRadioUpdate\1620kHz-Windows-App.exe"),
			Path::new(r"C:\Apps\1620kHz-Windows-App.exe"),
		);
		assert!(batch.contains("set \"OLD_PID=1234\""));
		assert!(
			batch.contains("set \"NEW_EXE=C:\\Temp\\HighwayRadioUpdate\\1620kHz-Windows-App.exe\"")
		);
		assert!(batch.contains("set \"CUR_EXE=C:\\Apps\\1620kHz-Windows-App.exe\""));
		assert!(batch.contains(":waitloop"));
		assert!(batch.contains("tasklist /FI \"PID eq %OLD_PID%\""));
		assert!(batch.contains("if %COPY_TRIES% GEQ 30"));
		// stdin がリダイレクトされた環境では timeout.exe が即終了するため ping で待つ。
		assert!(batch.contains("ping -n 2 127.0.0.1 >NUL"));
		assert!(!batch.contains("timeout /t"));
		assert!(batch.contains("start \"\" \"%CUR_EXE%\""));
		assert!(batch.contains("del \"%~f0\""));
		assert!(batch.contains("\r\n"));
	}

	#[test]
	fn cp932_encoding_round_trips_japanese_paths() {
		let original = "set \"CUR_EXE=C:\\ユーザー\\アプリ\\test.exe\"";
		let bytes = try_encode_cp932(original).unwrap();
		let (decoded, _, had_errors) = encoding_rs::SHIFT_JIS.decode(&bytes);
		assert!(!had_errors);
		assert_eq!(decoded, original);
		// 「ユ」は CP932 で 0x83 0x86。
		assert!(bytes.windows(2).any(|pair| pair == [0x83, 0x86]));
	}

	#[test]
	fn cp932_encoding_rejects_unrepresentable_characters() {
		assert!(try_encode_cp932("set \"CUR_EXE=C:\\😀\\app.exe\"").is_err());
	}

	#[test]
	fn validation_rejects_missing_and_same_file() {
		assert!(validate_update_source("", Path::new(r"C:\Apps\old.exe")).is_err());
		assert!(
			validate_update_source(
				r"C:\definitely-not-there\new.exe",
				Path::new(r"C:\Apps\old.exe")
			)
			.is_err()
		);

		let directory =
			std::env::temp_dir().join(format!("highwayradio-update-test-{}", std::process::id()));
		let _ = fs::remove_dir_all(&directory);
		fs::create_dir_all(&directory).unwrap();
		let current = directory.join("current.exe");
		let next = directory.join("next.exe");
		fs::write(&current, b"current").unwrap();
		fs::write(&next, b"next").unwrap();
		assert!(validate_update_source(next.to_str().unwrap(), &current).is_ok());
		assert!(validate_update_source(current.to_str().unwrap(), &current).is_err());
		let _ = fs::remove_dir_all(&directory);
	}

	#[test]
	fn download_to_writes_body_and_reports_monotonic_progress() {
		let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
		let address = listener.local_addr().unwrap();
		let payload: Vec<u8> = (0..200_000).map(|value| (value % 251) as u8).collect();
		let server_payload = payload.clone();
		let server = thread::spawn(move || {
			let (mut stream, _) = listener.accept().unwrap();
			let mut request = [0u8; 4096];
			let _ = stream.read(&mut request);
			let header = format!(
				"HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
				server_payload.len()
			);
			stream.write_all(header.as_bytes()).unwrap();
			stream.write_all(&server_payload).unwrap();
			stream.flush().unwrap();
		});

		let directory =
			std::env::temp_dir().join(format!("highwayradio-download-test-{}", std::process::id()));
		let _ = fs::remove_dir_all(&directory);
		let destination = directory.join("update.exe");
		let mut reports: Vec<(u64, Option<u64>)> = Vec::new();
		let result = download_to(
			&format!("http://{address}/1620kHz-Windows-App.exe"),
			&destination,
			|received, total| {
				reports.push((received, total));
				true
			},
		);
		server.join().unwrap();
		result.unwrap();

		assert_eq!(fs::read(&destination).unwrap(), payload);
		assert!(!reports.is_empty());
		assert_eq!(reports.last().unwrap().0, payload.len() as u64);
		assert_eq!(reports.last().unwrap().1, Some(payload.len() as u64));
		assert!(reports.windows(2).all(|pair| pair[1].0 >= pair[0].0));
		assert_eq!(reports.last().unwrap().0, 200_000);
		let _ = fs::remove_dir_all(&directory);
	}
}
