using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Drawing;
using System.Linq;
using System.Runtime.InteropServices;
using System.Threading;
using System.Windows.Forms;

// Companion for the Microsoft Store Yandex Music desktop player.
// The player and its media session stay alive; only its own window is hidden.
internal sealed class RadioTray : ApplicationContext
{
    private readonly NotifyIcon tray;
    private readonly System.Windows.Forms.Timer timer;
    private readonly HashSet<IntPtr> hidden = new HashSet<IntPtr>();
    private readonly HashSet<IntPtr> removedTabs = new HashSet<IntPtr>();
    private readonly int watchedGame;
    private readonly ITaskbarList taskbar;

    [STAThread]
    private static void Main(string[] args)
    {
        int gamePid = 0;
        if (args.Length != 0) int.TryParse(args[0], out gamePid);
        bool created;
        using (var instance = new Mutex(true, @"Local\YandexRadioTray", out created))
        {
            if (!created) return;
            Application.EnableVisualStyles();
            Application.Run(new RadioTray(gamePid));
        }
    }

    private RadioTray(int gamePid)
    {
        watchedGame = gamePid;
        try
        {
            taskbar = (ITaskbarList)new TaskbarList();
            taskbar.HrInit();
        }
        catch (COMException) { taskbar = null; }
        var menu = new ContextMenuStrip();
        menu.Items.Add("Show Yandex Music", null, (s, e) => ShowPlayer());
        menu.Items.Add("Hide Yandex Music", null, (s, e) => HidePlayer());
        menu.Items.Add(new ToolStripSeparator());
        menu.Items.Add("Exit and restore window", null, (s, e) => ExitThread());
        tray = new NotifyIcon
        {
            Icon = SystemIcons.Application,
            Text = "Yandex Music Radio — show or hide player",
            ContextMenuStrip = menu,
            Visible = true
        };
        tray.DoubleClick += (s, e) => { if (hidden.Any(IsWindow)) ShowPlayer(); else HidePlayer(); };
        timer = new System.Windows.Forms.Timer { Interval = 1000 };
        timer.Tick += (s, e) =>
        {
            hidden.RemoveWhere(hwnd => !IsWindow(hwnd));
            removedTabs.RemoveWhere(hwnd => !IsWindow(hwnd));
            if (watchedGame != 0 && !GameIsRunning()) ExitThread();
        };
        timer.Start();
        HidePlayer();
    }

    private bool GameIsRunning()
    {
        try
        {
            using (var game = Process.GetProcessById(watchedGame))
                return !game.HasExited && game.ProcessName.StartsWith("vodka", StringComparison.OrdinalIgnoreCase);
        }
        catch (ArgumentException) { return false; }
        catch (InvalidOperationException) { return false; }
    }

    private static HashSet<uint> PlayerPids()
    {
        var result = new HashSet<uint>();
        foreach (Process player in Process.GetProcessesByName("Y.Music"))
        {
            using (player) result.Add((uint)player.Id);
        }
        return result;
    }

    private static bool IsPlayerWindow(IntPtr hwnd, HashSet<uint> pids)
    {
        uint pid;
        GetWindowThreadProcessId(hwnd, out pid);
        if (pids.Contains(pid)) return true;
        // Store apps can be hosted inside ApplicationFrameHost rather than
        // owning the visible top-level window themselves.
        var className = new System.Text.StringBuilder(128);
        GetClassName(hwnd, className, className.Capacity);
        if (className.ToString() != "ApplicationFrameWindow") return false;
        bool found = false;
        EnumChildWindows(hwnd, (child, data) =>
        {
            uint owner;
            GetWindowThreadProcessId(child, out owner);
            if (!pids.Contains(owner)) return true;
            found = true;
            return false;
        }, IntPtr.Zero);
        return found;
    }

    private void HidePlayer()
    {
        var pids = PlayerPids();
        if (pids.Count == 0) return;
        EnumWindows((hwnd, data) =>
        {
            if (IsWindowVisible(hwnd) && IsPlayerWindow(hwnd, pids))
            {
                hidden.Add(hwnd);
                ShowWindowAsync(hwnd, 0); // SW_HIDE
                if (taskbar != null)
                {
                    try { taskbar.DeleteTab(hwnd); removedTabs.Add(hwnd); }
                    catch (COMException) { }
                }
            }
            return true;
        }, IntPtr.Zero);
    }

    private void ShowPlayer()
    {
        var pids = PlayerPids();
        foreach (var hwnd in hidden.ToArray())
            if (IsWindow(hwnd) && IsPlayerWindow(hwnd, pids))
            {
                ShowWindowAsync(hwnd, 9); // SW_RESTORE
                if (taskbar != null && removedTabs.Contains(hwnd))
                {
                    try { taskbar.AddTab(hwnd); }
                    catch (COMException) { }
                }
            }
        hidden.Clear();
        removedTabs.Clear();
    }

    protected override void ExitThreadCore()
    {
        timer.Stop();
        ShowPlayer();
        tray.Visible = false;
        tray.Dispose();
        timer.Dispose();
        base.ExitThreadCore();
    }

    private delegate bool EnumProc(IntPtr hwnd, IntPtr data);
    [ComImport, Guid("56FDF344-FD6D-11D0-958A-006097C9A090")]
    private class TaskbarList { }
    [ComImport, Guid("56FDF342-FD6D-11D0-958A-006097C9A090"),
        InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface ITaskbarList
    {
        void HrInit();
        void AddTab(IntPtr hwnd);
        void DeleteTab(IntPtr hwnd);
        void ActivateTab(IntPtr hwnd);
        void SetActiveAlt(IntPtr hwnd);
    }
    [DllImport("user32.dll")] private static extern bool EnumWindows(EnumProc callback, IntPtr data);
    [DllImport("user32.dll")] private static extern bool EnumChildWindows(IntPtr parent, EnumProc callback, IntPtr data);
    [DllImport("user32.dll")] private static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] private static extern int GetClassName(IntPtr hwnd, System.Text.StringBuilder name, int count);
    [DllImport("user32.dll")] private static extern bool IsWindow(IntPtr hwnd);
    [DllImport("user32.dll")] private static extern bool IsWindowVisible(IntPtr hwnd);
    [DllImport("user32.dll")] private static extern bool ShowWindowAsync(IntPtr hwnd, int show);
}
