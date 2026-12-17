//! WebView2 の初期化、イベント購読、ページへの状態注入。

use std::{
	cell::RefCell,
	rc::{Rc, Weak},
};

use webview2_com::{
	AddScriptToExecuteOnDocumentCreatedCompletedHandler,
	CreateCoreWebView2ControllerCompletedHandler, CreateCoreWebView2EnvironmentCompletedHandler,
	DocumentTitleChangedEventHandler, Microsoft::Web::WebView2::Win32::*,
	NavigationCompletedEventHandler, WebMessageReceivedEventHandler, take_pwstr,
};
use windows::{
	Win32::{
		Foundation::HWND,
		Graphics::Gdi::InvalidateRect,
		UI::{
			Input::KeyboardAndMouse::{GetKeyState, VK_F5, VK_LEFT, VK_MENU, VK_RIGHT},
			WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW, SetWindowTextW},
		},
	},
	core::{BOOL, HSTRING, Interface, PCWSTR, PWSTR},
};

use crate::{
	debug_log,
	protocol::{self, PAGE_URL},
	version::VERSION,
	window::App,
};

/// 初期化に成功した WebView2 のコントローラーと本体。
pub struct WebViewHost {
	pub controller: ICoreWebView2Controller,
	pub webview: ICoreWebView2,
}

impl WebViewHost {
	/// ウィンドウ破棄時などに WebView2 を安全に停止する。
	pub fn close(&self) {
		unsafe {
			let _ = self.webview.Stop();
			let _ = self.controller.SetIsVisible(false);
			let _ = self.controller.Close();
		}
	}
}

/// メインウィンドウの準備ができてから WebView2 環境の作成を開始する。
/// 完了通知は非同期でウィンドウのメッセージループに届く。
pub fn initialize(state: &Rc<RefCell<App>>, hwnd: HWND, user_data_folder: String) {
	debug_log!("WebView2 environment creation started");
	let weak = Rc::downgrade(state);
	let weak_for_env = weak.clone();

	let environment_handler = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(
		move |result, environment| {
			if let Err(error) = result {
				fail_initialization(&weak_for_env, hwnd, error.to_string());
				return Ok(());
			}
			let Some(environment) = environment else {
				fail_initialization(&weak_for_env, hwnd, "WebView2 環境が null です".to_string());
				return Ok(());
			};

			let weak_for_controller = weak_for_env.clone();
			let controller_handler = CreateCoreWebView2ControllerCompletedHandler::create(
				Box::new(move |result, controller| {
					if let Err(error) = result {
						fail_initialization(&weak_for_controller, hwnd, error.to_string());
						return Ok(());
					}
					let Some(controller) = controller else {
						fail_initialization(
							&weak_for_controller,
							hwnd,
							"WebView2 コントローラーが null です".to_string(),
						);
						return Ok(());
					};
					setup_controller(&weak_for_controller, hwnd, controller);
					Ok(())
				}),
			);

			if let Err(error) =
				unsafe { environment.CreateCoreWebView2Controller(hwnd, &controller_handler) }
			{
				fail_initialization(
					&weak_for_env,
					hwnd,
					format!("WebView2 コントローラーを作成できません: {error}"),
				);
			}
			Ok(())
		},
	));

	let options: Option<&ICoreWebView2EnvironmentOptions> = None;
	let user_data = HSTRING::from(user_data_folder);
	let result = unsafe {
		CreateCoreWebView2EnvironmentWithOptions(
			PCWSTR::null(),
			&user_data,
			options,
			&environment_handler,
		)
	};
	if let Err(error) = result {
		fail_initialization(
			&weak,
			hwnd,
			format!("WebView2 環境を作成できません: {error}"),
		);
	}
}

