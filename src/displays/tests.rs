use super::*;
use crate::{
    geometry::{project, R},
    model::{Content, Tab},
};

fn links(title: &str) -> Tab {
    Tab::new(title.into(), Content::Links(vec![]))
}

fn screen(name: &str, area: R, dpi: i32) -> Screen {
    Screen {
        name: name.into(),
        area,
        full: area,
        dpi,
    }
}

fn laptop() -> Screen {
    screen("laptop", R::new(0, 0, 3072, 1824), 192)
}

fn imac() -> Screen {
    screen("imac", R::new(-5120, -240, 5120, 2840), 144)
}

fn rect(display: &str, x: i32, y: i32, w: i32, h: i32) -> Placement {
    Placement {
        display: display.into(),
        x,
        y,
        w,
        h,
    }
}

fn restart(layout: &Layout) -> Layout {
    let bytes = serde_json::to_vec(layout).unwrap();
    let reloaded: Layout = serde_json::from_slice(&bytes).unwrap();
    reloaded.validate().unwrap();
    reloaded
}

#[test]
fn twenty_reconnects_keep_edits_independent_across_restarts() {
    let dual = [laptop(), imac()];
    let single = [laptop()];
    let mut layout = Layout::default();
    let mut a = rect("imac", 1750, 915, 670, 315);
    let mut b = rect("laptop", 120, 218, 318, 268);
    let id = layout.add_group(a.clone(), links("项目"));
    assert!(activate(&mut layout, &dual));
    assert!(activate(&mut layout, &single));
    let (index, frame) = project(&single, &layout.group(id).unwrap().rect, false);
    assert_eq!(index, 0);
    assert!(frame.x >= 0 && frame.y >= 0 && frame.right() <= 3072 && frame.bottom() <= 1824);
    layout.group_mut(id).unwrap().rect = b.clone();

    for i in 0..20 {
        layout = restart(&layout);
        assert!(!activate(&mut layout, &single));
        assert!(activate(&mut layout, &dual));
        assert_eq!(layout.group(id).unwrap().rect, a);
        a.x += 13;
        a.w += 7;
        layout.group_mut(id).unwrap().rect = a.clone();
        layout = restart(&layout);
        assert!(!activate(&mut layout, &dual));
        assert!(activate(&mut layout, &single));
        assert_eq!(layout.group(id).unwrap().rect, b);
        b.y += 9;
        b.h += 3;
        layout.group_mut(id).unwrap().rect = b.clone();
        assert_eq!(layout.groups.len(), 1, "round {i}");
    }
    assert!(activate(&mut layout, &dual));
    assert_eq!(layout.group(id).unwrap().rect, a);
    assert!(activate(&mut layout, &single));
    assert_eq!(layout.group(id).unwrap().rect, b);
}

#[test]
fn primary_swap_dpi_and_temporary_mode_only_change_projection() {
    let mut layout = Layout::default();
    let id = layout.add_group(rect("imac", 1000, 500, 400, 320), links("项目"));
    let dual = [laptop(), imac()];
    activate(&mut layout, &dual);
    let expected = layout.clone();
    for (screens, result) in [
        (dual, (1, R::new(-3620, 510, 600, 480))),
        (
            [screen("imac", R::new(0, 40, 5120, 2840), 192), laptop()],
            (0, R::new(2000, 1040, 800, 640)),
        ),
        (
            [screen("imac", R::new(0, 0, 800, 600), 96), laptop()],
            (0, R::new(400, 280, 400, 320)),
        ),
        (
            [
                laptop(),
                screen("imac", R::new(3072, -500, 3840, 2160), 120),
            ],
            (1, R::new(4322, 125, 500, 400)),
        ),
    ] {
        assert!(!activate(&mut layout, &screens));
        assert_eq!(layout, expected);
        assert_eq!(
            project(&screens, &layout.group(id).unwrap().rect, false),
            result
        );
    }
}

