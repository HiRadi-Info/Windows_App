using System;
using System.IO;
using System.Runtime.CompilerServices;
using System.Threading.Tasks;
using System.Windows.Forms;
using Microsoft.Web.WebView2.Core;

namespace _1620kHz_Windows_App
{
    internal static class Program
    {
        [STAThread]
        static void Main()
        {
            // 二重起動の判定は WinForms / WebView2 を読み込む前に済ませる。
            // 既存インスタンスがある場合は、ここで表示を通知して即終了する。
            using var instance = SingleInstance.TryAcquire();

            if (instance == null)
                return;

            Start(instance);
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        private static void Start(SingleInstance instance)
        {
            AppLog.Reset();
            AppLog.Write($"=== App Start === pid={Environment.ProcessId}");
            AppLog.Write("ProcessPath: " + (Environment.ProcessPath ?? "(null)"));

            // フォームの生成と並行して WebView2 のブラウザプロセスを起動する。
            // Load イベント側でこのタスクを await するため、起動時間を短縮できる。
            // （WinForms の初期化より先に開始して、少しでも重なりを増やす）
            Task<CoreWebView2Environment>? environmentTask = null;

            try
            {
                var userDataFolder = Path.Combine(
                    Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
                    "1620kHz_Windows_App");

                environmentTask = CoreWebView2Environment.CreateAsync(
                    null, userDataFolder);

                AppLog.Write("WebView2 environment creation started");
            }
            catch (Exception ex)
            {
                AppLog.Write("WebView2 environment creation failed to start: " + ex);
            }

            ApplicationConfiguration.Initialize();

            RunMainForm(instance, environmentTask);
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        private static void RunMainForm(
            SingleInstance instance,
            Task<CoreWebView2Environment>? environmentTask)
        {
            Application.Run(new Form1(instance, environmentTask));
        }
    }
}
