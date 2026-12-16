use crate::geometry::{scale, Point, Screen, R};
use std::collections::BTreeMap;
use windows::{
    core::{w, Error, Interface, HRESULT},
    Win32::{
        Foundation::{HWND, POINT, S_FALSE, S_OK},
        Graphics::Gdi::ClientToScreen,
        System::{Com::*, Variant::VARIANT},
        UI::{
            HiDpi::GetDpiForWindow,
            Shell::{Common::ITEMIDLIST, *},
            WindowsAndMessaging::{FindWindowExW, IsWindowVisible},
        },
    },
};

fn shell_error(error: Error) -> String {
    format!("无法读取 Windows 桌面图标。{error}")
}

unsafe fn desktop() -> windows::core::Result<(IFolderView2, HWND)> {
    let windows: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER)?;
    let empty = VARIANT::default();
    let mut raw = 0;
    let service: IServiceProvider = windows
        .FindWindowSW(&empty, &empty, SWC_DESKTOP, &mut raw, SWFO_NEEDDISPATCH)?
        .cast()?;
    let browser: IShellBrowser = service.QueryService(&SID_STopLevelBrowser)?;
    let view = browser.QueryActiveShellView()?;
    let list = FindWindowExW(Some(view.GetWindow()?), None, w!("SysListView32"), None)?;
    Ok((view.cast()?, list))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Grid {
    origin: Point,
    step: Point,
    offset: Point,
    snap: bool,
    count: i32,
}

fn permitted(visible: bool, flags: u32, auto: HRESULT) -> Result<(), String> {
    if !visible || flags & FWF_NOICONS.0 as u32 != 0 {
        return Err("Windows 桌面图标已隐藏，未更改排列或显示状态。".into());
    }
    if auto == S_OK || flags & FWF_AUTOARRANGE.0 as u32 != 0 {
        return Err("Windows 已启用自动排列图标，未调整图标或更改系统设置。".into());
    }
    if auto != S_FALSE {
        return Err("无法确认 Windows 自动排列状态，未调整图标。".into());
    }
    Ok(())
}

unsafe fn inspect(view: &IFolderView2, list: HWND) -> Result<Grid, String> {
    let flags = view.GetCurrentFolderFlags().map_err(shell_error)?;
    // The generated Result<()> wrapper erases the S_OK / S_FALSE distinction.
    let folder: &IFolderView = view;
    let auto = (folder.vtable().GetAutoArrange)(folder.as_raw());
    permitted(IsWindowVisible(list).as_bool(), flags, auto)?;
    let mut origin = POINT::default();
    ClientToScreen(list, &mut origin)
        .ok()
        .map_err(shell_error)?;
    let mut step = POINT::default();
    view.GetSpacing(&mut step).map_err(shell_error)?;
    let mut size = 0;
    let mut mode = FOLDERVIEWMODE::default();
    view.GetViewModeAndIconSize(&mut mode, &mut size)
        .map_err(shell_error)?;
    let dpi = GetDpiForWindow(list) as i32;
    if step.x <= 0 || step.y <= 0 || size <= 0 || dpi <= 0 {
        return Err("无法确认 Windows 桌面图标间距，未调整图标。".into());
    }
    // Explorer positions the icon glyph, not the surrounding grid cell.
    let left = (step.x - scale(size, dpi)).max(0) / 2;
    Ok(Grid {
        origin: Point::new(origin.x, origin.y),
        step: Point::new(step.x, step.y),
        offset: Point::new(left, scale(1, dpi)),
        snap: flags & FWF_SNAPTOGRID.0 as u32 != 0,
        count: view.ItemCount(SVGIO_ALLVIEW).map_err(shell_error)?,
    })
}

struct Item(*mut ITEMIDLIST);

impl Drop for Item {
    fn drop(&mut self) {
        unsafe { CoTaskMemFree(Some(self.0.cast())) }
    }
}

struct Icon {
    item: Item,
    pos: Point,
}

impl Item {
    // Explorer may reorder its indices. Keep the full Shell identity, including virtual icons.
    fn key(&self) -> &[u8] {
        unsafe {
            let len = ILGetSize(Some(self.0)) as usize;
            std::slice::from_raw_parts(self.0.cast(), len)
        }
    }
}

unsafe fn read_icons(view: &IFolderView2, grid: Grid) -> Result<Vec<Icon>, String> {
    let mut icons = Vec::new();
    for index in 0..grid.count {
        let item = Item(view.Item(index).map_err(shell_error)?);
        let point = view.GetItemPosition(item.0).map_err(shell_error)?;
        let pos = Point::new(point.x + grid.origin.x, point.y + grid.origin.y);
        icons.push(Icon { item, pos });
    }
    icons.sort_by_key(|icon| (icon.pos.x, icon.pos.y));
    Ok(icons)
}

