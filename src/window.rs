//! メインウィンドウ、トレイ常駐、ホットキー、単一インスタンス通知、WebView2 の統合。

use std::{
	cell::RefCell,
	ffi::c_void,
	mem::size_of,
	path::PathBuf,
	rc::Rc,
	sync::{
		Arc,
		atomic::{AtomicBool, Ordering},
	},
	thread::{self, JoinHandle},
	time::{Duration, Instant},
};

use webview2_com::ExecuteScriptCompletedHandler;
use windows::{
	Win32::{
		Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM},
		Graphics::{
			Dwm::{DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DwmSetWindowAttribute},
			Gdi::{
				BeginPaint, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, COLOR_WINDOW, CreateFontW,
				DEFAULT_CHARSET, DEFAULT_PITCH, DT_CENTER, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER,
				DeleteObject, DrawTextW, EndPaint, FF_DONTCARE, FW_NORMAL, FillRect,
				GetStockObject, HBRUSH, HFONT, HGDIOBJ, InvalidateRect, OUT_DEFAULT_PRECIS,
				PAINTSTRUCT, SelectObject, SetBkMode, SetTextColor, TRANSPARENT, WHITE_BRUSH,
			},
		},
		System::{
			Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
			LibraryLoader::GetModuleHandleW,
			Threading::{AttachThreadInput, GetCurrentThreadId},
		},
		UI::{
			HiDpi::GetDpiForSystem,
			Input::KeyboardAndMouse::{
				GetKeyState, HOT_KEY_MODIFIERS, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT,
				RegisterHotKey, UnregisterHotKey, VK_MENU,
			},
			WindowsAndMessaging::{
				CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, CreateWindowExW, DefWindowProcW,
				DestroyWindow, DispatchMessageW, GetClientRect, GetForegroundWindow, GetMessageW,
				GetSystemMetrics, GetWindowLongPtrW, GetWindowThreadProcessId, HICON, IDC_ARROW,
				IsIconic, IsWindowVisible, LoadCursorW, MB_ICONERROR, MB_OK, MSG, MessageBoxW,
				PostMessageW, PostQuitMessage, RegisterClassExW, RegisterWindowMessageW, SM_CXICON,
				SM_CXSMICON, SM_CYICON, SM_CYSMICON, SW_HIDE, SW_RESTORE, SW_SHOW,
				SetForegroundWindow, SetWindowLongPtrW, ShowWindow, TranslateMessage, WM_APP,
				WM_CLOSE, WM_DESTROY, WM_ENDSESSION, WM_HOTKEY, WM_KEYDOWN, WM_PAINT,
				WM_QUERYENDSESSION, WM_SIZE, WM_SYSKEYDOWN, WNDCLASSEXW,
			},
		},
	},
	core::{HSTRING, PCWSTR, w},
};

use crate::{
	autostart, debug_log, protocol, settings, single_instance, tray, updater, version,
	version_dialog,
	webview::{self, WebViewHost},
};

const WINDOW_CLASS: PCWSTR = windows::core::w!("HighwayRadioAppMainWindow");
const WINDOW_TITLE: &str = "ハイウェイラジオ 情報まとめ";
pub const WM_APP_SHOW_WINDOW: u32 = WM_APP + 1;
pub const WM_APP_SHOW_VERSION: u32 = WM_APP + 3;
const HOTKEY_ID: i32 = 1;
const HOTKEY_VK: u32 = 0x48; // 'H'
const HOTKEY_MODIFIERS_VALUE: HOT_KEY_MODIFIERS =
	HOT_KEY_MODIFIERS(MOD_CONTROL.0 | MOD_SHIFT.0 | MOD_NOREPEAT.0);

pub struct App {
	pub(crate) hwnd: HWND,
	pub(crate) exe_path: PathBuf,
	settings_path: PathBuf,
	settings: settings::AppSettings,
	pub(crate) shortcut_enabled: bool,
	hotkey_registered: bool,
	user_wants_shortcut: bool,
	pub(crate) real_exit: bool,
	ending_session: bool,
	pub(crate) webview: Option<WebViewHost>,
	pub(crate) webview_error: Option<String>,
	pub(crate) first_navigation_completed: bool,
	tray: Option<tray::TrayIcon>,
	last_activate: Option<Instant>,
	loading_font: HFONT,
	icon_big: HICON,
	icon_small: HICON,
	taskbar_created_message: u32,
}