fn setup_controller(state: &Weak<RefCell<App>>, hwnd: HWND, controller: ICoreWebView2Controller) {
	let core = match unsafe { controller.CoreWebView2() } {
		Ok(core) => core,
		Err(error) => {
			fail_initialization(state, hwnd, error.to_string());
			return;
		}
	};

	let mut client = windows::Win32::Foundation::RECT::default();
	if let Err(error) =
		unsafe { windows::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd, &mut client) }
	{
		fail_initialization(state, hwnd, error.to_string());
		return;
	}
	if let Err(error) = unsafe { controller.SetBounds(client) } {
		fail_initialization(
			state,
			hwnd,
			format!("WebView2 のサイズを設定できません: {error}"),
		);
		return;
	}
	// 初回のページ読み込み完了までは「読み込み中...」を親ウィンドウ側で描画する。
	if let Err(error) = unsafe { controller.SetIsVisible(false) } {
		fail_initialization(state, hwnd, error.to_string());
		return;
	}

	let (shortcut_enabled, auto_start) = {
		let Some(rc) = state.upgrade() else {
			return;
		};
		let app = rc.borrow();
		(app.shortcut_enabled, crate::autostart::is_enabled())
	};

	{
		let Some(rc) = state.upgrade() else {
			return;
		};
		let mut app = rc.borrow_mut();
		app.webview = Some(WebViewHost {
			controller: controller.clone(),
			webview: core.clone(),
		});
		app.webview_error = None;
	}

	if let Err(error) = register_events(state, &controller, &core) {
		fail_initialization(
			state,
			hwnd,
			format!("WebView2 イベントの登録に失敗しました: {error}"),
		);
		return;
	}

	let settings = match unsafe { core.Settings() } {
		Ok(settings) => settings,
		Err(error) => {
			fail_initialization(state, hwnd, error.to_string());
			return;
		}
	};
	if let Ok(settings2) = settings.cast::<ICoreWebView2Settings2>() {
		let result: windows::core::Result<()> = (|| unsafe {
			let mut current = PWSTR::null();
			settings2.UserAgent(&mut current)?;
			let base = take_pwstr(current);
			settings2.SetUserAgent(&HSTRING::from(format!("{base} HighwayRadioApp/{VERSION}")))?;
			Ok(())
		})();
		if let Err(error) = result {
			debug_log!("SetUserAgent failed: {error}");
		}
	} else {
		debug_log!("ICoreWebView2Settings2 を取得できませんでした");
	}

	debug_log!("WebView2 initialized");

	let init_script = protocol::app_info_init_script(shortcut_enabled, auto_start);
	let weak_for_add = state.clone();
	let webview_for_navigation = core.clone();
	let add_handler = AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(
		move |result, _id| {
			if let Err(error) = result {
				fail_initialization(
					&weak_for_add,
					hwnd,
					format!("初期化スクリプトを登録できません: {error}"),
				);
				return Ok(());
			}
			if let Err(error) = unsafe { webview_for_navigation.Navigate(&HSTRING::from(PAGE_URL)) }
			{
				fail_initialization(&weak_for_add, hwnd, format!("ページを開けません: {error}"));
			}
			Ok(())
		},
	));
	if let Err(error) = unsafe {
		core.AddScriptToExecuteOnDocumentCreated(&HSTRING::from(init_script), &add_handler)
	} {
		fail_initialization(
			state,
			hwnd,
			format!("初期化スクリプトを登録できません: {error}"),
		);
	}
}