fn slots(grid: Grid, area: R, sample: Option<Point>, occupied: &[R], limit: usize) -> Vec<Point> {
    let step = grid.step;
    let offset = grid.offset;
    let mut start = Point::new(area.x, area.y);
    if let Some(anchor) = sample.filter(|_| grid.snap) {
        start.x += (anchor.x - offset.x - area.x).rem_euclid(step.x);
        start.y += (anchor.y - offset.y - area.y).rem_euclid(step.y);
    }
    let mut slots = Vec::new();
    for x in (start.x..=area.right() - step.x).step_by(step.x as usize) {
        for y in (start.y..=area.bottom() - step.y).step_by(step.y as usize) {
            if occupied
                .iter()
                .any(|r| x < r.right() && r.x < x + step.x && y < r.bottom() && r.y < y + step.y)
            {
                continue;
            }
            slots.push(Point::new(x + offset.x, y + offset.y));
            if slots.len() == limit {
                return slots;
            }
        }
    }
    slots
}

fn arrange_positions(
    grid: Grid,
    screens: &[Screen],
    occupied: &[R],
    positions: &[Point],
) -> Result<Vec<Point>, String> {
    let mut targets = vec![None; positions.len()];
    let mut spare = Vec::new();
    for screen in screens {
        let mut local = positions
            .iter()
            .enumerate()
            .filter(|(_, p)| screen.full.has(**p))
            .peekable();
        let sample = local.peek().map(|(_, pos)| **pos);
        let mut available = slots(grid, screen.area, sample, occupied, positions.len()).into_iter();
        for ((index, _), target) in local.zip(&mut available) {
            targets[index] = Some(target);
        }
        spare.extend(available);
    }
    // Exhaust a screen's own slots before using space on another monitor.
    let mut spare = spare.into_iter();
    targets
        .into_iter()
        .map(|target| {
            target
                .or_else(|| spare.next())
                .ok_or_else(|| "避开盒子后没有足够的空位，所有桌面图标均保留原位。".to_owned())
        })
        .collect()
}

pub unsafe fn arrange(occupied: &[R], screens: &[Screen]) -> Result<String, String> {
    arrange_reversible(occupied, screens).map(|(message, _)| message)
}

pub struct UndoPositions {
    screens: Vec<Screen>,
    grid: Grid,
    positions: BTreeMap<Vec<u8>, (Point, Point)>,
}

impl UndoPositions {
    fn original_positions<'a>(
        &self,
        current: impl Iterator<Item = (&'a [u8], Point)>,
    ) -> Result<Vec<Point>, String> {
        let mut remaining = self
            .positions
            .iter()
            .map(|(k, v)| (k.as_slice(), *v))
            .collect::<BTreeMap<_, _>>();
        let mut targets = Vec::new();
        for (key, pos) in current {
            match remaining.remove(key) {
                Some((original, applied)) if pos == applied => targets.push(original),
                _ => return Err("桌面图标或位置已变化，未撤销排列。".into()),
            }
        }
        if !remaining.is_empty() {
            return Err("桌面图标已减少，未撤销排列。".into());
        }
        Ok(targets)
    }

    pub unsafe fn restore(&self, screens: &[Screen]) -> Result<String, String> {
        let (view, list) = desktop().map_err(shell_error)?;
        if screens != self.screens || inspect(&view, list)? != self.grid {
            return Err("屏幕、桌面网格或图标数量已变化，未撤销排列。".into());
        }
        let icons = read_icons(&view, self.grid)?;
        let targets =
            self.original_positions(icons.iter().map(|icon| (icon.item.key(), icon.pos)))?;
        let count = apply_positions(&view, list, self.grid, &icons, &targets)?;
        Ok(format!("已恢复 {count} 个桌面图标的位置。"))
    }
}

pub unsafe fn arrange_reversible(
    occupied: &[R],
    screens: &[Screen],
) -> Result<(String, Option<UndoPositions>), String> {
    let (view, list) = desktop().map_err(shell_error)?;
    let grid = inspect(&view, list)?;
    let mut icons = read_icons(&view, grid)?;
    // Include off-screen icons in the undo guard, but never move them.
    let hidden = |icon: &Icon| !screens.iter().any(|screen| screen.full.has(icon.pos));
    icons.sort_by_key(hidden);
    let positions = icons
        .iter()
        .take_while(|icon| !hidden(icon))
        .map(|icon| icon.pos)
        .collect::<Vec<_>>();
    if positions.is_empty() {
        return Ok(("当前没有可排列的桌面图标。".into(), None));
    }
    let mut targets = arrange_positions(grid, screens, occupied, &positions)?;
    targets.extend(icons[positions.len()..].iter().map(|icon| icon.pos));
    let positions = icons
        .iter()
        .zip(&targets)
        .map(|(icon, &target)| (icon.item.key().to_vec(), (icon.pos, target)))
        .collect::<BTreeMap<_, _>>();
    if positions.len() != icons.len() {
        return Err("无法区分桌面图标，未调整位置。".into());
    }
    let count = apply_positions(&view, list, grid, &icons, &targets)?;
    if count == 0 {
        return Ok(("桌面图标已对齐并避开盒子。".into(), None));
    }
    let undo = UndoPositions {
        screens: screens.to_vec(),
        grid,
        positions,
    };
    Ok((format!("已调整 {count} 个桌面图标的位置。"), Some(undo)))
}

