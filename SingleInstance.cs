using System;
using System.Runtime.InteropServices;
using System.Threading;

namespace _1620kHz_Windows_App
{
    /// <summary>
    /// 単一インスタンスを維持し、タスクバー／デスクトップから二重起動されたときは
    /// 既存インスタンスへ「表示」を通知して即座に終了するためのクラス。
    /// </summary>
    internal sealed class SingleInstance : IDisposable
    {
        // 既存バージョンと互換性を保つため、名前は変更しない。
        private const string MutexName = @"Local\1620kHz_Windows_App_Mutex";
        private const string ShowEventName = @"Local\1620kHz_Windows_App_ShowEvent";

        private readonly Mutex _mutex;
        private readonly EventWaitHandle _showEvent;
        private bool _disposed;

        /// <summary>既存インスタンスを前面に出すための AutoReset イベント。</summary>
        public EventWaitHandle ShowEvent => _showEvent;

        private SingleInstance(Mutex mutex, EventWaitHandle showEvent)
        {
            _mutex = mutex;
            _showEvent = showEvent;
        }

        /// <summary>
        /// 最初のインスタンスなら所有権を取得して返す。
        /// 既に起動中のインスタンスがあれば、そのインスタンスへ表示を通知して null を返す。
        /// 待機は一切行わないため、二重起動はすぐに終了する。
        /// </summary>
        public static SingleInstance? TryAcquire()
        {
            // 先にイベントを作成しておく。最初のインスタンスが起動処理中でも、
            // 後から起動したインスタンスの通知を取りこぼさない。
            var showEvent = new EventWaitHandle(
                false, EventResetMode.AutoReset, ShowEventName);

            Mutex mutex;
            try
            {
                mutex = new Mutex(false, MutexName);
            }
            catch
            {
                showEvent.Dispose();
                throw;
            }

            bool acquired;
            try
            {
                // 待たずに判定する。旧実装の 100ms × 30 回（最大 3 秒）の
                // リトライが、タスクバー／デスクトップからの起動が遅い原因だった。
                acquired = mutex.WaitOne(0, false);
            }
            catch (AbandonedMutexException)
            {
                // 前回プロセスが異常終了してミューテックスを残した場合は、
                // このプロセスが新しい所有者になる。
                acquired = true;
            }
            catch
            {
                mutex.Dispose();
                showEvent.Dispose();
                throw;
            }

            if (!acquired)
            {
                // 起動中のインスタンスへ表示を依頼する。
                try { AllowSetForegroundWindow(-1); } catch { }
                try { showEvent.Set(); } catch { }

                mutex.Dispose();
                showEvent.Dispose();
                return null;
            }

            return new SingleInstance(mutex, showEvent);
        }

        public void Dispose()
        {
            if (_disposed)
                return;

            _disposed = true;

            try { _mutex.ReleaseMutex(); } catch { }
            _mutex.Dispose();
            _showEvent.Dispose();
        }

        // 新しく起動したプロセス（多くの場合フォアグラウンド権限を持つ）から、
        // 既存インスタンスが前面に出られるようにする。
        [DllImport("user32.dll")]
        private static extern bool AllowSetForegroundWindow(int dwProcessId);
    }
}
