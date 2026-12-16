use super::*;

impl FileView {
    // Large-icon comctl32 expands the focused label and scrolls to its *last*
    // line. Constrain the hit rectangle, never the tooltip, editor or file path.
    pub(super) unsafe fn hit_label(&self, mut name: String) -> String {
        let m = self.metrics.get();
        if m.compact || m.width == 0 || name.len() < 5 {
            return name;
        }
        let mut dc = self.measure_dc.get();
        if dc.is_invalid() {
            dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                return name;
            }
            self.measure_dc.set(dc);
        }
        let old = SelectObject(dc, self.font.get().into());
        let text = name.encode_utf16().collect::<Vec<_>>();
        let mut fit = 0;
        let mut extent = SIZE::default();
        let measured = GetTextExtentExPointW(
            dc,
            PCWSTR(text.as_ptr()),
            text.len() as i32,
            m.width * 3 / 2,
            Some(&mut fit),
            None,
            &mut extent,
        );
        SelectObject(dc, old);
        if measured.as_bool() && (fit as usize) < text.len() {
            let mut end = fit.max(1) as usize;
            if (0xd800..=0xdbff).contains(&text[end - 1]) {
                end -= 1;
            }
            name = String::from_utf16_lossy(&text[..end]);
            name.push('…');
        }
        name
    }
}

#[derive(Clone, Copy, Default, Eq, PartialEq)]
pub(super) struct Metrics {
    pub dpi: i32,
    pub side: i32,
    pub width: i32,
    pub height: i32,
    pub columns: usize,
    pub compact: bool,
}

impl Metrics {
    pub fn slots(self, count: usize, offset: i32, y: i32, bottom: i32) -> std::ops::Range<usize> {
        let start = offset.saturating_add(y).max(0) as usize;
        let end = offset.saturating_add(bottom).max(0) as usize;
        let height = self.height.max(1) as usize;
        (start / height * self.columns).min(count)..(end.div_ceil(height) * self.columns).min(count)
    }

    pub fn paint_height(self) -> i32 {
        if self.compact {
            self.height
        } else {
            self.height - scale(8, self.dpi)
        }
    }
    pub fn image_size(self) -> i32 {
        if self.compact {
            self.height - 1
        } else {
            self.side
        }
    }
    pub fn list_kind(self) -> usize {
        if self.compact {
            LVSIL_SMALL as usize
        } else {
            LVSIL_NORMAL as usize
        }
    }
    pub fn new(grid: &Grid, style: crate::settings::Style, compact: bool) -> Self {
        let (side, min_width, height) = file_cell(style, compact);
        let columns = (grid.area.w / grid.d(min_width).max(1)).max(1);
        Self {
            dpi: grid.dpi,
            side: grid.d(side),
            width: (grid.area.w / columns).max(1),
            height: grid.d(height),
            columns: columns as usize,
            compact,
        }
    }
}

/// Comctl32 reserves one full row for each date label. Compress only
/// those rows and extend the clipped control by the removed space. The
/// native scroll range then tracks the shorter content, plus bottom padding.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct DateRows {
    tops: [i32; 4],
    count: usize,
    pitch: i32,
    removed: i32,
}
impl DateRows {
    pub fn new(
        metrics: Metrics,
        projection: &Projection,
        sections: &[(usize, String, bool)],
    ) -> Self {
        if metrics.compact || sections.is_empty() || metrics.columns == 0 {
            return Self::default();
        }
        let mut rows = Self {
            pitch: metrics.height,
            removed: (metrics.height - scale(28, metrics.dpi)).max(0),
            ..Default::default()
        };
        for (item, _, _) in sections {
            let Some(slot) = projection.slot(*item) else {
                continue;
            };
            if rows.count == rows.tops.len() {
                return Self::default();
            }
            rows.tops[rows.count] = (slot / metrics.columns) as i32 * metrics.height;
            rows.count += 1;
        }
        rows
    }
    pub fn extra(self) -> i32 {
        self.count as i32 * self.removed
    }
    pub fn shift(self, slot: usize, columns: usize) -> i32 {
        if self.count == 0 {
            return 0;
        }
        let y = (slot / columns.max(1)) as i32 * self.pitch;
        self.tops[..self.count].partition_point(|&top| top < y) as i32 * self.removed
    }
    pub fn header_height(self, pitch: i32) -> i32 {
        pitch - self.removed
    }
    pub fn native(self, mut y: i32) -> i32 {
        for &top in &self.tops[..self.count] {
            if y < top + self.pitch - self.removed {
                break;
            }
            y += self.removed;
        }
        y
    }
    pub fn display(self, y: i32) -> i32 {
        let before = self.tops[..self.count].partition_point(|&top| top + self.pitch <= y);
        y - before as i32 * self.removed
    }
    pub fn range(
        self,
        m: Metrics,
        count: usize,
        offset: i32,
        y: i32,
        bottom: i32,
    ) -> std::ops::Range<usize> {
        m.slots(
            count,
            0,
            self.native(offset.saturating_add(y)),
            self.native(offset.saturating_add(bottom)),
        )
    }
}

