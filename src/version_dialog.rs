//! バージョン情報ダイアログ。
//! 現在のバージョン表示、更新確認、確認後のダウンロードと更新適用を行う。

use std::{
	cell::RefCell,
	ffi::c_void,
	mem::size_of,
	path::{Path, PathBuf},
	rc::Rc,
	sync::{
		Arc, Mutex, OnceLock,
		atomic::{AtomicBool, Ordering},
	},
	thread,
};

use windows::{
	Win32::{
		Foundation::{COLORREF, ERROR_SUCCESS, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM},
		Graphics::{
			Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute},
			Gdi::{
				BeginPaint, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateFontW, CreateSolidBrush,
				DEFAULT_CHARSET, DEFAULT_PITCH, DT_CENTER, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER,
				DeleteObject, DrawFocusRect, DrawTextW, EndPaint, FF_DONTCARE, FW_NORMAL, FillRect,
				FrameRect, HBRUSH, HDC, HFONT, HGDIOBJ, OUT_DEFAULT_PRECIS, PAINTSTRUCT,
				SelectObject, SetBkColor, SetBkMode, SetTextColor, TRANSPARENT,
			},
		},
		System::{
			LibraryLoader::GetModuleHandleW,
			Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW},
		},
		UI::{
			Controls::{DRAWITEMSTRUCT, ODS_DISABLED, ODS_FOCUS, ODS_NOFOCUSRECT, ODS_SELECTED},
			HiDpi::{GetDpiForSystem, GetDpiForWindow},
			Input::KeyboardAndMouse::{EnableWindow, SetFocus},
			WindowsAndMessaging::{
				AdjustWindowRectEx, BN_CLICKED, BS_OWNERDRAW, CS_HREDRAW, CS_VREDRAW,
				CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
				GetWindowLongPtrW, GetWindowRect, GetWindowTextW, HICON, HMENU, IDC_ARROW, IDYES,
				IsDialogMessageW, LoadCursorW, MB_ICONERROR, MB_ICONQUESTION, MB_OK, MB_YESNO, MSG,
				MessageBoxW, PostMessageW, PostQuitMessage, RegisterClassExW, SW_SHOW,
				SendMessageW, SetForegroundWindow, SetWindowLongPtrW, SetWindowTextW, ShowWindow,
				TranslateMessage, WM_APP, WM_CLOSE, WM_COMMAND, WM_CTLCOLORSTATIC, WM_DESTROY,
				WM_DRAWITEM, WM_ERASEBKGND, WM_PAINT, WM_SETFONT, WNDCLASSEXW, WS_CAPTION,
				WS_CHILD, WS_CLIPCHILDREN, WS_EX_CONTROLPARENT, WS_EX_DLGMODALFRAME, WS_POPUP,
				WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
			},
		},
	},
	core::{HSTRING, PCWSTR, w},
};

use crate::{
	debug_log, protocol,
	protocol::VersionCheck,
	updater,
	version::{VERSION, numeric_version},
};

const DIALOG_CLASS: PCWSTR = w!("HighwayRadioVersionDialog");
const WM_APP_CHECK_DONE: u32 = WM_APP + 10;
const WM_APP_DOWNLOAD_PROGRESS: u32 = WM_APP + 11;

const ID_BTN_CHECK: i32 = 101;
const ID_BTN_DOWNLOAD: i32 = 102;
const ID_BTN_CLOSE: i32 = 103;

pub type ApplyUpdateFn = Box<dyn FnMut(&Path) -> Result<(), String>>;

static REGISTER_CLASS_ONCE: OnceLock<()> = OnceLock::new();

#[derive(Clone, Copy)]
struct Palette {
	bg: COLORREF,
	fg: COLORREF,
	btn_bg: COLORREF,
	border: COLORREF,
	green: COLORREF,
	white: COLORREF,
	btn_pressed: COLORREF,
	green_pressed: COLORREF,
	disabled_fg: COLORREF,
}