struct CleanupResources {
	tray: Option<tray::TrayIcon>,
	host: Option<WebViewHost>,
	font: HFONT,
}

impl Drop for CleanupResources {
	fn drop(&mut self) {
		drop(self.tray.take());
		if let Some(host) = self.host.take() {
			host.close();
		}
		if !self.font.0.is_null() {
			unsafe {
				let _ = DeleteObject(HGDIOBJ(self.font.0));
			}
		}
	}
}

impl App {
	fn new(hwnd: HWND, exe_path: PathBuf, icon_big: HICON, icon_small: HICON) -> Self {
		let settings_path = settings::settings_path();
		let loaded = match settings::load_from(&settings_path) {
			Ok(settings) => settings,
			Err(error) => {
				debug_log!("LoadSettings EXCEPTION: {error}");
				settings::AppSettings::default()
			}
		};
		let dpi = unsafe {
			let dpi = GetDpiForSystem();
			if dpi == 0 { 96 } else { dpi }
		};
		let loading_font = unsafe {
			let face = HSTRING::from("Yu Gothic UI");
			CreateFontW(
				-(scale(16, dpi)),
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
			)
		};

		debug_log!("Form1 constructed");
		debug_log!("Version: {}", version::VERSION);
		debug_log!(
			"Settings: shortcut={}, autoStart={}, path={}",
			loaded.shortcut_enabled,
			autostart::is_enabled(),
			settings_path.display()
		);

		Self {
			hwnd,
			exe_path,
			settings_path,
			settings: loaded,
			shortcut_enabled: false,
			hotkey_registered: false,
			user_wants_shortcut: loaded.shortcut_enabled,
			real_exit: false,
			ending_session: false,
			webview: None,
			webview_error: None,
			first_navigation_completed: false,
			tray: None,
			last_activate: None,
			loading_font,
			icon_big,
			icon_small,
			taskbar_created_message: 0,
		}
	}

	fn save_settings(&self) {
		match settings::save_to(&self.settings_path, &self.settings) {
			Ok(()) => debug_log!("SaveSettings: shortcut={}", self.settings.shortcut_enabled),
			Err(error) => debug_log!("SaveSettings EXCEPTION: {error}"),
		}
	}

	fn apply_caption_colors(&self) {
		let caption: u32 = 0x0032_6400; // #006432 (COLORREF: R | G<<8 | B<<16)
		let text: u32 = 0x00FF_FFFF;
		unsafe {
			let _ = DwmSetWindowAttribute(
				self.hwnd,
				DWMWA_CAPTION_COLOR,
				(&caption as *const u32).cast(),
				size_of::<u32>() as u32,
			);
			let _ = DwmSetWindowAttribute(
				self.hwnd,
				DWMWA_TEXT_COLOR,
				(&text as *const u32).cast(),
				size_of::<u32>() as u32,
			);
		}
	}

	fn enable_shortcut(&mut self) -> bool {
		self.user_wants_shortcut = true;
		if self.hotkey_registered {
			self.shortcut_enabled = true;
			return true;
		}
		match unsafe {
			RegisterHotKey(
				Some(self.hwnd),
				HOTKEY_ID,
				HOTKEY_MODIFIERS_VALUE,
				HOTKEY_VK,
			)
		} {
			Ok(()) => {
				self.hotkey_registered = true;
				self.shortcut_enabled = true;
				debug_log!("RegisterHotKey OK: Handle={:?}", self.hwnd);
				true
			}
			Err(error) => {
				self.shortcut_enabled = false;
				debug_log!("RegisterHotKey FAILED. Win32Error = {error}");
				false
			}
		}
	}

	fn disable_shortcut(&mut self) {
		self.user_wants_shortcut = false;
		if self.hotkey_registered {
			let _ = unsafe { UnregisterHotKey(Some(self.hwnd), HOTKEY_ID) };
			self.hotkey_registered = false;
		}
		self.shortcut_enabled = false;
		debug_log!("DisableShortcut called");
	}

