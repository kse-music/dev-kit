use crate::ui::database::browser::*;
use gpui_kit::component::{WindowExt, checkbox::Checkbox};
use std::{
    cell::{Cell as LocalCell, RefCell},
    rc::Rc,
};

pub(in crate::ui::database::browser) fn object_form(
    title: &'static str,
    detail: Option<&'static str>,
    fields: Vec<(&'static str, &'static str, String)>,
    unique_option: bool,
    save: impl Fn(
        &mut Workbench,
        Vec<String>,
        bool,
        &mut Window,
        &mut Context<Workbench>,
    ) -> anyhow::Result<()>
    + 'static,
    window: &mut Window,
    cx: &mut Context<Workbench>,
) {
    let fields: Vec<_> = fields
        .into_iter()
        .map(|(id, label, value)| {
            (
                id,
                label,
                cx.new(|cx| InputState::new(window, cx).default_value(value)),
            )
        })
        .collect();
    let view = cx.entity().downgrade();
    let focus = LocalCell::new(true);
    let unique = Rc::new(LocalCell::new(false));
    let validation = Rc::new(RefCell::new(String::new()));
    let save = Rc::new(save);
    window.open_alert_dialog(cx, move |dialog, window, cx| {
        if focus.replace(false) {
            fields[0].2.update(cx, |input, cx| {
                input.focus(window, cx);
                input.select_all(window, cx);
            });
        }
        let mut dialog = dialog
            .title(title)
            .when_some(detail, |dialog, text| dialog.description(text))
            .show_cancel(true)
            .cancel_text("取消")
            .ok_text(title);
        for (id, label, input) in &fields {
            dialog = dialog.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(*label)
                    .child(div().id(*id).test_support().child(Input::new(input))),
            );
        }
        if unique_option {
            let value = unique.clone();
            dialog = dialog.child(
                Checkbox::new("mongo-index-unique")
                    .label(tr("唯一索引"))
                    .checked(unique.get())
                    .on_click(move |checked, window, _| {
                        value.set(*checked);
                        window.refresh();
                    }),
            );
        }
        let message = validation.borrow().clone();
        let validation = validation.clone();
        let view = view.clone();
        let unique = unique.clone();
        let save = save.clone();
        let fields = fields.clone();
        dialog
            .when(!message.is_empty(), |dialog| dialog.child(message))
            .on_ok(move |_, window, cx| {
                let values = fields
                    .iter()
                    .map(|(_, _, input)| input.read(cx).value().to_string())
                    .collect();
                match view.update(cx, |this, cx| save(this, values, unique.get(), window, cx)) {
                    Ok(Ok(())) | Err(_) => true,
                    Ok(Err(error)) => {
                        *validation.borrow_mut() = format!("{error:#}");
                        window.refresh();
                        false
                    }
                }
            })
    });
}