impl Palette {
	fn for_theme(dark: bool) -> Self {
		if dark {
			let bg = rgb(32, 32, 32);
			let fg = rgb(240, 240, 240);
			let btn_bg = rgb(58, 58, 58);
			let green = rgb(0, 120, 60);
			Self {
				bg,
				fg,
				btn_bg,
				border: rgb(80, 80, 80),
				green,
				white: rgb(255, 255, 255),
				btn_pressed: blend(btn_bg, fg, 15),
				green_pressed: blend(green, rgb(0, 0, 0), 20),
				disabled_fg: blend(fg, bg, 50),
			}
		} else {
			let bg = rgb(255, 255, 255);
			let fg = rgb(20, 20, 20);
			let btn_bg = rgb(240, 240, 240);
			let green = rgb(0, 120, 60);
			Self {
				bg,
				fg,
				btn_bg,
				border: rgb(190, 190, 190),
				green,
				white: rgb(255, 255, 255),
				btn_pressed: blend(btn_bg, fg, 15),
				green_pressed: blend(green, rgb(0, 0, 0), 20),
				disabled_fg: blend(fg, bg, 50),
			}
		}
	}
}

fn rgb(red: u8, green: u8, blue: u8) -> COLORREF {
	COLORREF(u32::from(red) | (u32::from(green) << 8) | (u32::from(blue) << 16))
}

fn blend(first: COLORREF, second: COLORREF, second_percent: u32) -> COLORREF {
	let mix = |shift: u32| -> u32 {
		let a = (first.0 >> shift) & 0xFF;
		let b = (second.0 >> shift) & 0xFF;
		((a * (100 - second_percent) + b * second_percent) / 100) & 0xFF
	};
	COLORREF(mix(0) | (mix(8) << 8) | (mix(16) << 16))
}

struct DialogGdi {
	bg_brush: HBRUSH,
	btn_brush: HBRUSH,
	btn_pressed_brush: HBRUSH,
	green_brush: HBRUSH,
	green_pressed_brush: HBRUSH,
	border_brush: HBRUSH,
	font: HFONT,
	pal: Palette,
}

impl DialogGdi {
	fn new(pal: Palette, dpi: u32) -> Self {
		unsafe {
			let bg_brush = CreateSolidBrush(pal.bg);
			let btn_brush = CreateSolidBrush(pal.btn_bg);
			let btn_pressed_brush = CreateSolidBrush(pal.btn_pressed);
			let green_brush = CreateSolidBrush(pal.green);
			let green_pressed_brush = CreateSolidBrush(pal.green_pressed);
			let border_brush = CreateSolidBrush(pal.border);
			let face = HSTRING::from("Yu Gothic UI");
			let font = CreateFontW(
				-scale(12, dpi).max(1),
				0,
				0,
				0,
				FW_NORMAL.0 as i32,
				0,
				0,
				0,
				DEFAULT_CHARSET,
				OUT_DEFAULT_PRECIS,
				CLIP_DEFAULT_PRECIS,
				CLEARTYPE_QUALITY,
				DEFAULT_PITCH.0 as u32 | FF_DONTCARE.0 as u32,
				&face,
			);
			Self {
				bg_brush,
				btn_brush,
				btn_pressed_brush,
				green_brush,
				green_pressed_brush,
				border_brush,
				font,
				pal,
			}
		}
	}
}

impl Drop for DialogGdi {
	fn drop(&mut self) {
		unsafe {
			for handle in [
				self.bg_brush.0,
				self.btn_brush.0,
				self.btn_pressed_brush.0,
				self.green_brush.0,
				self.green_pressed_brush.0,
				self.border_brush.0,
				self.font.0,
			] {
				if !handle.is_null() {
					let _ = DeleteObject(HGDIOBJ(handle));
				}
			}
		}
	}
}

/// GDI ハンドルはダイアログ状態の借用を手放してから描画処理へ渡す。
#[derive(Clone, Copy)]
struct DialogVisual {
	pal: Palette,
	dpi: u32,
	btn_brush: HBRUSH,
	btn_pressed_brush: HBRUSH,
	green_brush: HBRUSH,
	green_pressed_brush: HBRUSH,
	border_brush: HBRUSH,
	font: HFONT,
}

impl DialogGdi {
	fn visual(&self) -> DialogVisual {
		DialogVisual {
			pal: self.pal,
			dpi: 0,
			btn_brush: self.btn_brush,
			btn_pressed_brush: self.btn_pressed_brush,
			green_brush: self.green_brush,
			green_pressed_brush: self.green_pressed_brush,
			border_brush: self.border_brush,
			font: self.font,
		}
	}

