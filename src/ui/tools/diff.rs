use super::*;
use std::ops::Range;

pub(super) const DIFF_GUTTER_INSET: Pixels = px(13.);

#[derive(Debug, PartialEq, Eq)]
pub(super) struct DiffHunk {
    pub(super) lines: [Range<usize>; 2],
}

impl DiffHunk {
    pub(super) fn collect(rows: &[Value]) -> Rc<[Self]> {
        let mut hunks = Vec::new();
        let mut ends = [0, 0];
        let mut starts: Option<[usize; 2]> = None;
        for row in rows {
            if row["type"] == "equal" {
                if let Some([left, right]) = starts.take() {
                    hunks.push(Self {
                        lines: [left..ends[0], right..ends[1]],
                    });
                }
            } else {
                starts.get_or_insert(ends);
            }
            for (side, key) in ["left", "right"].into_iter().enumerate() {
                ends[side] += usize::from(row[key].is_object());
            }
        }
        if let Some([left, right]) = starts {
            hunks.push(Self {
                lines: [left..ends[0], right..ends[1]],
            });
        }
        hunks.into()
    }

    fn color(&self, palette: Palette, dark: bool) -> Hsla {
        if self.lines[0].is_empty() {
            rgb(if dark { 0x62c49d } else { 0x23865d }).into()
        } else if self.lines[1].is_empty() {
            rgb(if dark { 0xec8891 } else { 0xc44753 }).into()
        } else {
            palette.accent
        }
    }
}

pub(super) fn word_change_color(side: usize, dark: bool) -> Hsla {
    let colors = if dark {
        [0xec8891, 0x62c49d]
    } else {
        [0xc44753, 0x23865d]
    };
    Hsla::from(rgb(colors[side])).opacity(0.25)
}

fn corresponding_line(hunks: &[DiffHunk], side: usize, line: f32) -> f32 {
    let previous = hunks.partition_point(|hunk| hunk.lines[side].end as f32 <= line);
    if let Some(hunk) = hunks.get(previous) {
        let source = &hunk.lines[side];
        let target = &hunk.lines[1 - side];
        if line >= source.start as f32 {
            let progress = (line - source.start as f32) / source.len() as f32;
            return target.start as f32 + progress * target.len() as f32;
        }
    }
    if previous == 0 {
        line
    } else {
        let hunk = &hunks[previous - 1];
        line - hunk.lines[side].end as f32 + hunk.lines[1 - side].end as f32
    }
}

#[derive(Default)]
pub(super) struct DiffScroll {
    offsets: [Pixels; 2],
    pub(super) syncing: Option<(usize, Pixels)>,
}

impl Workbench {
    pub(super) fn sync_diff_scroll(&mut self, id: &str, side: usize, cx: &mut Context<Self>) {
        let active = self.workspace.module == Module::Tools
            && self.workspace.active_tab.as_deref() == Some(id);
        let Some(tab) = self.tabs.iter_mut().find(|tab| tab.draft.id == id) else {
            return;
        };
        let editors = [&tab.input, &tab.secondary];
        let source = editors[side].read(cx);
        let next = source.scroll_offset().y;
        let last = std::mem::replace(&mut tab.diff_scroll.offsets[side], next);
        if next == last {
            return;
        }
        if let Some((target, requested)) = tab.diff_scroll.syncing {
            if target == side {
                tab.diff_scroll.syncing = None;
                if (next - requested).abs() < px(0.01) {
                    return;
                }
            }
        }
        if !active {
            return;
        }
        let target = editors[1 - side];
        let state = target.read(cx);
        let (Some(source_height), Some(target_height)) =
            (source.line_height(), state.line_height())
        else {
            return;
        };
        let line = -next.as_f32() / source_height.as_f32();
        let target_line = corresponding_line(&tab.diff_hunks, side, line);
        let content_height = target_height * state.display_map().wrap_row_count() as f32;
        let min_offset = (state.input_bounds().size.height - content_height).min(px(0.));
        let y = (-target_height * target_line).clamp(min_offset, px(0.));
        let offset = state.scroll_offset();
        if (offset.y - y).abs() >= px(0.01) {
            tab.diff_scroll.syncing = Some((1 - side, y));
            target.update(cx, |state, cx| {
                state.set_scroll_offset(point(offset.x, y), cx)
            });
        }
    }
}

impl Tab {
    pub(super) fn diff_overlay(&self, palette: Palette, dark: bool) -> impl IntoElement + use<> {
        let editors = [self.input.clone(), self.secondary.clone()];
        let hunks = self.diff_hunks.clone();
        canvas(
            |_, _, _| {},
            move |_, (), window, cx| {
                let [left, right] = editors.each_ref().map(|editor| editor.read(cx));
                let (Some(left_height), Some(right_height)) =
                    (left.line_height(), right.line_height())
                else {
                    return;
                };
                let [left_bounds, right_bounds] = [left.input_bounds(), right.input_bounds()];
                let bounds = Bounds::from_corners(left_bounds.origin, right_bounds.bottom_right());
                let row_tops = [
                    left_bounds.top() + left.scroll_offset().y,
                    right_bounds.top() + right.scroll_offset().y,
                ];
                let line_heights = [left_height, right_height];
                window.with_content_mask(Some(ContentMask { bounds }), |window| {
                    let gutter = [left_bounds.right(), right_bounds.left()];
                    let middle = (gutter[0] + gutter[1]) * 0.5;
                    for hunk in hunks.iter() {
                        let [[left_top, left_bottom], [right_top, right_bottom]] =
                            std::array::from_fn(|side| {
                                let range = &hunk.lines[side];
                                [range.start, range.end]
                                    .map(|line| row_tops[side] + line_heights[side] * line as f32)
                            });
                        if left_bottom.max(right_bottom) < bounds.top()
                            || left_top.min(right_top) > bounds.bottom()
                        {
                            continue;
                        }
                        let color = hunk.color(palette, dark);
                        for (editor, top, bottom) in [
                            (left_bounds, left_top, left_bottom),
                            (right_bounds, right_top, right_bottom),
                        ] {
                            let height = bottom - top;
                            let row = Bounds::new(
                                point(editor.left(), top),
                                size(editor.size.width, height.max(px(1.))),
                            );
                            window.paint_quad(fill(
                                row,
                                color.opacity(if height == px(0.) { 0.48 } else { 0.12 }),
                            ));
                        }
                        let mut path = PathBuilder::fill();
                        path.move_to(point(gutter[0], left_top));
                        path.cubic_bezier_to(
                            point(gutter[1], right_top),
                            point(middle, left_top),
                            point(middle, right_top),
                        );
                        path.line_to(point(gutter[1], right_bottom));
                        path.cubic_bezier_to(
                            point(gutter[0], left_bottom),
                            point(middle, right_bottom),
                            point(middle, left_bottom),
                        );
                        path.close();
                        if let Ok(path) = path.build() {
                            window.paint_path(path, color.opacity(0.38));
                        }
                    }
                });
            },
        )
        .absolute()
        .inset_0()
    }
}