unsafe fn apply_positions(
    view: &IFolderView2,
    list: HWND,
    grid: Grid,
    icons: &[Icon],
    targets: &[Point],
) -> Result<usize, String> {
    let mut items = Vec::new();
    let mut points = Vec::new();
    for (icon, &target) in icons.iter().zip(targets) {
        if icon.pos != target {
            items.push(icon.item.0.cast_const());
            points.push(POINT {
                x: target.x - grid.origin.x,
                y: target.y - grid.origin.y,
            });
        }
    }
    if items.is_empty() {
        return Ok(0);
    }
    if grid != inspect(view, list)?
        || !icons.iter().all(|icon| {
            view.GetItemPosition(icon.item.0).is_ok_and(|p| {
                p.x + grid.origin.x == icon.pos.x && p.y + grid.origin.y == icon.pos.y
            })
        })
    {
        return Err("桌面图标已变化，请重新排列。".into());
    }
    view.SelectAndPositionItems(
        items.len() as u32,
        items.as_ptr(),
        Some(points.as_ptr()),
        (SVSI_POSITIONITEM.0 | SVSI_NOTAKEFOCUS.0) as u32,
    )
    .map_err(|e| format!("Windows 无法完成桌面图标排列。{e}"))?;
    let confirmed = items
        .iter()
        .zip(&points)
        .filter(|(item, pos)| {
            view.GetItemPosition(**item)
                .is_ok_and(|actual| actual == **pos)
        })
        .count();
    if confirmed != items.len() {
        return Err(format!(
            "Windows 仅确认了 {confirmed}/{} 个图标到达目标位置，请检查桌面。",
            items.len()
        ));
    }
    Ok(confirmed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid() -> Grid {
        Grid {
            origin: Point::new(-1920, 0),
            step: Point::new(152, 200),
            offset: Point::new(28, 2),
            snap: true,
            count: 3,
        }
    }

    fn monitor(area: R) -> Screen {
        Screen {
            name: "test".into(),
            area,
            full: area,
            dpi: 192,
        }
    }

    #[test]
    fn undo_matches_shell_identity_and_rejects_changes_even_at_equal_count() {
        let a = Point::new(10, 20);
        let b = Point::new(30, 40);
        let undo = UndoPositions {
            grid: grid(),
            screens: vec![],
            positions: BTreeMap::from([(vec![1], (a, b)), (vec![2], (b, b))]),
        };
        let undo_for = |items: [(&[u8], Point); 2]| undo.original_positions(items.into_iter());
        assert_eq!(undo_for([(&[2], b), (&[1], b)]).unwrap(), [b, a]);
        assert!(undo_for([(&[1], b), (&[3], b)]).is_err());
        assert!(undo_for([(&[1], b), (&[2], a)]).is_err());
        assert!(undo_for([(&[1], b), (&[1], b)]).is_err());
    }

    #[test]
    fn hidden_or_auto_arranged_desktops_are_untouched() {
        assert!(permitted(true, FWF_SNAPTOGRID.0 as u32, S_FALSE).is_ok());
        assert!(permitted(true, 0, S_OK).is_err());
        assert!(permitted(true, FWF_AUTOARRANGE.0 as u32, S_FALSE).is_err());
        assert!(permitted(false, 0, S_FALSE).is_err());
        assert!(permitted(true, FWF_NOICONS.0 as u32, S_FALSE).is_err());
        assert!(permitted(true, 0, windows::Win32::Foundation::E_FAIL).is_err());
    }

    #[test]
    fn skips_even_partial_overlap_and_leaves_aligned_icons_still() {
        let screens = [monitor(R::new(-1920, 40, 304, 400))];
        let panels = [R::new(-1770, 40, 2, 200)];
        let original = [
            Point::new(-1892, 42),
            Point::new(-1892, 242),
            Point::new(-1740, 42),
        ];
        let result = arrange_positions(grid(), &screens, &panels, &original).unwrap();
        assert_eq!(
            result,
            [
                Point::new(-1892, 242),
                Point::new(-1740, 42),
                Point::new(-1740, 242)
            ]
        );
        assert_eq!(
            arrange_positions(grid(), &screens, &panels, &result).unwrap(),
            result
        );
    }

    #[test]
    fn only_overflow_uses_another_screen_and_capacity_is_all_or_nothing() {
        let screens = [
            monitor(R::new(0, 0, 304, 200)),
            monitor(R::new(-1920, 0, 152, 400)),
        ];
        let existing = [Point::new(-1892, 2), Point::new(28, 2), Point::new(180, 2)];
        let taken = [R::new(0, 0, 152, 200)];
        let result = arrange_positions(grid(), &screens, &taken, &existing).unwrap();
        assert_eq!(
            result,
            [
                Point::new(-1892, 2),
                Point::new(180, 2),
                Point::new(-1892, 202)
            ]
        );
        assert!(arrange_positions(grid(), &screens, &[screens[0].area], &existing).is_err());
    }
}