	fn visual_with_dpi(&self, dpi: u32) -> DialogVisual {
		let mut visual = self.visual();
		visual.dpi = dpi;
		visual
	}
}

impl DialogVisual {
	fn draw_item(self, lparam: LPARAM) {
		if lparam.0 == 0 {
			return;
		}
		let item = unsafe { &*(lparam.0 as *const DRAWITEMSTRUCT) };
		let selected = (item.itemState.0 & ODS_SELECTED.0) != 0;
		let disabled = (item.itemState.0 & ODS_DISABLED.0) != 0;
		let is_green = item.CtlID == ID_BTN_DOWNLOAD as u32;
		let pal = self.pal;

		let brush = if is_green {
			if selected {
				self.green_pressed_brush
			} else {
				self.green_brush
			}
		} else if selected {
			self.btn_pressed_brush
		} else {
			self.btn_brush
		};
		let text_color = if disabled {
			if is_green {
				blend(pal.white, pal.green, 45)
			} else {
				pal.disabled_fg
			}
		} else if is_green {
			pal.white
		} else {
			pal.fg
		};

		unsafe {
			FillRect(item.hDC, &item.rcItem, brush);
			if !is_green {
				FrameRect(item.hDC, &item.rcItem, self.border_brush);
			}
			let old_font = SelectObject(item.hDC, HGDIOBJ(self.font.0));
			SetBkMode(item.hDC, TRANSPARENT);
			SetTextColor(item.hDC, text_color);
			let mut buffer = [0u16; 256];
			let len = GetWindowTextW(item.hwndItem, &mut buffer).max(0) as usize;
			let mut text = buffer[..len.min(buffer.len())].to_vec();
			let mut text_rect = item.rcItem;
			if selected {
				text_rect.top += scale(1, self.dpi);
			}
			DrawTextW(
				item.hDC,
				&mut text,
				&mut text_rect,
				DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
			);
			if (item.itemState.0 & ODS_FOCUS.0) != 0 && (item.itemState.0 & ODS_NOFOCUSRECT.0) == 0
			{
				let _ = DrawFocusRect(item.hDC, &item.rcItem);
			}
			if !old_font.0.is_null() {
				SelectObject(item.hDC, old_font);
			}
		}
	}
}

enum DownloadState {
	Running { received: u64, total: Option<u64> },
	Done(Result<PathBuf, String>),
}

#[derive(Clone, Copy)]
struct DialogControls {
	hwnd: HWND,
	label_status: HWND,
	btn_check: HWND,
	btn_download: HWND,
	btn_close: HWND,
}

struct VersionDialogState {
	hwnd: HWND,
	dpi: u32,
	gdi: DialogGdi,
	btn_check: HWND,
	label_status: HWND,
	btn_download: HWND,
	btn_close: HWND,
	download_url: Option<String>,
	latest_version: Option<String>,
	checking: bool,
	downloading: bool,
	update_applied: bool,
	cancelled: Arc<AtomicBool>,
	check_result: Arc<Mutex<Option<Result<VersionCheck, String>>>>,
	download_state: Arc<Mutex<Option<DownloadState>>>,
	apply_update: Option<ApplyUpdateFn>,
}

impl VersionDialogState {
	fn controls(&self) -> DialogControls {
		DialogControls {
			hwnd: self.hwnd,
			label_status: self.label_status,
			btn_check: self.btn_check,
			btn_download: self.btn_download,
			btn_close: self.btn_close,
		}
	}
}

fn set_status(label_status: HWND, text: &str) {
	unsafe {
		let _ = SetWindowTextW(label_status, &HSTRING::from(text));
	}
}

fn set_buttons_enabled(btn_check: HWND, btn_download: HWND, btn_close: HWND, enabled: bool) {
	unsafe {
		let _ = EnableWindow(btn_check, enabled);
		let _ = EnableWindow(btn_download, enabled);
		let _ = EnableWindow(btn_close, enabled);
	}
}

fn scale(value: i32, dpi: u32) -> i32 {
	(value * dpi as i32 + 48) / 96
}

fn is_dark_mode() -> bool {
	let mut value: u32 = 0;
	let mut size = size_of::<u32>() as u32;
	let status = unsafe {
		RegGetValueW(
			HKEY_CURRENT_USER,
			w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
			w!("AppsUseLightTheme"),
			RRF_RT_REG_DWORD,
			None,
			Some((&mut value as *mut u32).cast()),
			Some(&mut size),
		)
	};
	status == ERROR_SUCCESS && value == 0
}