// Comctl32 enumerates virtual slots left-to-right. Keep the model's indices
// separate so vertical columns, section rows and padding never become files.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Slot {
    File(usize),
    Header(usize),
    Gap,
}

#[derive(Default)]
pub(super) struct Projection {
    slots: Vec<Slot>,
    inverse: Vec<usize>,
}

impl Projection {
    pub fn new(count: usize, metrics: Metrics, sections: &[(usize, String, bool)]) -> Self {
        let mut out = Self::default();
        let columns = metrics.columns;
        let mut start = 0;
        for (section, (index, _, _)) in sections.iter().enumerate() {
            if *index < start || *index >= count {
                continue;
            }
            out.append(start, *index, metrics);
            out.slots
                .resize(out.slots.len().next_multiple_of(columns), Slot::Gap);
            out.inverse.push(out.slots.len());
            out.slots
                .extend(std::iter::repeat_n(Slot::Header(section), columns));
            start = *index + 1;
        }
        out.append(start, count, metrics);
        out
    }

    fn append(&mut self, start: usize, end: usize, metrics: Metrics) {
        let count = end - start;
        if count == 0 {
            return;
        }
        let columns = metrics.columns;
        let rows = count.div_ceil(columns);
        let base = self.slots.len();
        if metrics.compact {
            self.slots.resize(base + columns * rows, Slot::Gap);
            for n in 0..count {
                let slot = base + (n % rows) * columns + n / rows;
                self.inverse.push(slot);
                self.slots[slot] = Slot::File(start + n);
            }
            while self.slots.last() == Some(&Slot::Gap) {
                self.slots.pop();
            }
        } else {
            self.slots.extend((start..end).map(Slot::File));
            self.inverse.extend(base..base + count);
        }
    }

    pub fn len(&self) -> usize {
        self.slots.len()
    }
    pub fn at(&self, slot: usize) -> Slot {
        self.slots.get(slot).copied().unwrap_or(Slot::Gap)
    }
    pub fn file(&self, slot: usize) -> Option<usize> {
        if let Slot::File(i) = self.at(slot) {
            Some(i)
        } else {
            None
        }
    }
    pub fn slot(&self, index: usize) -> Option<usize> {
        self.inverse.get(index).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_headers_translate_clipped_rows_and_gestures_in_both_directions() {
        for dpi in [96, 120, 144, 192, 240] {
            let m = Metrics {
                dpi,
                columns: 3,
                height: scale(99, dpi),
                ..Default::default()
            };
            let sections = [
                (0, "今天".into(), false),
                (6, "昨天".into(), true),
                (7, "更早".into(), false),
            ];
            let p = Projection::new(15, m, &sections);
            let dates = DateRows::new(m, &p, &sections);
            let h = scale(28, dpi);
            let y = 3 * h + 2 * m.height;
            assert_eq!(dates.extra(), 3 * (m.height - h));
            assert_eq!(dates.native(y), 5 * m.height);
            assert_eq!(dates.shift(p.slot(8).unwrap(), 3), dates.extra());
            assert_eq!(dates.range(m, p.len(), y - 7, 7, 7 + m.height), 15..18);
            for px in 0..y + 2 * m.height {
                assert_eq!(dates.display(dates.native(px)), px);
            }
        }
    }

    #[test]
    fn rows_keep_their_columns_and_never_select_a_heading() {
        let mut metrics = Metrics {
            columns: 3,
            ..Default::default()
        };
        let sections = [(0, "今天".into(), false), (6, "昨天".into(), true)];
        let grid = Projection::new(7, metrics, &sections);
        assert_eq!(grid.file(6), Some(4));
        assert_eq!(grid.file(7), Some(5));
        assert_eq!(grid.file(8), None);
        assert_eq!(grid.slot(6), Some(9));
        metrics.compact = true;
        let compact = Projection::new(7, metrics, &sections);
        assert_eq!(compact.file(3), Some(1));
        assert_eq!(compact.file(6), Some(2));
        assert_eq!(compact.file(4), Some(3));
        for index in 1..6 {
            assert_eq!(compact.file(compact.slot(index).unwrap()), Some(index));
        }
        assert_eq!(compact.file(9), None);
    }
}