fn register_events(
	state: &Weak<RefCell<App>>,
	controller: &ICoreWebView2Controller,
	webview: &ICoreWebView2,
) -> windows::core::Result<()> {
	let weak_for_title = state.clone();
	let title_handler = DocumentTitleChangedEventHandler::create(Box::new(move |sender, _args| {
		if let Some(sender) = sender {
			let mut pointer = PWSTR::null();
			if unsafe { sender.DocumentTitle(&mut pointer) }.is_ok() {
				let title = take_pwstr(pointer);
				if !title.is_empty() {
					if let Some(rc) = weak_for_title.upgrade() {
						let hwnd = {
							let app = rc.borrow();
							app.webview.is_some().then_some(app.hwnd)
						};
						if let Some(hwnd) = hwnd {
							let _ = unsafe { SetWindowTextW(hwnd, &HSTRING::from(title)) };
						}
					}
				}
			}
		}
		Ok(())
	}));
	let mut token = 0i64;
	unsafe { webview.add_DocumentTitleChanged(&title_handler, &mut token)? };

	let weak_for_navigation = state.clone();
	let navigation_handler =
		NavigationCompletedEventHandler::create(Box::new(move |sender, args| {
			let source = match sender.as_ref() {
				Some(webview) => webview_source(webview).unwrap_or_else(|| "(null)".to_string()),
				None => "(null)".to_string(),
			};
			debug_log!("NavigationCompleted: {source}");

			if let Some(args) = args.as_ref() {
				let mut success = BOOL(0);
				let is_success =
					unsafe { args.IsSuccess(&mut success).is_ok() && success.as_bool() };
				if !is_success {
					let mut status = COREWEBVIEW2_WEB_ERROR_STATUS(0);
					let _ = unsafe { args.WebErrorStatus(&mut status) };
					debug_log!("Navigation failed: status={}", status.0);
				}
			}

			if let Some(rc) = weak_for_navigation.upgrade() {
				let (controller, hwnd) = {
					let mut app = rc.borrow_mut();
					if !app.first_navigation_completed && app.webview.is_some() {
						app.first_navigation_completed = true;
						(
							app.webview.as_ref().map(|host| host.controller.clone()),
							Some(app.hwnd),
						)
					} else {
						(None, None)
					}
				};
				if let Some(controller) = controller {
					if let Err(error) = unsafe { controller.SetIsVisible(true) } {
						debug_log!("SetIsVisible(true) failed: {error}");
					}
					let _ = unsafe {
						controller.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC)
					};
				}
				if let Some(hwnd) = hwnd {
					unsafe {
						let _ = InvalidateRect(Some(hwnd), None, true);
					}
				}
				crate::window::apply_app_state(&rc);
			}
			Ok(())
		}));
	let mut token = 0i64;
	unsafe { webview.add_NavigationCompleted(&navigation_handler, &mut token)? };

	let weak_for_message = state.clone();
	let message_handler = WebMessageReceivedEventHandler::create(Box::new(move |_sender, args| {
		let Some(args) = args else {
			return Ok(());
		};

		let mut source_pointer = PWSTR::null();
		if unsafe { args.Source(&mut source_pointer) }.is_err() {
			return Ok(());
		}
		let source = take_pwstr(source_pointer);
		let mut message_pointer = PWSTR::null();
		if unsafe { args.TryGetWebMessageAsString(&mut message_pointer) }.is_err() {
			debug_log!("MSG non-string, ignored");
			return Ok(());
		}
		let message = take_pwstr(message_pointer);

		if let Some(rc) = weak_for_message.upgrade() {
			if rc.borrow().real_exit {
				return Ok(());
			}
			debug_log!("MSG SOURCE: {source}");
			if !protocol::is_trusted_message_source(&source) {
				return Ok(());
			}
			debug_log!("MSG FROM WEB: {message}");
			crate::window::handle_page_message(&rc, &message);
		}
		Ok(())
	}));
	let mut token = 0i64;
	unsafe { webview.add_WebMessageReceived(&message_handler, &mut token)? };

	let weak_for_accelerator = state.clone();
	let accelerator_handler =
		webview2_com::AcceleratorKeyPressedEventHandler::create(Box::new(move |_sender, args| {
			let Some(args) = args else {
				return Ok(());
			};
			let mut kind = COREWEBVIEW2_KEY_EVENT_KIND(0);
			if unsafe { args.KeyEventKind(&mut kind) }.is_err()
				|| (kind != COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN
					&& kind != COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN)
			{
				return Ok(());
			}
			let mut virtual_key = 0u32;
			if unsafe { args.VirtualKey(&mut virtual_key) }.is_err() {
				return Ok(());
			}
			let alt_down = unsafe { GetKeyState(VK_MENU.0 as i32) } < 0;
			let webview = weak_for_accelerator.upgrade().and_then(|rc| {
				let app = rc.borrow();
				app.webview.as_ref().map(|host| host.webview.clone())
			});
			let handled = webview
				.as_ref()
				.is_some_and(|webview| handle_page_shortcut(webview, virtual_key, alt_down));
			if handled {
				let _ = unsafe { args.SetHandled(true) };
			}
			Ok(())
		}));
	let mut token = 0i64;
	unsafe { controller.add_AcceleratorKeyPressed(&accelerator_handler, &mut token)? };
	Ok(())
}