/// バージョン情報ダイアログをモーダル表示する。
/// 更新の適用を開始してダイアログが閉じた場合に `true` を返す。
pub fn show_version_dialog(
	owner: HWND,
	icon_big: HICON,
	icon_small: HICON,
	apply_update: ApplyUpdateFn,
) -> bool {
	let module = match unsafe { GetModuleHandleW(None) } {
		Ok(module) => module,
		Err(error) => {
			debug_log!("VersionDialog GetModuleHandleW failed: {error}");
			return false;
		}
	};
	let hinstance = HINSTANCE(module.0);

	REGISTER_CLASS_ONCE.get_or_init(|| unsafe {
		let cursor = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
		let window_class = WNDCLASSEXW {
			cbSize: size_of::<WNDCLASSEXW>() as u32,
			style: CS_HREDRAW | CS_VREDRAW,
			lpfnWndProc: Some(version_dialog_proc),
			hInstance: hinstance,
			hIcon: icon_big,
			hCursor: cursor,
			hIconSm: icon_small,
			lpszClassName: DIALOG_CLASS,
			..Default::default()
		};
		let _ = RegisterClassExW(&window_class);
	});

	let mut dpi = unsafe { GetDpiForWindow(owner) };
	if dpi == 0 {
		dpi = unsafe { GetDpiForSystem() };
	}
	if dpi == 0 {
		dpi = 96;
	}

	let dark = is_dark_mode();
	let palette = Palette::for_theme(dark);
	let gdi = DialogGdi::new(palette, dpi);

	let style = WS_POPUP | WS_CAPTION | WS_SYSMENU | WS_CLIPCHILDREN;
	let ex_style = WS_EX_DLGMODALFRAME | WS_EX_CONTROLPARENT;
	let mut outer = RECT {
		left: 0,
		top: 0,
		right: scale(400, dpi),
		bottom: scale(230, dpi),
	};
	unsafe {
		let _ = AdjustWindowRectEx(&mut outer, style, false, ex_style);
	}
	let width = outer.right - outer.left;
	let height = outer.bottom - outer.top;
	let mut owner_rect = RECT::default();
	unsafe {
		let _ = GetWindowRect(owner, &mut owner_rect);
	}
	let x = owner_rect.left + (owner_rect.right - owner_rect.left - width) / 2;
	let y = owner_rect.top + (owner_rect.bottom - owner_rect.top - height) / 2;

	let hwnd = match unsafe {
		CreateWindowExW(
			ex_style,
			DIALOG_CLASS,
			&HSTRING::from("バージョン情報"),
			style,
			x.max(0),
			y.max(0),
			width,
			height,
			Some(owner),
			None,
			Some(hinstance),
			None,
		)
	} {
		Ok(hwnd) => hwnd,
		Err(error) => {
			debug_log!("VersionDialog CreateWindowExW failed: {error}");
			return false;
		}
	};

	let s = |value: i32| scale(value, dpi);
	let current_text = format!("現在のバージョン: {VERSION}");
	let label_current = create_static(hwnd, hinstance, &current_text, s(20), s(20), s(360), s(22));
	let btn_check = create_button(
		hwnd,
		hinstance,
		ID_BTN_CHECK,
		"アップデートの確認",
		(s(20), s(55), s(160), s(32)),
		true,
	);
	let label_status = create_static(hwnd, hinstance, "", s(20), s(100), s(360), s(42));
	let btn_download = create_button(
		hwnd,
		hinstance,
		ID_BTN_DOWNLOAD,
		"更新する",
		(s(20), s(150), s(130), s(32)),
		false,
	);
	let btn_close = create_button(
		hwnd,
		hinstance,
		ID_BTN_CLOSE,
		"閉じる",
		(s(300), s(150), s(80), s(32)),
		true,
	);

	for control in [
		label_current,
		label_status,
		btn_check,
		btn_download,
		btn_close,
	] {
		unsafe {
			let _ = SendMessageW(
				control,
				WM_SETFONT,
				Some(WPARAM(gdi.font.0 as usize)),
				Some(LPARAM(1)),
			);
		}
	}

	let state = Rc::new(RefCell::new(VersionDialogState {
		hwnd,
		dpi,
		gdi,
		btn_check,
		label_status,
		btn_download,
		btn_close,
		download_url: None,
		latest_version: None,
		checking: false,
		downloading: false,
		update_applied: false,
		cancelled: Arc::new(AtomicBool::new(false)),
		check_result: Arc::new(Mutex::new(None)),
		download_state: Arc::new(Mutex::new(None)),
		apply_update: Some(apply_update),
	}));

	unsafe {
		SetWindowLongPtrW(
			hwnd,
			windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA,
			Rc::as_ptr(&state) as isize,
		);
		if dark {
			let enabled: i32 = 1;
			let _ = DwmSetWindowAttribute(
				hwnd,
				DWMWA_USE_IMMERSIVE_DARK_MODE,
				(&enabled as *const i32).cast(),
				size_of::<i32>() as u32,
			);
		}
		let _ = EnableWindow(owner, false);
		let _ = ShowWindow(hwnd, SW_SHOW);
		let _ = SetForegroundWindow(hwnd);
		let _ = SetFocus(Some(btn_check));
	}

	let mut message = MSG::default();
	loop {
		let result = unsafe { GetMessageW(&mut message, None, 0, 0) };
		if result.0 <= 0 {
			break;
		}
		if unsafe { IsDialogMessageW(hwnd, &message) }.as_bool() {
			continue;
		}
		unsafe {
			let _ = TranslateMessage(&message);
			DispatchMessageW(&message);
		}
	}

	let applied = state.borrow().update_applied;
	unsafe {
		let _ = EnableWindow(owner, true);
		let _ = SetForegroundWindow(owner);
	}
	drop(state);
	applied
}

