param([switch]$ExpectAbsent)
$ErrorActionPreference = 'Stop'

# Query a local desktop view. No visible window, TrackPopupMenu or InvokeCommand.
if (-not ('DesktopMenuProbe' -as [type])) {
    Add-Type -TypeDefinition @"
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;

public static class DesktopMenuProbe {
    [ComImport, Guid("000214E6-0000-0000-C000-000000000046"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IShellFolder {
        void ParseDisplayName(); void EnumObjects(); void BindToObject();
        void BindToStorage(); void CompareIDs();
        void CreateViewObject(IntPtr owner, ref Guid iid, out IShellView view);
    }

    [ComImport, Guid("000214E3-0000-0000-C000-000000000046"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IShellView {
        void GetWindow(); void ContextSensitiveHelp(); void TranslateAccelerator();
        void EnableModeless(); void UIActivate(); void Refresh(); void CreateViewWindow();
        void DestroyViewWindow(); void GetCurrentInfo(); void AddPropertySheetPages();
        void SaveViewState(); void SelectItem();
        void GetItemObject(uint item, ref Guid iid, out IContextMenu context);
    }

    [ComImport, Guid("000214E4-0000-0000-C000-000000000046"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IContextMenu {
        void QueryContextMenu(IntPtr menu, uint index, uint first, uint last, uint flags);
    }

    [ComImport, Guid("000214F4-0000-0000-C000-000000000046"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IContextMenu2 {
        void QueryContextMenu(); void InvokeCommand(); void GetCommandString();
        void HandleMenuMsg(uint message, IntPtr wParam, IntPtr lParam);
    }

    [ComImport, Guid("FC4801A3-2BA9-11CF-A229-00AA003D7352"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IObjectWithSite {
        void SetSite([MarshalAs(UnmanagedType.IUnknown)] object site);
    }

    [ComImport, Guid("85CB6900-4D95-11CF-960C-0080C7F4EE85"), InterfaceType(ComInterfaceType.InterfaceIsIDispatch)]
    interface IShellWindows {
        [DispId(0x60020008)]
        [return: MarshalAs(UnmanagedType.IDispatch)]
        object FindWindowSW(ref object location, ref object root, int kind, out int hwnd, int flags);
    }

    [DllImport("shell32.dll", PreserveSig=false)] static extern void SHGetDesktopFolder(out IShellFolder folder);
    [DllImport("user32.dll")] static extern IntPtr CreatePopupMenu();
    [DllImport("user32.dll")] static extern bool DestroyMenu(IntPtr menu);
    [DllImport("user32.dll")] static extern int GetMenuItemCount(IntPtr menu);
    [DllImport("user32.dll")] static extern IntPtr GetSubMenu(IntPtr menu, int index);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)]
    static extern int GetMenuString(IntPtr menu, int index, StringBuilder text, int size, uint flags);

    static IEnumerable<string> Labels(IntPtr menu, IContextMenu context) {
        int count = GetMenuItemCount(menu);
        if (count < 0) throw new InvalidOperationException("Invalid HMENU");
        var text = new StringBuilder(512);
        for (int i = 0; i < count; i++) {
            if (GetMenuString(menu, i, text, text.Capacity, 0x400) == 0) continue; // MF_BYPOSITION
            string label = text.ToString().Replace("&", "").Split('\t')[0].Trim();
            yield return label;
            if (context == null || label != "PomDesk") continue;
            var child = GetSubMenu(menu, i);
            if (child == IntPtr.Zero) throw new InvalidOperationException("PomDesk has no submenu");
            int before = GetMenuItemCount(child);
            // Shell builds cascading verbs on demand when Explorer opens this submenu.
            ((IContextMenu2)context).HandleMenuMsg(0x117, child, new IntPtr(i)); // WM_INITMENUPOPUP
            Console.WriteLine("PomDesk HMENU=0x{0:X}, items {1} -> {2}", child.ToInt64(), before, GetMenuItemCount(child));
            foreach (var item in Labels(child, null)) yield return label + "/" + item;
        }
    }

    public static string[] Read() {
        IShellFolder desktop = null;
        IShellView view = null;
        IContextMenu context = null;
        IShellWindows windows = null;
        object browser = null;
        IntPtr menu = CreatePopupMenu();
        if (menu == IntPtr.Zero) throw new InvalidOperationException("CreatePopupMenu failed");
        try {
            SHGetDesktopFolder(out desktop);
            Guid iid = typeof(IShellView).GUID;
            desktop.CreateViewObject(IntPtr.Zero, ref iid, out view);
            iid = typeof(IContextMenu).GUID;
            view.GetItemObject(0, ref iid, out context); // SVGIO_BACKGROUND
            // Without Explorer's desktop site, the local view returns an empty cascade.
            windows = (IShellWindows)Activator.CreateInstance(Type.GetTypeFromCLSID(
                new Guid("9BA05972-F6A8-11CF-A442-00A0C90A8F39")));
            object location = 0, root = null;
            int hwnd;
            browser = windows.FindWindowSW(ref location, ref root, 8, out hwnd, 1); // SWC_DESKTOP, SWFO_NEEDDISPATCH
            if (browser == null) throw new InvalidOperationException("No Explorer desktop in this session");
            ((IObjectWithSite)context).SetSite(browser);
            context.QueryContextMenu(menu, 0, 1, 0x7fff, 0x1000); // CMF_SYNCCASCADEMENU
            return new List<string>(Labels(menu, context)).ToArray();
        } finally {
            DestroyMenu(menu);
            if (context != null) Marshal.ReleaseComObject(context);
            if (browser != null) Marshal.ReleaseComObject(browser);
            if (windows != null) Marshal.ReleaseComObject(windows);
            if (view != null) Marshal.ReleaseComObject(view);
            if (desktop != null) Marshal.ReleaseComObject(desktop);
        }
    }
}
"@
}

$labels = [DesktopMenuProbe]::Read()
if (!$labels.Count) { throw 'Desktop context menu is empty' }
$labels -join ' | '
if ($ExpectAbsent) {
    if ($labels -contains 'PomDesk') { throw 'Unexpected PomDesk menu' }
} else {
    foreach ($item in 'PomDesk', 'PomDesk/整理桌面', 'PomDesk/收纳桌面文件', 'PomDesk/设置中心') {
        if (@($labels -ceq $item).Count -ne 1) { throw "Missing or duplicate menu item $item" }
    }
}