	fn paint(&self) {
		let mut paint = PAINTSTRUCT::default();
		let hdc = unsafe { BeginPaint(self.hwnd, &mut paint) };
		let mut client = RECT::default();
		let _ = unsafe { GetClientRect(self.hwnd, &mut client) };
		let white = unsafe { GetStockObject(WHITE_BRUSH) };
		unsafe {
			FillRect(hdc, &client, HBRUSH(white.0));
		}

		let message = match self.webview_error.as_deref() {
			Some(error) => Some(error),
			None if !self.first_navigation_completed => Some("読み込み中..."),
			None => None,
		};
		if let Some(message) = message {
			let old_font = unsafe { SelectObject(hdc, HGDIOBJ(self.loading_font.0)) };
			unsafe {
				SetBkMode(hdc, TRANSPARENT);
				SetTextColor(
					hdc,
					COLORREF(if self.webview_error.is_some() {
						0x0020_2020
					} else {
						0x007F_7F7F
					}),
				);
			}
			let mut text: Vec<u16> = message.encode_utf16().collect();
			let mut rect = client;
			unsafe {
				DrawTextW(
					hdc,
					&mut text,
					&mut rect,
					DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
				);
			}
			if !old_font.0.is_null() {
				unsafe {
					SelectObject(hdc, old_font);
				}
			}
		}
		unsafe {
			let _ = EndPaint(self.hwnd, &paint);
		}
	}

	/// デバウンスと終了確認だけを状態側で行い、実際のウィンドウ操作は借用を
	/// 手放してから `activate_window` で行う。
	fn take_activation(&mut self) -> bool {
		if self.real_exit {
			return false;
		}
		let now = Instant::now();
		if self
			.last_activate
			.is_some_and(|last| now.duration_since(last) < Duration::from_millis(250))
		{
			debug_log!("ActivateFromHotkey debounced");
			return false;
		}
		self.last_activate = Some(now);
		true
	}

	fn prepare_simple_message(&mut self, command: protocol::WebCommand) -> MessageEffects {
		match command {
			protocol::WebCommand::EnableShortcut => {
				let ok = self.enable_shortcut();
				self.settings.shortcut_enabled = self.shortcut_enabled;
				self.save_settings();
				MessageEffects {
					apply_state: true,
					response: Some(if ok {
						"shortcut:true"
					} else {
						"shortcut:failed"
					}),
					balloon: if ok {
						None
					} else {
						Some((
							"ショートカット登録失敗",
							"Ctrl+Shift+H は他アプリと衝突しています。",
						))
					},
				}
			}
			protocol::WebCommand::DisableShortcut => {
				self.disable_shortcut();
				self.settings.shortcut_enabled = false;
				self.save_settings();
				MessageEffects {
					apply_state: true,
					response: Some("shortcut:false"),
					balloon: None,
				}
			}
			protocol::WebCommand::EnableAutoStart => {
				let ok = autostart::enable();
				MessageEffects {
					apply_state: true,
					response: Some(if ok {
						"autostart:true"
					} else {
						"autostart:failed"
					}),
					balloon: if ok {
						None
					} else {
						Some((
							"自動起動の設定失敗",
							"スタートアップへの登録に失敗しました。",
						))
					},
				}
			}
			protocol::WebCommand::DisableAutoStart => {
				let ok = autostart::disable();
				MessageEffects {
					apply_state: true,
					response: Some(if ok {
						"autostart:false"
					} else {
						"autostart:failed"
					}),
					balloon: None,
				}
			}
			protocol::WebCommand::QueryShortcutState => MessageEffects {
				apply_state: false,
				response: Some(if self.shortcut_enabled {
					"shortcut:true"
				} else {
					"shortcut:false"
				}),
				balloon: None,
			},
			protocol::WebCommand::ShowPopupVersion
			| protocol::WebCommand::ApplyUpdate(_)
			| protocol::WebCommand::Unknown => MessageEffects::default(),
		}
	}

	fn prepare_cleanup(&mut self) -> CleanupResources {
		if self.hotkey_registered {
			let _ = unsafe { UnregisterHotKey(Some(self.hwnd), HOTKEY_ID) };
			self.hotkey_registered = false;
		}
		self.shortcut_enabled = false;
		let font = std::mem::replace(&mut self.loading_font, HFONT(std::ptr::null_mut()));
		CleanupResources {
			tray: self.tray.take(),
			host: self.webview.take(),
			font,
		}
	}
}

#[derive(Default)]
struct MessageEffects {
	apply_state: bool,
	response: Option<&'static str>,
	balloon: Option<(&'static str, &'static str)>,
}

fn post_web_message(state: &Rc<RefCell<App>>, message: &str) {
	let webview = {
		let app = state.borrow();
		app.webview.as_ref().map(|host| host.webview.clone())
	};
	if let Some(webview) = webview {
		if let Err(error) = unsafe { webview.PostWebMessageAsString(&HSTRING::from(message)) } {
			debug_log!("PostWebMessageAsString failed: {error}");
		}
	}
}