fn create_static(
	parent: HWND,
	hinstance: HINSTANCE,
	text: &str,
	x: i32,
	y: i32,
	width: i32,
	height: i32,
) -> HWND {
	let style = WS_CHILD
		| WS_VISIBLE
		| windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(
			windows::Win32::System::SystemServices::SS_LEFT.0
				| windows::Win32::System::SystemServices::SS_NOPREFIX.0,
		);
	unsafe {
		CreateWindowExW(
			windows::Win32::UI::WindowsAndMessaging::WINDOW_EX_STYLE(0),
			w!("STATIC"),
			&HSTRING::from(text),
			style,
			x,
			y,
			width,
			height,
			Some(parent),
			None,
			Some(hinstance),
			None,
		)
		.unwrap_or_default()
	}
}

fn create_button(
	parent: HWND,
	hinstance: HINSTANCE,
	id: i32,
	text: &str,
	bounds: (i32, i32, i32, i32),
	visible: bool,
) -> HWND {
	let (x, y, width, height) = bounds;
	let mut style = WS_CHILD
		| WS_TABSTOP
		| windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(BS_OWNERDRAW as u32);
	if visible {
		style |= WS_VISIBLE;
	}
	unsafe {
		CreateWindowExW(
			windows::Win32::UI::WindowsAndMessaging::WINDOW_EX_STYLE(0),
			w!("BUTTON"),
			&HSTRING::from(text),
			style,
			x,
			y,
			width,
			height,
			Some(parent),
			Some(HMENU(id as usize as *mut c_void)),
			Some(hinstance),
			None,
		)
		.unwrap_or_default()
	}
}

fn start_check(state: &Rc<RefCell<VersionDialogState>>) {
	let (hwnd_raw, slot, current_numeric) = {
		let mut dialog = state.borrow_mut();
		if dialog.checking || dialog.downloading {
			return;
		}
		dialog.checking = true;
		let slot = dialog.check_result.clone();
		if let Ok(mut guard) = slot.lock() {
			*guard = None;
		}
		let controls = dialog.controls();
		(controls, slot, numeric_version(VERSION).to_string())
	};
	let (controls, slot, current_numeric) = (hwnd_raw, slot, current_numeric);
	set_status(controls.label_status, "確認中...");
	unsafe {
		let _ = EnableWindow(controls.btn_check, false);
		let _ = ShowWindow(
			controls.btn_download,
			windows::Win32::UI::WindowsAndMessaging::SW_HIDE,
		);
	}
	let hwnd_raw = controls.hwnd.0 as isize;

	let spawn_result = thread::Builder::new()
		.name("VersionCheck".to_string())
		.spawn(move || {
			let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
				updater::check_for_update(&current_numeric)
			}))
			.unwrap_or_else(|_| Err("更新確認処理で内部エラーが発生しました".to_string()));
			if let Ok(mut guard) = slot.lock() {
				*guard = Some(result);
			}
			let hwnd = HWND(hwnd_raw as *mut c_void);
			unsafe {
				let _ = PostMessageW(Some(hwnd), WM_APP_CHECK_DONE, WPARAM(0), LPARAM(0));
			}
		});
	if let Err(error) = spawn_result {
		state.borrow_mut().checking = false;
		set_status(controls.label_status, &format!("通信エラー: {error}"));
		unsafe {
			let _ = EnableWindow(controls.btn_check, true);
		}
	}
}

