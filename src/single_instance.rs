//! 名前付きミューテックスとイベントによる単一インスタンス制御。
//! C# 版と同じカーネルオブジェクト名を使うため、旧版との同時起動でも二重起動を防ぐ。

use windows::{
	Win32::{
		Foundation::{CloseHandle, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT},
		System::Threading::{
			CreateEventW, CreateMutexW, ReleaseMutex, SetEvent, WaitForSingleObject,
		},
		UI::WindowsAndMessaging::AllowSetForegroundWindow,
	},
	core::w,
};

const MUTEX_NAME: windows::core::PCWSTR = w!(r"Local\1620kHz_Windows_App_Mutex");
const SHOW_EVENT_NAME: windows::core::PCWSTR = w!(r"Local\1620kHz_Windows_App_ShowEvent");

pub struct SingleInstance {
	mutex: HANDLE,
	show_event: HANDLE,
}

// HANDLE はスレッド間で安全に待機・シグナルできるカーネルハンドル。
unsafe impl Send for SingleInstance {}
unsafe impl Sync for SingleInstance {}

/// 最初のインスタンスなら `Some` を返す。既存インスタンスがあれば表示を通知して `None`。
pub fn try_acquire() -> Result<Option<SingleInstance>, String> {
	// 先にイベントを作っておき、起動処理中の既存インスタンスが通知を取りこぼさないようにする。
	let show_event = unsafe { CreateEventW(None, false, false, SHOW_EVENT_NAME) }
		.map_err(|error| format!("表示イベントを作成できません: {error}"))?;
	let mutex = match unsafe { CreateMutexW(None, false, MUTEX_NAME) } {
		Ok(handle) => handle,
		Err(error) => {
			unsafe {
				let _ = CloseHandle(show_event);
			}
			return Err(format!("ミューテックスを作成できません: {error}"));
		}
	};

	let wait_result = unsafe { WaitForSingleObject(mutex, 0) };
	if wait_result == WAIT_OBJECT_0 || wait_result == WAIT_ABANDONED {
		return Ok(Some(SingleInstance { mutex, show_event }));
	}

	// 既存インスタンスへウィンドウ表示を依頼して即座に終了する。
	if wait_result == WAIT_TIMEOUT {
		unsafe {
			// ASFW_ANY = -1 (u32::MAX)。新プロセスの前面権限を既存インスタンスへ渡す。
			let _ = AllowSetForegroundWindow(u32::MAX);
			let _ = SetEvent(show_event);
			let _ = CloseHandle(mutex);
			let _ = CloseHandle(show_event);
		}
		return Ok(None);
	}

	let message = format!(
		"ミューテックスの待機に失敗しました: WAIT_EVENT={}",
		wait_result.0
	);
	unsafe {
		let _ = CloseHandle(mutex);
		let _ = CloseHandle(show_event);
	}
	Err(message)
}

impl SingleInstance {
	/// バックグラウンドスレッドで待機するための生ハンドル値。
	pub fn show_event_raw(&self) -> isize {
		self.show_event.0 as isize
	}

	/// 待機スレッド用。500ms ごとに呼び出し側の終了フラグを確認できる。
	pub fn wait_show_event_raw(raw: isize, timeout_ms: u32) -> bool {
		let handle = HANDLE(raw as *mut std::ffi::c_void);
		let result = unsafe { WaitForSingleObject(handle, timeout_ms) };
		result == WAIT_OBJECT_0 || result == WAIT_ABANDONED
	}
}

impl Drop for SingleInstance {
	fn drop(&mut self) {
		unsafe {
			let _ = ReleaseMutex(self.mutex);
			let _ = CloseHandle(self.mutex);
			let _ = CloseHandle(self.show_event);
		}
	}
}
