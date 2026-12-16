using System;
using System.Runtime.InteropServices;
public static class LabNative
{
    [StructLayout(LayoutKind.Sequential)]
    struct LastInput
    {
        public uint size, time;
    }
    [DllImport("user32.dll")]
    static extern bool GetLastInputInfo(ref LastInput input);
    public static long IdleMs()
    {
        var input = new LastInput {size = (uint)Marshal.SizeOf<LastInput>()};
        return GetLastInputInfo(ref input) ? unchecked((uint)Environment.TickCount - input.time) : 0;
    }
    [StructLayout(LayoutKind.Sequential)]
    public struct Point
    {
        public int x, y;
    }
    [DllImport("user32.dll")]
    static extern bool GetCursorPos(out Point point);
    [DllImport("user32.dll")]
    static extern bool SetCursorPos(int x, int y);
    public static Point Pointer()
    {
        if (!GetCursorPos(out var point)) throw new Exception("Unavailable cursor");
        return point;
    }
    public static void RestoreTestPointer(Point before, int x, int y)
    {
        if (GetCursorPos(out var now) && now.x == x && now.y == y)
            SetCursorPos(before.x, before.y);
    }
    public static bool HasHeldKey()
    {
        foreach (int k in new int[] { 1, 2, 4, 16, 17, 18, 91, 92, 68 })
            if (GetAsyncKeyState(k) < 0) return true;
        return false;
    }

    [DllImport("user32.dll")]
    public static extern IntPtr FindWindowExW(IntPtr p, IntPtr after, [MarshalAs(UnmanagedType.LPWStr)] string cls,
                                              [MarshalAs(UnmanagedType.LPWStr)] string title);
    [DllImport("user32.dll")]
    public static extern IntPtr GetParent(IntPtr h);
    [DllImport("user32.dll")]
    public static extern bool IsWindow(IntPtr h);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    static extern int GetClassNameW(IntPtr h, [Out] System.Text.StringBuilder name, int n);
    static string ClassName(IntPtr h)
    {
        var s = new System.Text.StringBuilder(256);
        GetClassNameW(h, s, 256);
        return s.ToString();
    }
    public static string Describe(IntPtr h)
    {
        return h.ToInt64() + " " + ClassName(h) + " PID=" + Owner(h);
    }
    [DllImport("user32.dll")]
    public static extern bool IsWindowEnabled(IntPtr h);
    [DllImport("user32.dll")]
    public static extern IntPtr GetDlgItem(IntPtr h, int id);
    [DllImport("user32.dll")]
    static extern IntPtr SendMessageW(IntPtr h, int m, IntPtr w, IntPtr l);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    static extern IntPtr SendMessageW(IntPtr h, int m, IntPtr w, string l);
    [DllImport("user32.dll")]
    static extern int GetMenuItemCount(IntPtr h);
    [DllImport("user32.dll")]
    static extern uint GetMenuItemID(IntPtr h, int i);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    static extern int GetMenuStringW(IntPtr h, uint u, System.Text.StringBuilder buf, int n, uint flags);
    public static IntPtr OwnedWindow(string cls, int pid, long except = 0)
    {
        IntPtr w = IntPtr.Zero;
        for (int i = 0; i < 200; i++)
        {
            w = FindWindowExW(IntPtr.Zero, w, cls, null);
            if (w == IntPtr.Zero || (w.ToInt64() != except && Owner(w) == pid && IsWindowVisible(w)))
                return w;
        }
        return IntPtr.Zero;
    }
    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    static extern int GetWindowTextW(IntPtr h, System.Text.StringBuilder buf, int n);
    public static string Title(long h, int pid)
    {
        if (Owner((IntPtr)h) != pid)
            return "";
        var s = new System.Text.StringBuilder(128);
        GetWindowTextW((IntPtr)h, s, 128);
        return s.ToString();
    }
    public static bool Edit(long h, int pid, string text)
    {
        IntPtr edit = GetDlgItem((IntPtr)h, 103);
        return Owner(edit) == pid && SendMessageW(edit, 12, IntPtr.Zero, text) != IntPtr.Zero;
    }
    static IntPtr PickerInput(IntPtr parent, int pid)
    {
        var child = IntPtr.Zero;
        while ((child = FindWindowExW(parent, child, null, null)) != IntPtr.Zero)
        {
            if (Owner(child) != pid || !IsWindowVisible(child))
                continue;
            var edit = FindWindowExW(child, IntPtr.Zero, "Edit", null);
            if (edit != IntPtr.Zero && IsWindowVisible(edit) && Owner(edit) == pid && ClassName(child) == "ComboBox")
                return edit;
            var next = PickerInput(child, pid);
            if (next != IntPtr.Zero)
                return next;
        }
        return IntPtr.Zero;
    }
    public static bool Pick(long h, int pid, string path)
    {
        if (Owner((IntPtr)h) != pid)
            return false;
        var edit = FindWindowExW((IntPtr)h, IntPtr.Zero, "Edit", null);
        if (edit == IntPtr.Zero)
            edit = PickerInput((IntPtr)h, pid);
        return Owner(edit) == pid && IsWindowVisible(edit) && SendMessageW(edit, 12, IntPtr.Zero, path) != IntPtr.Zero;
    }
    [DllImport("user32.dll")]
    static extern uint GetMenuState(IntPtr h, uint i, uint flags);
    public static int Selection(long popup, int pid)
    {
        if (Owner((IntPtr)popup) != pid)
            return -1;
        var h = SendMessageW((IntPtr)popup, 0x1e1, IntPtr.Zero, IntPtr.Zero);
        int count = GetMenuItemCount(h);
        int active = -1;
        for (int i = 0; i < count; i++)
        {
            var buf = new System.Text.StringBuilder(256);
            if (GetMenuStringW(h, (uint)i, buf, 256, 0x400) > 0)
            {
                active++;
                if ((GetMenuState(h, (uint)i, 0x400) & 0x80) != 0)
                    return active;
            }
        }
        return -1;
    }
    public static string[] Choices(long popup, int pid)
    {
        if (Owner((IntPtr)popup) != pid)
            return Array.Empty<string>();
        var h = SendMessageW((IntPtr)popup, 0x1e1, IntPtr.Zero, IntPtr.Zero);
        int count = GetMenuItemCount(h);
        var items = new System.Collections.Generic.List<string>();
        for (int i = 0; i < count; i++)
        {
            var buf = new System.Text.StringBuilder(256);
            if (GetMenuStringW(h, (uint)i, buf, 256, 0x400) > 0)
                items.Add(buf.ToString());
        }
        return items.ToArray();
    }
    public static uint Owner(IntPtr h)
    {
        uint id;
        GetWindowThreadProcessId(h, out id);
        return id;
    }
    public static long Pack(int x, int y)
    {
        return ((long)y << 32) | (uint)x;
    }
    public static int Mouse(int x, int y)
    {
        return (y << 16) | (x & 65535);
    }