fn handle_check_done(state: &Rc<RefCell<VersionDialogState>>) {
	let result = {
		let slot = state.borrow().check_result.clone();
		slot.lock().ok().and_then(|mut guard| guard.take())
	};
	let Some(result) = result else {
		return;
	};
	let (controls, status, show_download) = {
		let mut dialog = state.borrow_mut();
		dialog.checking = false;
		let controls = dialog.controls();
		let (status, show_download) = match result {
			Ok(VersionCheck::Newer(latest)) => {
				dialog.latest_version = Some(latest.clone());
				dialog.download_url = Some(protocol::download_url(&latest));
				(format!("新しいバージョン {latest} が利用可能です。"), true)
			}
			Ok(VersionCheck::UpToDate) => {
				dialog.latest_version = None;
				dialog.download_url = None;
				("最新バージョンです。".to_string(), false)
			}
			Ok(VersionCheck::Unavailable) => {
				dialog.latest_version = None;
				dialog.download_url = None;
				(
					"アップデート情報を取得できませんでした。".to_string(),
					false,
				)
			}
			Err(error) => {
				dialog.latest_version = None;
				dialog.download_url = None;
				(format!("通信エラー: {error}"), false)
			}
		};
		(controls, status, show_download)
	};
	set_status(controls.label_status, &status);
	unsafe {
		let _ = EnableWindow(controls.btn_check, true);
		if show_download {
			let _ = ShowWindow(controls.btn_download, SW_SHOW);
		}
	}
}

