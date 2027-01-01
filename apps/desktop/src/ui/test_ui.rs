//! Shared native input helpers. Resolve layout after each interaction.

pub(super) fn click(doc: &mut dioxus_native::DioxusDocument, selector: &str) {
    use blitz_dom::Document;
    use blitz_traits::events::{BlitzMouseButtonEvent, MouseEventButton, MouseEventButtons, UiEvent};
    let id = doc.query_selector(selector).unwrap().expect(selector);
    let n = doc.get_node(id).unwrap();
    let size = n.final_layout.size;
    let pos = n.absolute_position(size.width * 0.5, size.height * 0.5);
    let mouse = |buttons| BlitzMouseButtonEvent {
        x: pos.x,
        y: pos.y,
        button: MouseEventButton::Main,
        buttons,
        mods: Default::default(),
    };
    doc.handle_ui_event(UiEvent::MouseMove(mouse(MouseEventButtons::None)));
    doc.handle_ui_event(UiEvent::MouseDown(mouse(MouseEventButton::Main.into())));
    doc.handle_ui_event(UiEvent::MouseUp(mouse(MouseEventButtons::None)));
    while doc.poll(None) {}
    doc.resolve(0.5);
}

pub(super) async fn wait_for(doc: &mut dioxus_native::DioxusDocument, selector: &str) {
    use blitz_dom::Document;
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            while doc.poll(None) {}
            doc.resolve(0.4);
            if doc.query_selector(selector).unwrap().is_some() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect(selector);
}