/// Alt+← / Alt+→ / F5 を WebView2 の履歴操作へ反映する。
pub fn handle_page_shortcut(webview: &ICoreWebView2, virtual_key: u32, alt_down: bool) -> bool {
	if !is_shortcut_key(virtual_key, alt_down) {
		return false;
	}
	unsafe {
		if virtual_key == VK_F5.0 as u32 {
			let _ = webview.Reload();
			true
		} else if virtual_key == VK_LEFT.0 as u32 {
			let mut can_go_back = BOOL(0);
			let _ = webview.CanGoBack(&mut can_go_back);
			if can_go_back.as_bool() {
				let _ = webview.GoBack();
			}
			true
		} else if virtual_key == VK_RIGHT.0 as u32 {
			let mut can_go_forward = BOOL(0);
			let _ = webview.CanGoForward(&mut can_go_forward);
			if can_go_forward.as_bool() {
				let _ = webview.GoForward();
			}
			true
		} else {
			false
		}
	}
}

fn webview_source(webview: &ICoreWebView2) -> Option<String> {
	let mut pointer = PWSTR::null();
	unsafe { webview.Source(&mut pointer) }.ok()?;
	Some(take_pwstr(pointer))
}

fn fail_initialization(state: &Weak<RefCell<App>>, hwnd: HWND, error: String) {
	debug_log!("WebView2 init FAILED: {error}");
	let host = if let Some(rc) = state.upgrade() {
		let mut app = rc.borrow_mut();
		app.webview_error = Some("WebView2 の初期化に失敗しました".to_string());
		app.first_navigation_completed = true;
		let main_hwnd = app.hwnd;
		let host = app.webview.take();
		drop(app);
		unsafe {
			let _ = InvalidateRect(Some(main_hwnd), None, true);
		}
		host
	} else {
		None
	};
	if let Some(host) = host {
		host.close();
	}

	let text = format!(
		"WebView2 の初期化に失敗しました。\nMicrosoft Edge WebView2 Runtime がインストールされているか確認してください。\n\n{error}"
	);
	unsafe {
		let _ = MessageBoxW(
			Some(hwnd),
			&HSTRING::from(text),
			&HSTRING::from("起動エラー"),
			MB_OK | MB_ICONERROR,
		);
	}
}

/// ページ内のキーボードイベントから、Alt+← / Alt+→ / F5 を処理する。
pub fn is_shortcut_key(vk: u32, alt_down: bool) -> bool {
	vk == VK_F5.0 as u32 || (alt_down && (vk == VK_LEFT.0 as u32 || vk == VK_RIGHT.0 as u32))
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn page_shortcut_keys_require_alt_for_back_and_forward() {
		assert!(is_shortcut_key(VK_F5.0 as u32, false));
		assert!(is_shortcut_key(VK_LEFT.0 as u32, true));
		assert!(is_shortcut_key(VK_RIGHT.0 as u32, true));
		assert!(!is_shortcut_key(VK_LEFT.0 as u32, false));
		assert!(!is_shortcut_key(VK_RIGHT.0 as u32, false));
		assert!(!is_shortcut_key(0x48, true));
	}
}
