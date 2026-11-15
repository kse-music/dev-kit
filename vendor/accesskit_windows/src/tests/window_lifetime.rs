// DevKit regression: retained UIA providers must fail safely after HWND destruction.
use accesskit::{Node, NodeId, Rect, Role, Tree, TreeId, TreeUpdate};
use accesskit_consumer::Tree as ConsumerTree;
use std::sync::Arc;
use windows::{
    Win32::UI::{Accessibility::*, WindowsAndMessaging::*},
    core::*,
};

use crate::{
    context::{ActionHandlerNoMut, Context},
    node::PlatformNode,
};

struct NoActions;
impl ActionHandlerNoMut for NoActions {
    fn do_action(&self, _: accesskit::ActionRequest) {}
}

#[test]
fn retained_provider_returns_element_not_available_after_window_destruction() -> Result<()> {
    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("STATIC"),
            w!("DevKit UIA lifetime regression"),
            WS_OVERLAPPED,
            10,
            20,
            100,
            80,
            None,
            None,
            None,
            None,
        )?
    };
    let id = NodeId(0);
    let mut node = Node::new(Role::Window);
    node.set_bounds(Rect::new(0., 0., 60., 40.));
    let tree = ConsumerTree::new(
        TreeUpdate {
            nodes: vec![(id, node)],
            tree: Some(Tree::new(id)),
            tree_id: TreeId::ROOT,
            focus: id,
        },
        false,
    );
    // Keep the context alive to model an in-flight COM query racing destruction.
    let context = Context::new(hwnd.into(), tree, Arc::new(NoActions), false);
    let provider = PlatformNode::unspecified_root(&context);
    let fragment: IRawElementProviderFragment = provider.to_interface();
    let root: IRawElementProviderFragmentRoot = provider.to_interface();
    let live_bounds = unsafe { fragment.BoundingRectangle() };
    unsafe { DestroyWindow(hwnd)? };
    let live_bounds = live_bounds?;
    assert_eq!((live_bounds.width, live_bounds.height), (60., 40.));
    assert_eq!(
        unsafe { fragment.BoundingRectangle() }.unwrap_err().code(),
        HRESULT(UIA_E_ELEMENTNOTAVAILABLE as _),
    );
    assert_eq!(
        unsafe { root.ElementProviderFromPoint(10., 20.) }
            .unwrap_err()
            .code(),
        HRESULT(UIA_E_ELEMENTNOTAVAILABLE as _),
    );
    Ok(())
}