    [DllImport("user32.dll")]
    public static extern IntPtr SetThreadDpiAwarenessContext(IntPtr c);
    [DllImport("user32.dll")]
    static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll")]
    static extern bool PostMessageW(IntPtr h, int m, IntPtr w, IntPtr l);
    public static long ListValue(IntPtr h, int pid, int m, int w, int l)
    {
        if (Owner(h) != pid || ClassName(h) != "SysListView32" ||
            (m != 0x1004 && m != 0x100c && m != 0x1018 && m != 0x1032))
            throw new InvalidOperationException("Invalid list query");
        return SendMessageW(h, m, (IntPtr)w, (IntPtr)l).ToInt64();
    }
    public static bool SetLabel(IntPtr h, int pid, string label)
    {
        if (Owner(h) != pid || ClassName(h) != "Edit") return false;
        SendMessageW(h, 0xb1, IntPtr.Zero, (IntPtr)(-1)); // EM_SETSEL
        SendMessageW(h, 0xc2, (IntPtr)1, label); // EM_REPLACESEL marks the text modified
        return true;
    }
    // Queue the capture before comctl32 can post WM_MOUSELEAVE for a hidden window.
    public static bool CaptureHover(long list, int point, long hub, int process, int seq, int panel)
    {
        return Send(list, process, 0x200, 0, point) && Send(hub, process, 0x800d, seq, panel);
    }
    public static bool Send(long h, int process, int m, int w, int l = 0)
    {
        uint id;
        GetWindowThreadProcessId((IntPtr)h, out id);
        return id == process && PostMessageW((IntPtr)h, m, (IntPtr)w, (IntPtr)l);
    }
    [StructLayout(LayoutKind.Sequential)]
    public struct Rect
    {
        public int l, t, r, b;
    }
    [DllImport("user32.dll")]
    public static extern bool GetWindowRect(IntPtr h, out Rect r);
    [DllImport("user32.dll")]
    public static extern bool PrintWindow(IntPtr h, IntPtr d, uint flags);

    [DllImport("user32.dll")]
    public static extern IntPtr WindowFromPoint(long xy);
    [DllImport("user32.dll")]
    public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")]
    public static extern bool IsIconic(IntPtr h);
    [DllImport("user32.dll")]
    static extern bool ShowWindowAsync(IntPtr h, int mode);
    public static bool RestorePrevious(IntPtr previous, uint pid)
    {
        return Owner(previous) == pid && IsIconic(previous) &&
               Owner(GetForegroundWindow()) == ShellPid() && ShowWindowAsync(previous, 9);
    }

    [DllImport("user32.dll")]
    public static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")]
    public static extern short GetAsyncKeyState(int key);
    [DllImport("user32.dll")]
    public static extern uint RegisterWindowMessageW([MarshalAs(UnmanagedType.LPWStr)] string s);
    [DllImport("user32.dll")]
    public static extern void keybd_event(byte vk, byte scan, uint flags, UIntPtr extra);
    [DllImport("user32.dll")]
    public static extern IntPtr GetShellWindow();
    public static uint ShellPid()
    {
        uint id;
        GetWindowThreadProcessId(GetShellWindow(), out id);
        return id;
    }
    public static bool IsDesktopSurface(IntPtr window)
    {
        string type = ClassName(window);
        if (type == "Progman" || type == "WorkerW") return Owner(window) == ShellPid();
        if (type == "SysListView32") window = GetParent(window);
        if (ClassName(window) != "SHELLDLL_DefView" || Owner(window) != ShellPid()) return false;
        var parent = GetParent(window);
        return Owner(parent) == ShellPid() && (ClassName(parent) == "Progman" || ClassName(parent) == "WorkerW");
    }

    [DllImport("kernel32.dll")]
    public static extern bool QueryProcessCycleTime(IntPtr p, out ulong cycles);
    [DllImport("user32.dll")]
    public static extern uint GetGuiResources(IntPtr p, uint flags);

    public static ulong Cycles(IntPtr h)
    {
        ulong n;
        if (!QueryProcessCycleTime(h, out n))
            throw new Exception("No cycles");
        return n;
    }
    public static void WinD()
    {
        if (HasHeldKey()) throw new Exception("Key in use");
        keybd_event(91, 0x5b, 1, UIntPtr.Zero);
        keybd_event(68, 0x20, 0, UIntPtr.Zero);
        keybd_event(68, 0x20, 2, UIntPtr.Zero);
        keybd_event(91, 0x5b, 3, UIntPtr.Zero);
    }
}