pub(crate) fn apply_app_state(state: &Rc<RefCell<App>>) {
	let (webview, script, shortcut, auto_start) = {
		let app = state.borrow();
		let Some(host) = app.webview.as_ref() else {
			return;
		};
		let shortcut = app.shortcut_enabled;
		let auto_start = autostart::is_enabled();
		(
			host.webview.clone(),
			protocol::app_state_update_script(shortcut, auto_start),
			shortcut,
			auto_start,
		)
	};
	let handler = ExecuteScriptCompletedHandler::create(Box::new(|_result, _value| Ok(())));
	match unsafe { webview.ExecuteScript(&HSTRING::from(script), &handler) } {
		Ok(()) => debug_log!(
			"Applied state to page: shortcut={}, autoStart={}",
			if shortcut { "true" } else { "false" },
			if auto_start { "true" } else { "false" }
		),
		Err(error) => debug_log!("ApplyAppStateAsync EXCEPTION: {error}"),
	}
}

fn show_tray_balloon(state: &Rc<RefCell<App>>, title: &str, text: &str) {
	let target = {
		let app = state.borrow();
		app.tray.as_ref().map(|tray| tray.notify_target())
	};
	if let Some((hwnd, icon)) = target {
		tray::show_balloon_for(hwnd, icon, title, text, true);
	}
}

fn resize_webview(state: &Rc<RefCell<App>>, hwnd: HWND) {
	let controller = {
		let app = state.borrow();
		app.webview.as_ref().map(|host| host.controller.clone())
	};
	if let Some(controller) = controller {
		let mut client = RECT::default();
		if unsafe { GetClientRect(hwnd, &mut client) }.is_ok() {
			let _ = unsafe { controller.SetBounds(client) };
		}
	}
	unsafe {
		let _ = InvalidateRect(Some(hwnd), None, true);
	}
}

fn force_foreground_window(hwnd: HWND) {
	unsafe {
		let foreground = GetForegroundWindow();
		let foreground_thread = GetWindowThreadProcessId(foreground, None);
		let current_thread = GetCurrentThreadId();
		let attached = foreground_thread != 0
			&& foreground_thread != current_thread
			&& AttachThreadInput(current_thread, foreground_thread, true).as_bool();
		let _ = ShowWindow(hwnd, SW_SHOW);
		let _ = SetForegroundWindow(hwnd);
		if attached {
			let _ = AttachThreadInput(current_thread, foreground_thread, false);
		}
	}
}

fn activate_window(hwnd: HWND) {
	unsafe {
		if IsIconic(hwnd).as_bool() {
			let _ = ShowWindow(hwnd, SW_RESTORE);
		}
		if !IsWindowVisible(hwnd).as_bool() {
			let _ = ShowWindow(hwnd, SW_SHOW);
		}
		if GetForegroundWindow() != hwnd {
			force_foreground_window(hwnd);
		}
	}
}

/// WebView2 の WebMessageReceived から呼ばれるコマンド処理。
pub(crate) fn handle_page_message(state: &Rc<RefCell<App>>, message: &str) {
	let command = protocol::parse_web_command(message);
	match command {
		protocol::WebCommand::ShowPopupVersion => {
			debug_log!("showPopupVersion received (deferring)");
			let hwnd = state.borrow().hwnd;
			unsafe {
				let _ = PostMessageW(Some(hwnd), WM_APP_SHOW_VERSION, WPARAM(0), LPARAM(0));
			}
		}
		protocol::WebCommand::ApplyUpdate(new_exe) => {
			debug_log!("applyUpdate received: {new_exe}");
			let exe_path = {
				let app = state.borrow();
				if app.real_exit {
					return;
				}
				app.exe_path.clone()
			};
			match updater::request_apply_update(&new_exe, &exe_path) {
				Ok(_) => {
					let hwnd = {
						let mut app = state.borrow_mut();
						app.real_exit = true;
						app.hwnd
					};
					post_web_message(state, "update:ok");
					unsafe {
						let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
					}
				}
				Err(error) => {
					debug_log!("Update EXCEPTION: {error}");
					let hwnd = state.borrow().hwnd;
					post_web_message(state, "update:failed");
					unsafe {
						let _ = MessageBoxW(
							Some(hwnd),
							&HSTRING::from(format!("アップデートの適用に失敗しました:\n\n{error}")),
							&HSTRING::from("エラー"),
							MB_OK | MB_ICONERROR,
						);
					}
				}
			}
		}
		other => {
			let effects = {
				let mut app = state.borrow_mut();
				app.prepare_simple_message(other)
			};
			if effects.apply_state {
				apply_app_state(state);
			}
			if let Some((title, text)) = effects.balloon {
				show_tray_balloon(state, title, text);
			}
			if let Some(response) = effects.response {
				post_web_message(state, response);
			}
		}
	}
}

