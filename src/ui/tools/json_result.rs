use super::*;
use gpui_kit::base::input::RopeExt;

pub(super) fn update_preview(
    editor: &mut EditorState,
    next: String,
    window: &mut Window,
    cx: &mut Context<EditorState>,
) {
    let previous = editor.value();
    if previous.as_ref() == next {
        return;
    }
    if previous.is_empty() || next.is_empty() {
        editor.set_value(next, window, cx);
        return;
    }

    let start = previous
        .chars()
        .zip(next.chars())
        .take_while(|(left, right)| left == right)
        .map(|(character, _)| character.len_utf8())
        .sum::<usize>();
    let suffix = previous[start..]
        .chars()
        .rev()
        .zip(next[start..].chars().rev())
        .take_while(|(left, right)| left == right)
        .map(|(character, _)| character.len_utf8())
        .sum::<usize>();
    let old_end = previous.len() - suffix;
    let new_end = next.len() - suffix;
    let relocate = |offset: usize| {
        if offset >= old_end {
            new_end + (offset - old_end)
        } else {
            offset.min(start)
        }
    };
    let selection = editor.selected_range();
    let reversed = editor.is_selection_reversed();
    let mut scroll = editor.scroll_offset();
    // Use the text at the top of the viewport to account for lines added above it.
    let top = editor
        .line_height()
        .filter(|_| scroll.y < px(0.))
        .map(|height| {
            let map = editor.display_map();
            let row = (-scroll.y / height) as usize;
            let line = map.display_row_to_buffer_line(row);
            (
                editor.text().line_start_offset(line),
                map.buffer_line_to_display_row(line),
                height,
            )
        });

    editor.set_selected_range(start..old_end, cx);
    editor.replace(next[start..new_end].to_owned(), window, cx);
    editor.set_selected_range_with_direction(
        relocate(selection.start)..relocate(selection.end),
        reversed,
        cx,
    );
    if let Some((offset, row, height)) = top
        && !(start..old_end).contains(&offset)
    {
        let line = editor.text().offset_to_point(relocate(offset)).row;
        let new_row = editor.display_map().buffer_line_to_display_row(line);
        scroll.y += height * (row as f32 - new_row as f32);
    }
    editor.set_scroll_offset(scroll, cx);
}
