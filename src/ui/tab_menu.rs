use super::tr;
use gpui_kit::{
    App, Window,
    component::menu::{PopupMenu, PopupMenuItem},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum TabClose {
    This,
    Right,
    Others,
    All,
}

pub(super) fn tab_close_menu(
    mut menu: PopupMenu,
    index: usize,
    tab_count: usize,
    close_tab: impl Fn(TabClose, &mut Window, &mut App) + Clone + 'static,
) -> PopupMenu {
    for (label, close, disabled) in [
        ("关闭", TabClose::This, false),
        ("关闭右侧", TabClose::Right, index + 1 == tab_count),
        ("关闭其它", TabClose::Others, tab_count == 1),
        ("全部关闭", TabClose::All, false),
    ] {
        let close_tab = close_tab.clone();
        menu = menu.item(
            PopupMenuItem::new(tr(label))
                .disabled(disabled)
                .on_click(move |_, window, cx| close_tab(close, window, cx)),
        );
    }
    menu
}
