//! `%TEMP%\1620khz_debug.log` への簡易デバッグログ。

use std::{
	fs::{self, OpenOptions},
	io::Write,
	path::PathBuf,
	sync::{Mutex, OnceLock},
	time::Instant,
};

use windows::Win32::System::SystemInformation::GetLocalTime;

static START: OnceLock<Instant> = OnceLock::new();
static WRITE_LOCK: Mutex<()> = Mutex::new(());

pub fn log_path() -> PathBuf {
	std::env::temp_dir().join("1620khz_debug.log")
}

/// 起動のたびにログを空にして計測開始時刻を記録する。失敗は無視する。
pub fn init() {
	let _ = START.set(Instant::now());
	let _ = fs::write(log_path(), "");
}

/// C# 版と同じ形式の 1 行を追記する。ログ書き込みの失敗はアプリを止めない。
pub fn write(message: impl AsRef<str>) {
	let Ok(_guard) = WRITE_LOCK
		.lock()
		.or_else(|poisoned| Ok::<_, ()>(poisoned.into_inner()))
	else {
		return;
	};
	let start = *START.get_or_init(Instant::now);
	let now = unsafe { GetLocalTime() };
	let line = format!(
		"[{:02}:{:02}:{:02}.{:03} +{}ms] {}\r\n",
		now.wHour,
		now.wMinute,
		now.wSecond,
		now.wMilliseconds,
		start.elapsed().as_millis(),
		message.as_ref()
	);
	if let Ok(mut file) = OpenOptions::new()
		.create(true)
		.append(true)
		.open(log_path())
	{
		let _ = file.write_all(line.as_bytes());
	}
}

#[macro_export]
macro_rules! debug_log {
	($($arg:tt)*) => {
		$crate::logging::write(format!($($arg)*))
	};
}