fn handle_download_clicked(state: &Rc<RefCell<VersionDialogState>>) {
	let info = {
		let dialog = state.borrow();
		if dialog.downloading || dialog.checking {
			return;
		}
		match (dialog.latest_version.clone(), dialog.download_url.clone()) {
			(Some(latest), Some(url)) if !latest.is_empty() && !url.is_empty() => {
				Some((dialog.hwnd, latest, url))
			}
			_ => None,
		}
	};
	let Some((hwnd, latest, url)) = info else {
		return;
	};

	let question = format!(
		"バージョン {latest} に更新します。\n\n更新後、アプリは自動的に再起動します。\nよろしいですか？"
	);
	let answer = unsafe {
		MessageBoxW(
			Some(hwnd),
			&HSTRING::from(question),
			&HSTRING::from("アップデートの確認"),
			MB_YESNO | MB_ICONQUESTION,
		)
	};
	if answer != IDYES {
		return;
	}

	let (controls, slot, cancelled, hwnd_raw) = {
		let mut dialog = state.borrow_mut();
		if dialog.downloading || dialog.checking {
			return;
		}
		dialog.downloading = true;
		dialog.cancelled.store(false, Ordering::SeqCst);
		let controls = dialog.controls();
		let slot = dialog.download_state.clone();
		if let Ok(mut guard) = slot.lock() {
			*guard = None;
		}
		(
			controls,
			slot,
			dialog.cancelled.clone(),
			dialog.hwnd.0 as isize,
		)
	};
	set_status(controls.label_status, "ダウンロード中...");
	set_buttons_enabled(
		controls.btn_check,
		controls.btn_download,
		controls.btn_close,
		false,
	);

	let spawn_result = thread::Builder::new()
		.name("UpdateDownload".to_string())
		.spawn(move || {
			let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
				(|| -> Result<PathBuf, String> {
					if cancelled.load(Ordering::SeqCst) {
						return Err("ダウンロードを中止しました".to_string());
					}
					let target = updater::prepare_update_target()?;
					let mut last_key: Option<u64> = None;
					let progress_slot = slot.clone();
					let progress_cancelled = cancelled.clone();
					updater::download_to(&url, &target, move |received, total| {
						if progress_cancelled.load(Ordering::SeqCst) {
							return false;
						}
						let key = match total {
							Some(total) if total > 0 => ((received * 100) / total).min(100),
							_ => 1_000_000 + received / (1024 * 1024),
						};
						if last_key != Some(key) {
							last_key = Some(key);
							if let Ok(mut guard) = progress_slot.lock() {
								*guard = Some(DownloadState::Running { received, total });
							}
							let hwnd = HWND(hwnd_raw as *mut c_void);
							unsafe {
								let _ = PostMessageW(
									Some(hwnd),
									WM_APP_DOWNLOAD_PROGRESS,
									WPARAM(0),
									LPARAM(0),
								);
							}
						}
						true
					})?;
					if cancelled.load(Ordering::SeqCst) {
						return Err("ダウンロードを中止しました".to_string());
					}
					Ok(target)
				})()
			}))
			.unwrap_or_else(|_| Err("ダウンロード処理で内部エラーが発生しました".to_string()));
			if let Ok(mut guard) = slot.lock() {
				*guard = Some(DownloadState::Done(result));
			}
			let hwnd = HWND(hwnd_raw as *mut c_void);
			unsafe {
				let _ = PostMessageW(Some(hwnd), WM_APP_DOWNLOAD_PROGRESS, WPARAM(0), LPARAM(0));
			}
		});

	if let Err(error) = spawn_result {
		state.borrow_mut().downloading = false;
		set_status(
			controls.label_status,
			&format!("ダウンロードに失敗しました: {error}"),
		);
		set_buttons_enabled(
			controls.btn_check,
			controls.btn_download,
			controls.btn_close,
			true,
		);
		unsafe {
			let _ = MessageBoxW(
				Some(controls.hwnd),
				&HSTRING::from(format!("更新に失敗しました。\n\n{error}")),
				&HSTRING::from("エラー"),
				MB_OK | MB_ICONERROR,
			);
		}
	}
}

fn handle_download_progress(state: &Rc<RefCell<VersionDialogState>>) {
	let pending = {
		let slot = state.borrow().download_state.clone();
		slot.lock().ok().and_then(|mut guard| guard.take())
	};
	let Some(pending) = pending else {
		return;
	};

	match pending {
		DownloadState::Running { received, total } => {
			let (downloading, label_status) = {
				let dialog = state.borrow();
				(dialog.downloading, dialog.label_status)
			};
			if !downloading {
				return;
			}
			let status = match total {
				Some(total) if total > 0 => {
					format!("ダウンロード中... {}%", ((received * 100) / total).min(100))
				}
				_ => format!("ダウンロード中... {} MB", received / (1024 * 1024)),
			};
			set_status(label_status, &status);
		}
		DownloadState::Done(Ok(path)) => {
			let (controls, mut apply_update) = {
				let mut dialog = state.borrow_mut();
				(dialog.controls(), dialog.apply_update.take())
			};
			set_status(controls.label_status, "更新を適用しています...");
			let apply_result = match apply_update.as_mut() {
				Some(apply_update) => apply_update(&path),
				None => Err("更新適用処理が見つかりません".to_string()),
			};
			match apply_result {
				Ok(()) => {
					{
						let mut dialog = state.borrow_mut();
						dialog.downloading = false;
						dialog.update_applied = true;
					}
					unsafe {
						let _ = DestroyWindow(controls.hwnd);
					}
				}
				Err(error) => {
					debug_log!("Update apply failed: {error}");
					{
						let mut dialog = state.borrow_mut();
						dialog.downloading = false;
						dialog.apply_update = apply_update;
					}
					set_status(
						controls.label_status,
						&format!("更新の適用に失敗しました: {error}"),
					);
					set_buttons_enabled(
						controls.btn_check,
						controls.btn_download,
						controls.btn_close,
						true,
					);
					unsafe {
						let _ = MessageBoxW(
							Some(controls.hwnd),
							&HSTRING::from(format!("アップデートの適用に失敗しました:\n\n{error}")),
							&HSTRING::from("エラー"),
							MB_OK | MB_ICONERROR,
						);
					}
				}
			}
		}
		DownloadState::Done(Err(error)) => {
			debug_log!("Update download failed: {error}");
			let controls = {
				let mut dialog = state.borrow_mut();
				dialog.downloading = false;
				dialog.controls()
			};
			set_status(
				controls.label_status,
				&format!("ダウンロードに失敗しました: {error}"),
			);
			set_buttons_enabled(
				controls.btn_check,
				controls.btn_download,
				controls.btn_close,
				true,
			);
			unsafe {
				let _ = MessageBoxW(
					Some(controls.hwnd),
					&HSTRING::from(format!("更新に失敗しました。\n\n{error}")),
					&HSTRING::from("エラー"),
					MB_OK | MB_ICONERROR,
				);
			}
		}
	}
}