fn show_version_dialog(state: &Rc<RefCell<App>>, hwnd: HWND) {
	let (icon_big, icon_small, was_visible) = {
		let app = state.borrow();
		if app.real_exit {
			return;
		}
		(app.icon_big, app.icon_small, unsafe {
			IsWindowVisible(hwnd).as_bool()
		})
	};
	if !was_visible {
		unsafe {
			let _ = ShowWindow(hwnd, SW_SHOW);
		}
	}

	let weak = Rc::downgrade(state);
	let apply_update: version_dialog::ApplyUpdateFn = Box::new(move |new_exe| {
		let Some(rc) = weak.upgrade() else {
			return Err("メインウィンドウが既に破棄されています".to_string());
		};
		let exe_path = rc.borrow().exe_path.clone();
		updater::request_apply_update(&new_exe.to_string_lossy(), &exe_path)?;
		rc.borrow_mut().real_exit = true;
		Ok(())
	});

	let applied = version_dialog::show_version_dialog(hwnd, icon_big, icon_small, apply_update);
	let should_destroy = {
		let mut app = state.borrow_mut();
		if applied {
			app.real_exit = true;
		}
		app.real_exit
	};
	if should_destroy {
		debug_log!("ShowVersionPopup: _realExit=true -> closing Form1");
		unsafe {
			let _ = DestroyWindow(hwnd);
		}
	}
}

fn scale(value: i32, dpi: u32) -> i32 {
	(value * dpi as i32 + 48) / 96
}

