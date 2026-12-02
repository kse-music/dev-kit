use super::*;
use gpui_kit::component::input::FoldRange;
use std::cell::RefCell;

pub(super) fn document_editor(
    source: String,
    window: &mut Window,
    cx: &mut Context<EditorState>,
) -> EditorState {
    let candidates = Rc::new(RefCell::new(json_fold_ranges(&source)));
    let updates = candidates.clone();
    cx.subscribe_self(move |editor, event: &InputEvent, cx| {
        if matches!(event, InputEvent::Change) {
            let ranges = json_fold_ranges(editor.value().as_ref());
            *updates.borrow_mut() = ranges.clone();
            editor.apply_highlighter_fold_candidates(ranges, cx);
        }
    })
    .detach();
    // Syntect's background highlighting can replace the editor's candidates.
    cx.observe_self(move |editor, cx| {
        let candidates = candidates.borrow();
        if candidates
            .iter()
            .any(|fold| !editor.display_map().is_fold_candidate(fold.start_line))
        {
            editor.apply_highlighter_fold_candidates(candidates.clone(), cx);
        }
    })
    .detach();
    // Run after the first render has installed and initialized the highlighter.
    cx.on_next_frame(window, |_, window, cx| {
        cx.on_next_frame(window, |_, _, cx| cx.notify());
    });

    EditorState::new(window, cx)
        .language("json")
        .line_number(true)
        .default_value(source)
}

fn json_fold_ranges(source: &str) -> Vec<FoldRange> {
    let mut stack = Vec::new();
    let mut candidates = Vec::new();
    for (line, text) in source.lines().enumerate() {
        let mut quoted = false;
        let mut escaped = false;
        for ch in text.chars() {
            if escaped {
                escaped = false;
            } else if quoted && ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                quoted = !quoted;
            } else if !quoted {
                match ch {
                    '{' | '[' => stack.push((ch, line)),
                    '}' | ']' => {
                        if let Some((open, start)) = stack.pop()
                            && matches!((open, ch), ('{', '}') | ('[', ']'))
                            && line >= start + 2
                        {
                            candidates.push((FoldRange::new(start, line), open));
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    // A gutter row has one marker. Keep Syntect's object fold when both start there.
    candidates.sort_by_key(|(range, open)| (range.start_line, *open == '['));
    candidates.dedup_by_key(|(range, _)| range.start_line);
    candidates.into_iter().map(|(range, _)| range).collect()
}

#[cfg(test)]
mod tests {
    use super::{FoldRange, document_editor};
    use crate::ui::test_support::Harness;
    use gpui_kit::{
        AppContext, MouseMoveEvent, ParentElement, PlatformInput, TestAppContext,
        component::{WindowExt, input::Editor},
        px,
        test::TestWindowExt,
    };

    #[gpui_kit::test]
    fn document_editor_folds_multiline_arrays_without_editing_the_json(cx: &mut TestAppContext) {
        let source = r#"{
  "metadata": {
    "label": "Ignore [ and \" ] in strings"
  },
  "embedding": [
    0.125,
    0.375
  ],
  "singleLine": [1, 2]
}"#;
        let vector_line = 4;
        let h = Harness::new(cx, crate::ui::Tool::Base64, "");
        let editor = h.update(cx, |_, window, cx| {
            let editor = cx.new(|cx| document_editor(source.into(), window, cx));
            let view = editor.clone();
            window.open_dialog(cx, move |dialog, _, _| {
                dialog
                    .title("编辑文档")
                    .child(Editor::new(&view).h(px(360.)))
            });
            editor
        });
        h.settle(cx);
        h.update(cx, |_, window, cx| {
            window.simulate_next_frame(cx);
            window.simulate_next_frame(cx);
        });
        h.settle(cx);
        h.update(cx, |_, _, cx| {
            let map = editor.read(cx).display_map();
            assert!(map.is_fold_candidate(0) && map.is_fold_candidate(1));
            assert!(map.is_fold_candidate(vector_line));
            assert!(!map.is_fold_candidate(8));
        });

        let arrow = ("fold-icon", 2usize);
        h.update(cx, |_, window, cx| {
            let position = window.find(arrow).bounds().center();
            window.dispatch_event(
                PlatformInput::MouseMove(MouseMoveEvent {
                    position,
                    modifiers: window.modifiers(),
                    pressed_button: None,
                }),
                cx,
            );
        });
        h.settle(cx);
        h.click(cx, arrow);
        h.update(cx, |_, _, cx| {
            let editor = editor.read(cx);
            let map = editor.display_map();
            assert!(map.is_folded_at(vector_line));
            assert!(map.is_buffer_line_hidden(5) && map.is_buffer_line_hidden(6));
            assert!(!map.is_buffer_line_hidden(7));
            assert_eq!(editor.value().as_ref(), source);
        });
        h.click(cx, arrow);
        h.update(cx, |_, window, cx| {
            let map = editor.read(cx).display_map();
            assert!(!map.is_buffer_line_hidden(5));
            editor.update(cx, |editor, cx| editor.focus(window, cx));
        });
        cx.update_window(h.window.into(), |_, window, cx| {
            window.press("ctrl-a", cx);
            window.input("{\n  \"pages\": [\n    1\n  ]\n}", cx);
        })
        .unwrap();
        h.settle(cx);
        h.update(cx, |_, _, cx| {
            let map = editor.read(cx).display_map();
            assert!(map.is_fold_candidate(1));
            assert!(!map.is_fold_candidate(vector_line));
        });

        // A late syntax-highlighting pass can still report object-only folds.
        h.update(cx, |_, _, cx| {
            editor.update(cx, |editor, cx| {
                editor.apply_highlighter_fold_candidates(vec![FoldRange::new(0, 4)], cx);
            });
        });
        h.update(cx, |_, _, cx| {
            assert!(editor.read(cx).display_map().is_fold_candidate(1));
        });
    }
}