#[test]
fn incomplete_or_ambiguous_enumeration_never_replaces_a_profile() {
    let mut layout = Layout::default();
    layout.add_group(rect("imac", 800, 300, 500, 240), links("项目"));
    activate(&mut layout, &[laptop(), imac()]);
    activate(&mut layout, &[laptop()]);
    let before = layout.clone();
    for observed in [
        vec![],
        vec![laptop(), laptop()],
        vec![laptop(), screen("", imac().area, 96)],
        vec![screen(r"\\.\DISPLAY2", imac().area, 96)],
        vec![screen("imac", R::default(), 96)],
        vec![screen("imac", imac().area, 0)],
    ] {
        assert!(!activate(&mut layout, &observed));
        assert_eq!(layout, before);
    }
}

#[test]
fn missing_screen_on_legacy_upgrade_preserves_its_boxes() {
    let mut old = Layout::default();
    old.add_group(rect("laptop", 20, 30, 360, 160), links("本机"));
    let original = rect("imac", 20, 30, 360, 160);
    let id = old.add_group(original.clone(), links("项目"));
    let mut value = serde_json::to_value(old).unwrap();
    value.as_object_mut().unwrap().remove("displays");
    let mut layout: Layout = serde_json::from_value(value).unwrap();
    assert!(activate(&mut layout, &[laptop()]));
    assert_eq!(layout.group(id).unwrap().rect.display, "laptop");
    assert_ne!(layout.groups[0].rect, layout.groups[1].rect);
    layout.group_mut(id).unwrap().rect.x = 850;
    layout.group_mut(id).unwrap().tabs[0].title = "共享标题".into();
    assert!(activate(&mut layout, &[laptop(), imac()]));
    assert_eq!(layout.group(id).unwrap().rect, original);
    assert_eq!(layout.group(id).unwrap().current().title, "共享标题");
}

#[test]
fn newly_created_group_does_not_inherit_deleted_group_position() {
    let mut layout = Layout::default();
    let dual = [laptop(), imac()];
    let id = layout.add_group(rect("imac", 520, 315, 180, 120), links("移除"));
    activate(&mut layout, &dual);
    activate(&mut layout, &[laptop()]);
    assert!(layout.remove_group(id));
    let position = rect("laptop", 42, 70, 220, 180);
    let new_id = layout.add_group(position.clone(), links("新建"));
    assert!(activate(&mut layout, &dual));
    assert_eq!(layout.groups.len(), 1);
    assert_eq!(layout.group(new_id).unwrap().rect, position);
}

#[test]
fn oversize_boxes_get_distinct_titles_on_disconnect() {
    let mut layout = Layout::default();
    let original = rect("imac", 20, 30, 2300, 1200);
    for name in ["文档", "项目", "其他"] {
        layout.add_group(original.clone(), links(name));
    }
    activate(&mut layout, &[laptop(), imac()]);
    activate(&mut layout, &[laptop()]);
    let mut tops = HashSet::new();
    for group in &layout.groups {
        let frame = laptop().frame(&group.rect, false);
        assert!(frame.x >= 0 && frame.y >= 0 && frame.right() <= 3072 && frame.bottom() <= 1824);
        assert!(tops.insert(frame.y));
    }
    activate(&mut layout, &[laptop(), imac()]);
    assert!(layout.groups.iter().all(|g| g.rect == original));
}

#[test]
fn malformed_archives_cannot_become_active() {
    let mut layout = Layout::default();
    let id = layout.add_group(rect("imac", 800, 300, 500, 240), links("样例"));
    activate(&mut layout, &[laptop(), imac()]);
    activate(&mut layout, &[laptop()]);
    assert!(layout.validate().is_ok());
    let mut broken = layout.clone();
    broken.displays.saved[0].positions.get_mut(&id).unwrap().w = -1;
    assert!(broken.validate().is_err());
    let mut broken = layout.clone();
    broken.displays.saved[0].screens = vec!["laptop".into()];
    assert!(broken.validate().is_err());
    layout.displays.saved[0]
        .positions
        .get_mut(&id)
        .unwrap()
        .display = "unknown".into();
    assert!(layout.validate().is_err());
}