unsafe extern "system" fn window_proc(
	hwnd: HWND,
	message: u32,
	wparam: WPARAM,
	lparam: LPARAM,
) -> LRESULT {
	let pointer =
		unsafe { GetWindowLongPtrW(hwnd, windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA) }
			as *const RefCell<App>;
	if pointer.is_null() {
		return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
	}
	let state = unsafe {
		Rc::increment_strong_count(pointer);
		Rc::from_raw(pointer)
	};

	let taskbar_created_message = state.borrow().taskbar_created_message;
	if message != 0 && message == taskbar_created_message {
		let target = state
			.borrow()
			.tray
			.as_ref()
			.map(|tray| tray.notify_target());
		if let Some((tray_hwnd, icon)) = target {
			let re_added = tray::readd_icon(tray_hwnd, icon);
			debug_log!("TaskbarCreated: tray re-added={re_added}");
		}
		return LRESULT(0);
	}

	match message {
		WM_SIZE => {
			resize_webview(&state, hwnd);
			LRESULT(0)
		}
		WM_PAINT => {
			state.borrow().paint();
			LRESULT(0)
		}
		WM_CLOSE => {
			let (destroy, hide) = {
				let mut app = state.borrow_mut();
				if app.real_exit || app.ending_session || app.tray.is_none() {
					app.real_exit = true;
					(true, false)
				} else {
					// × ボタンでは終了せずトレイへ常駐する。
					(false, true)
				}
			};
			if hide {
				unsafe {
					let _ = ShowWindow(hwnd, SW_HIDE);
				}
				debug_log!("Close requested -> hiding to tray");
			}
			if destroy {
				unsafe {
					let _ = DestroyWindow(hwnd);
				}
			}
			LRESULT(0)
		}
		WM_DESTROY => {
			let resources = {
				let mut app = state.borrow_mut();
				app.real_exit = true;
				app.prepare_cleanup()
			};
			drop(resources);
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
		WM_HOTKEY => {
			if wparam.0 == HOTKEY_ID as usize {
				debug_log!("WM_HOTKEY received");
				let activate = state.borrow_mut().take_activation();
				if activate {
					activate_window(hwnd);
				}
			}
			LRESULT(0)
		}
		WM_APP_SHOW_WINDOW => {
			let activate = state.borrow_mut().take_activation();
			if activate {
				activate_window(hwnd);
			}
			LRESULT(0)
		}
		tray::TRAY_CALLBACK_MESSAGE => {
			let event = tray::callback_event(lparam);
			if tray::is_open_event(event) {
				let activate = state.borrow_mut().take_activation();
				if activate {
					activate_window(hwnd);
				}
			} else if tray::is_context_event(event) {
				if let Some(command) = tray::show_context_menu(hwnd) {
					match command {
						tray::MENU_OPEN => {
							let activate = state.borrow_mut().take_activation();
							if activate {
								activate_window(hwnd);
							}
						}
						tray::MENU_EXIT => {
							debug_log!("Tray exit selected");
							state.borrow_mut().real_exit = true;
							unsafe {
								let _ = DestroyWindow(hwnd);
							}
						}
						_ => {}
					}
				}
			}
			LRESULT(0)
		}
		WM_APP_SHOW_VERSION => {
			show_version_dialog(&state, hwnd);
			LRESULT(0)
		}
		WM_QUERYENDSESSION => {
			state.borrow_mut().ending_session = true;
			LRESULT(1)
		}
		WM_ENDSESSION => {
			if wparam.0 != 0 {
				{
					let mut app = state.borrow_mut();
					app.ending_session = true;
					app.real_exit = true;
				}
				unsafe {
					let _ = DestroyWindow(hwnd);
				}
			} else {
				// 他のアプリがシャットダウンを中止した場合、常駐動作へ戻す。
				state.borrow_mut().ending_session = false;
			}
			LRESULT(0)
		}
		WM_KEYDOWN | WM_SYSKEYDOWN => {
			let virtual_key = wparam.0 as u32;
			let alt_down = (unsafe { GetKeyState(VK_MENU.0 as i32) } as u16 & 0x8000) != 0;
			let webview = {
				let app = state.borrow();
				app.webview.as_ref().map(|host| host.webview.clone())
			};
			let handled = webview.as_ref().is_some_and(|webview| {
				webview::handle_page_shortcut(webview, virtual_key, alt_down)
			});
			if handled {
				LRESULT(0)
			} else {
				unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
			}
		}
		_ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
	}
}

/// メインスレッドのメッセージループ。ウィンドウを閉じるまで戻らない。
fn run_ui(instance: &single_instance::SingleInstance, exe_path: PathBuf) -> Result<(), String> {
	let module = unsafe { GetModuleHandleW(None) }.map_err(|error| error.to_string())?;
	let hinstance = HINSTANCE(module.0);
	let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }.map_err(|error| error.to_string())?;
	let icon_size = unsafe { GetSystemMetrics(SM_CXICON).max(GetSystemMetrics(SM_CYICON)) };
	let small_size = unsafe { GetSystemMetrics(SM_CXSMICON).max(GetSystemMetrics(SM_CYSMICON)) };
	let icon_big = tray::load_app_icon(hinstance, icon_size);
	let icon_small = tray::load_app_icon(hinstance, small_size);

	let window_class = WNDCLASSEXW {
		cbSize: size_of::<WNDCLASSEXW>() as u32,
		style: CS_HREDRAW | CS_VREDRAW,
		lpfnWndProc: Some(window_proc),
		hInstance: hinstance,
		hIcon: icon_big,
		hCursor: cursor,
		hbrBackground: HBRUSH((COLOR_WINDOW.0 as usize + 1) as *mut c_void),
		lpszClassName: WINDOW_CLASS,
		hIconSm: icon_small,
		..Default::default()
	};
	let atom = unsafe { RegisterClassExW(&window_class) };
	if atom == 0 {
		return Err(format!(
			"ウィンドウクラスを登録できません: {}",
			windows::core::Error::from_thread()
		));
	}

	let dpi = unsafe {
		let dpi = GetDpiForSystem();
		if dpi == 0 { 96 } else { dpi }
	};
	let hwnd = unsafe {
		CreateWindowExW(
			windows::Win32::UI::WindowsAndMessaging::WINDOW_EX_STYLE(0),
			WINDOW_CLASS,
			&HSTRING::from(WINDOW_TITLE),
			windows::Win32::UI::WindowsAndMessaging::WS_OVERLAPPEDWINDOW
				| windows::Win32::UI::WindowsAndMessaging::WS_CLIPCHILDREN,
			CW_USEDEFAULT,
			CW_USEDEFAULT,
			scale(1200, dpi),
			scale(800, dpi),
			None,
			None,
			Some(hinstance),
			None,
		)
	}
	.map_err(|error| format!("メインウィンドウを作成できません: {error}"))?;

	let state = Rc::new(RefCell::new(App::new(hwnd, exe_path, icon_big, icon_small)));
	unsafe {
		SetWindowLongPtrW(
			hwnd,
			windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA,
			Rc::as_ptr(&state) as isize,
		);
	}
	let taskbar_created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
	state.borrow_mut().taskbar_created_message = taskbar_created;

	{
		let mut app = state.borrow_mut();
		app.apply_caption_colors();
		if app.user_wants_shortcut {
			app.enable_shortcut();
			debug_log!("Re-registered hotkey on startup");
		}
	}

	unsafe {
		let _ = ShowWindow(hwnd, SW_SHOW);
		let _ = windows::Win32::Graphics::Gdi::UpdateWindow(hwnd);
	}

	let tray_icon = tray::TrayIcon::new(hwnd, icon_small);
	let tray_installed = tray_icon.ensure_installed();
	state.borrow_mut().tray = Some(tray_icon);
	if !tray_installed {
		debug_log!(
			"SetupTrayIcon EXCEPTION: Shell_NotifyIconW(NIM_ADD) failed; will retry on TaskbarCreated"
		);
	}

	let listener_running = Arc::new(AtomicBool::new(true));
	let listener_join = start_show_listener(
		instance.show_event_raw(),
		hwnd.0 as isize,
		listener_running.clone(),
	);

	webview::initialize(
		&state,
		hwnd,
		settings::data_dir().to_string_lossy().into_owned(),
	);

	let mut message = MSG::default();
	let loop_result: Result<(), String> = loop {
		let result = unsafe { GetMessageW(&mut message, None, 0, 0) };
		if result.0 == -1 {
			let error = windows::core::Error::from_thread();
			break Err(format!("メッセージループでエラーが発生しました: {error}"));
		}
		if result.0 == 0 {
			break Ok(());
		}
		unsafe {
			let _ = TranslateMessage(&message);
			DispatchMessageW(&message);
		}
	};

	if loop_result.is_err()
		&& unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(hwnd)).as_bool() }
	{
		unsafe {
			let _ = DestroyWindow(hwnd);
		}
	}

	listener_running.store(false, Ordering::SeqCst);
	if let Some(join) = listener_join {
		let _ = join.join();
	}
	drop(state);
	loop_result
}

