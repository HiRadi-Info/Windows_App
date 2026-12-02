using System;
using System.Diagnostics;
using System.IO;

namespace _1620kHz_Windows_App
{
    internal static class AppLog
    {
        private static readonly object Sync = new();
        private static readonly string LogPath =
            Path.Combine(Path.GetTempPath(), "1620khz_debug.log");

        public static readonly Stopwatch StartupClock = Stopwatch.StartNew();

        public static void Reset()
        {
            try { File.WriteAllText(LogPath, ""); } catch { }
        }

        public static void Write(string message)
        {
            try
            {
                lock (Sync)
                {
                    File.AppendAllText(LogPath,
                        $"[{DateTime.Now:HH:mm:ss.fff} +{StartupClock.ElapsedMilliseconds}ms] {message}\r\n");
                }
            }
            catch { }
        }
    }
}