unsafe extern "system" fn version_dialog_proc(
	hwnd: HWND,
	message: u32,
	wparam: WPARAM,
	lparam: LPARAM,
) -> LRESULT {
	let pointer =
		unsafe { GetWindowLongPtrW(hwnd, windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA) }
			as *const RefCell<VersionDialogState>;
	if pointer.is_null() {
		return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
	}
	let state = unsafe {
		Rc::increment_strong_count(pointer);
		Rc::from_raw(pointer)
	};

	match message {
		WM_ERASEBKGND => {
			let bg_brush = state.borrow().gdi.bg_brush;
			let mut rect = RECT::default();
			unsafe {
				let _ = windows::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd, &mut rect);
				let hdc = HDC(wparam.0 as *mut c_void);
				FillRect(hdc, &rect, bg_brush);
			}
			LRESULT(1)
		}
		WM_PAINT => {
			let mut paint = PAINTSTRUCT::default();
			unsafe {
				let _ = BeginPaint(hwnd, &mut paint);
				let _ = EndPaint(hwnd, &paint);
			}
			LRESULT(0)
		}
		WM_CTLCOLORSTATIC => {
			let (pal, bg_brush) = {
				let dialog = state.borrow();
				(dialog.gdi.pal, dialog.gdi.bg_brush)
			};
			unsafe {
				let hdc = HDC(wparam.0 as *mut c_void);
				SetTextColor(hdc, pal.fg);
				SetBkColor(hdc, pal.bg);
			}
			LRESULT(bg_brush.0 as isize)
		}
		WM_DRAWITEM => {
			let visual = {
				let dialog = state.borrow();
				dialog.gdi.visual_with_dpi(dialog.dpi)
			};
			visual.draw_item(lparam);
			LRESULT(0)
		}
		WM_COMMAND => {
			let id = (wparam.0 & 0xFFFF) as i32;
			let notification = ((wparam.0 >> 16) & 0xFFFF) as u32;
			if notification == BN_CLICKED {
				match id {
					ID_BTN_CHECK | 1 => start_check(&state),
					ID_BTN_DOWNLOAD => handle_download_clicked(&state),
					ID_BTN_CLOSE => {
						let downloading = state.borrow().downloading;
						if !downloading {
							unsafe {
								let _ = DestroyWindow(hwnd);
							}
						}
					}
					2 => {
						// Esc / Cancel。ダウンロード中は無効化された「閉じる」と同じ扱い。
						let downloading = state.borrow().downloading;
						if !downloading {
							unsafe {
								let _ = DestroyWindow(hwnd);
							}
						}
					}
					_ => {}
				}
			}
			LRESULT(0)
		}
		WM_APP_CHECK_DONE => {
			handle_check_done(&state);
			LRESULT(0)
		}
		WM_APP_DOWNLOAD_PROGRESS => {
			handle_download_progress(&state);
			LRESULT(0)
		}
		WM_CLOSE => {
			let cancelled = state.borrow().cancelled.clone();
			cancelled.store(true, Ordering::SeqCst);
			unsafe {
				let _ = DestroyWindow(hwnd);
			}
			LRESULT(0)
		}
		WM_DESTROY => {
			let cancelled = state.borrow().cancelled.clone();
			cancelled.store(true, Ordering::SeqCst);
			unsafe {
				SetWindowLongPtrW(
					hwnd,
					windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA,
					0,
				);
				PostQuitMessage(0);
			}
			LRESULT(0)
		}
		_ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
	}
}
