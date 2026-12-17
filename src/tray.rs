//! タスクトレイアイコン、バルーンチップ、右クリックメニュー。

use std::mem::size_of;

use windows::{
	Win32::{
		Foundation::{HINSTANCE, HWND, LPARAM, POINT, WPARAM},
		UI::{
			Shell::{
				NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIIF_WARNING, NIM_ADD,
				NIM_DELETE, NIM_MODIFY, NOTIFY_ICON_DATA_FLAGS, NOTIFYICONDATAW, NOTIFYICONDATAW_0,
				Shell_NotifyIconW,
			},
			WindowsAndMessaging::{
				AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, GetSystemMetrics,
				IDI_APPLICATION, IMAGE_ICON, LoadIconW, LoadImageW, MF_SEPARATOR, MF_STRING,
				PostMessageW, SM_CXSMICON, SM_CYSMICON, SetForegroundWindow, TPM_NONOTIFY,
				TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, WM_APP, WM_CONTEXTMENU,
				WM_LBUTTONDBLCLK, WM_NULL, WM_RBUTTONUP,
			},
		},
	},
	core::{PCWSTR, w},
};

use crate::debug_log;

pub const TRAY_CALLBACK_MESSAGE: u32 = WM_APP + 2;
pub const TRAY_TOOLTIP: &str = "ハイウェイラジオ 情報まとめ";
pub const TRAY_ICON_ID: u32 = 1;
pub const MENU_OPEN: usize = 1;
pub const MENU_EXIT: usize = 2;

/// 埋め込んだ `app.ico`（リソース ID 1）を読み込む。失敗時は既定のアプリアイコン。
pub fn load_app_icon(
	hinstance: HINSTANCE,
	size: i32,
) -> windows::Win32::UI::WindowsAndMessaging::HICON {
	let loaded = unsafe {
		LoadImageW(
			Some(hinstance),
			PCWSTR(1 as _),
			IMAGE_ICON,
			size,
			size,
			windows::Win32::UI::WindowsAndMessaging::LR_DEFAULTCOLOR
				| windows::Win32::UI::WindowsAndMessaging::LR_SHARED,
		)
	};
	if let Ok(handle) = loaded {
		if !handle.0.is_null() {
			return windows::Win32::UI::WindowsAndMessaging::HICON(handle.0);
		}
	}
	unsafe {
		LoadIconW(None, IDI_APPLICATION).unwrap_or(windows::Win32::UI::WindowsAndMessaging::HICON(
			std::ptr::null_mut(),
		))
	}
}

pub fn small_icon_size() -> i32 {
	unsafe { GetSystemMetrics(SM_CXSMICON).max(GetSystemMetrics(SM_CYSMICON)) }
}

fn copy_utf16(destination: &mut [u16], text: &str) {
	destination.fill(0);
	if destination.is_empty() {
		return;
	}
	let encoded: Vec<u16> = text.encode_utf16().collect();
	let count = encoded.len().min(destination.len() - 1);
	destination[..count].copy_from_slice(&encoded[..count]);
}

fn notify_data(
	hwnd: HWND,
	icon: windows::Win32::UI::WindowsAndMessaging::HICON,
) -> NOTIFYICONDATAW {
	let mut data = NOTIFYICONDATAW {
		cbSize: size_of::<NOTIFYICONDATAW>() as u32,
		hWnd: hwnd,
		uID: TRAY_ICON_ID,
		uFlags: NOTIFY_ICON_DATA_FLAGS(0),
		uCallbackMessage: TRAY_CALLBACK_MESSAGE,
		hIcon: icon,
		..Default::default()
	};
	copy_utf16(&mut data.szTip, TRAY_TOOLTIP);
	data
}

pub struct TrayIcon {
	hwnd: HWND,
	icon: windows::Win32::UI::WindowsAndMessaging::HICON,
}

