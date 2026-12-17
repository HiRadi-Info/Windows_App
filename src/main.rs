#![windows_subsystem = "windows"]

use windows::{
	Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW},
	core::HSTRING,
};

fn main() {
	std::panic::set_hook(Box::new(|info| {
		highwayradio_app::logging::write(format!(
			"PANIC: {info}\n{}",
			std::backtrace::Backtrace::force_capture()
		));
	}));
	if let Err(error) = highwayradio_app::window::run() {
		unsafe {
			let _ = MessageBoxW(
				None,
				&HSTRING::from(format!("アプリの起動に失敗しました。\n\n{error}")),
				&HSTRING::from("起動エラー"),
				MB_OK | MB_ICONERROR,
			);
		}
	}
}