fn start_show_listener(
	show_event_raw: isize,
	hwnd_raw: isize,
	running: Arc<AtomicBool>,
) -> Option<JoinHandle<()>> {
	thread::Builder::new()
		.name("BackgroundListeners".to_string())
		.spawn(move || {
			debug_log!("BackgroundListeners started");
			while running.load(Ordering::SeqCst) {
				if single_instance::SingleInstance::wait_show_event_raw(show_event_raw, 500) {
					if !running.load(Ordering::SeqCst) {
						break;
					}
					debug_log!("ShowEvent signaled");
					let hwnd = HWND(hwnd_raw as *mut c_void);
					unsafe {
						let _ = PostMessageW(Some(hwnd), WM_APP_SHOW_WINDOW, WPARAM(0), LPARAM(0));
					}
				}
			}
			debug_log!("BackgroundListeners ended");
		})
		.map_err(|error| {
			debug_log!("BackgroundListeners spawn failed: {error}");
		})
		.ok()
}

/// アプリ全体の起動。単一インスタンス確認 → COM 初期化 → UI の順に行う。
pub fn run() -> Result<(), String> {
	let instance = match single_instance::try_acquire()? {
		Some(instance) => instance,
		None => return Ok(()),
	};
	crate::logging::init();
	let exe_path = std::env::current_exe()
		.map_err(|error| format!("実行ファイルのパスを取得できません: {error}"))?;
	debug_log!("=== App Start === pid={}", std::process::id());
	debug_log!("ProcessPath: {}", exe_path.display());
	autostart::refresh_path_if_needed();

	unsafe {
		CoInitializeEx(None, COINIT_APARTMENTTHREADED)
			.ok()
			.map_err(|error| format!("COM の初期化に失敗しました: {error}"))?;
	}
	let result = run_ui(&instance, exe_path);
	unsafe {
		CoUninitialize();
	}
	result
}