impl TrayIcon {
	pub fn new(hwnd: HWND, icon: windows::Win32::UI::WindowsAndMessaging::HICON) -> Self {
		Self { hwnd, icon }
	}

	/// トレイへ登録する。Explorer 再起動後の再登録にも使う。
	pub fn ensure_installed(&self) -> bool {
		readd_icon(self.hwnd, self.icon)
	}

	/// C# の NotifyIcon.ShowBalloonTip 相当の警告バルーンを表示する。
	pub fn show_balloon(&self, title: &str, text: &str, warning: bool) {
		show_balloon_for(self.hwnd, self.icon, title, text, warning);
	}

	pub fn notify_target(&self) -> (HWND, windows::Win32::UI::WindowsAndMessaging::HICON) {
		(self.hwnd, self.icon)
	}
}

/// タスクトレイへアイコンを登録する。登録済みでも Explorer 再起動後は再登録が必要。
pub fn readd_icon(hwnd: HWND, icon: windows::Win32::UI::WindowsAndMessaging::HICON) -> bool {
	let mut data = notify_data(hwnd, icon);
	data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
	let added = unsafe { Shell_NotifyIconW(NIM_ADD, &data) }.as_bool();
	if !added {
		debug_log!("Shell_NotifyIconW(NIM_ADD) failed");
	}
	added
}

/// 借用を保持せずにバルーンチップを表示するためのヘルパー。
pub fn show_balloon_for(
	hwnd: HWND,
	icon: windows::Win32::UI::WindowsAndMessaging::HICON,
	title: &str,
	text: &str,
	warning: bool,
) {
	let mut data = notify_data(hwnd, icon);
	data.uFlags = NIF_INFO;
	data.dwInfoFlags = if warning { NIIF_WARNING } else { NIIF_INFO };
	data.Anonymous = NOTIFYICONDATAW_0 { uTimeout: 3000 };
	copy_utf16(&mut data.szInfoTitle, title);
	copy_utf16(&mut data.szInfo, text);
	if !unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) }.as_bool() {
		debug_log!("ShowBalloonTip failed");
	}
}

impl Drop for TrayIcon {
	fn drop(&mut self) {
		let data = notify_data(self.hwnd, self.icon);
		unsafe {
			let _ = Shell_NotifyIconW(NIM_DELETE, &data);
		}
	}
}

/// トレイの右クリックメニュー。選択されたコマンド ID（MENU_OPEN / MENU_EXIT）を返す。
pub fn show_context_menu(hwnd: HWND) -> Option<usize> {
	unsafe {
		let menu = CreatePopupMenu().ok()?;
		let append_open = AppendMenuW(menu, MF_STRING, MENU_OPEN, w!("開く(&O)"));
		let append_separator = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
		let append_exit = AppendMenuW(menu, MF_STRING, MENU_EXIT, w!("終了(&X)"));
		if append_open.is_err() || append_separator.is_err() || append_exit.is_err() {
			let _ = DestroyMenu(menu);
			return None;
		}

		let mut point = POINT::default();
		if GetCursorPos(&mut point).is_err() {
			let _ = DestroyMenu(menu);
			return None;
		}
		let _ = SetForegroundWindow(hwnd);
		let command = TrackPopupMenu(
			menu,
			TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY,
			point.x,
			point.y,
			Some(0),
			hwnd,
			None,
		);
		let _ = DestroyMenu(menu);
		// メニューを閉じた後に正しくフォーカスを戻すための定型処理。
		let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
		let id = command.0 as usize;
		if id == 0 { None } else { Some(id) }
	}
}

/// トレイのコールバックメッセージから通知種別を取り出す。
pub fn callback_event(lparam: LPARAM) -> u32 {
	(lparam.0 as u32) & 0xFFFF
}

pub fn is_open_event(event: u32) -> bool {
	event == WM_LBUTTONDBLCLK
}

pub fn is_context_event(event: u32) -> bool {
	event == WM_RBUTTONUP || event == WM_CONTEXTMENU
}
