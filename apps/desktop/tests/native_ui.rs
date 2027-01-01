//! Exercise the actual Blitz style engine with the desktop stylesheet.

use blitz_dom::{BaseDocument, LocalName, QualName, ns};

fn element(tag: &str) -> QualName {
    QualName::new(None, ns!(html), LocalName::from(tag))
}

fn attr(name: &str) -> QualName {
    QualName::new(None, ns!(), LocalName::from(name))
}

fn document() -> (BaseDocument, usize) {
    let mut doc = BaseDocument::new(Default::default());
    let body;
    {
        let mut dom = doc.mutate();
        let html = dom.create_element(element("html"), vec![]);
        body = dom.create_element(element("body"), vec![]);
        let style = dom.create_element(element("style"), vec![]);
        let css = dom.create_text_node(include_str!("../src/ui/style.css"));
        dom.append_children(style, &[css]);
        dom.append_children(html, &[style, body]);
        dom.append_children(0, &[html]);
    }
    doc.viewport_mut().window_size = (1024, 720);
    doc.resolve(0.0);
    (doc, body)
}

fn append(doc: &mut BaseDocument, parent: usize, class: &str) -> usize {
    let mut dom = doc.mutate();
    let node = dom.create_element(element("div"), vec![]);
    dom.set_attribute(node, attr("class"), class);
    dom.append_children(parent, &[node]);
    node
}

#[test]
fn placeholder_updates_never_enter_a_draft_or_replace_an_input_value() {
    for tag in ["input", "textarea"] {
        let (mut doc, body) = document();
        let node = {
            let mut dom = doc.mutate();
            let node = dom.create_element(element(tag), vec![]);
            dom.set_attribute(node, attr("class"), "input");
            dom.set_attribute(node, attr("placeholder"), "Nachricht an #general");
            dom.append_children(body, &[node]);
            node
        };
        let check = |doc: &BaseDocument, value: &str, hint: Option<&str>| {
            let input = doc.get_node(node).unwrap().element_data().unwrap().text_input_data().unwrap();
            assert_eq!(input.editor.raw_text(), value);
            assert!(input.editor.try_layout().is_some());
            assert_eq!(input.placeholder.as_ref().map(|p| p.raw_text()), hint);
            if let Some(hint) = &input.placeholder {
                assert!(hint.try_layout().unwrap().width() > 0.);
            }
        };
        doc.resolve(0.);
        check(&doc, "", Some("Nachricht an #general"));
        doc.mutate().set_attribute(node, attr("value"), "Entwurf 🥳");
        doc.mutate().set_attribute(node, attr("placeholder"), "Message #general");
        doc.resolve(0.1);
        check(&doc, "Entwurf 🥳", Some("Message #general"));
        doc.mutate().set_attribute(node, attr("value"), "");
        doc.resolve(0.2);
        check(&doc, "", Some("Message #general"));
        doc.mutate().clear_attribute(node, attr("placeholder"));
        doc.resolve(0.3);
        check(&doc, "", None);
        doc.mutate().set_attribute(node, attr("placeholder"), "");
        doc.resolve(0.4);
        check(&doc, "", None);
    }
}

fn opacity(doc: &BaseDocument, node: usize) -> f32 {
    doc.get_node(node).unwrap().primary_styles().unwrap().get_effects().opacity
}

#[test]
fn live_messages_and_call_tiles_animate_then_stop() {
    let (mut doc, body) = document();
    let history = append(&mut doc, body, "msg");
    let msg = append(&mut doc, body, "msg arriving");
    let tile = append(&mut doc, body, "tile participant");
    doc.resolve(1.0);
    doc.resolve(1.025);
    assert!(doc.is_animating());
    let start = opacity(&doc, msg);
    let start_y = doc.get_node(tile).unwrap().final_layout.location.y;
    assert!(start > 0.0 && start < 1.0, "message opacity {start}");
    assert!(opacity(&doc, tile) < 1.0);
    assert_eq!(opacity(&doc, history), 1.0);
    doc.resolve_animation_frame(1.095);
    assert!(opacity(&doc, msg) > start);
    doc.resolve_animation_frame(1.23);
    assert_eq!(opacity(&doc, msg), 1.0);
    assert_eq!(opacity(&doc, tile), 1.0);
    assert!(doc.get_node(tile).unwrap().final_layout.location.y < start_y);
    assert!(!doc.is_animating());
    // An ordinary update (reply, speaker change) must not restart the entry.
    doc.mutate().set_attribute(msg, attr("class"), "msg arriving highlight");
    doc.resolve(1.25);
    assert!(!doc.is_animating());
}

#[test]
fn opening_a_chat_and_showing_suggestions_do_not_move_history() {
    let (mut doc, body) = document();
    let column = append(&mut doc, body, "chat-column");
    doc.mutate().set_attribute(column, attr("style"), "height: 500px");
    let messages = append(&mut doc, column, "messages");
    doc.mutate().set_attribute(messages, attr("data-stick-bottom"), "test");
    append(&mut doc, messages, "messages-spacer");
    let prev = append(&mut doc, messages, "msg");
    append(&mut doc, messages, "msg arriving");
    append(&mut doc, messages, "messages-end");
    let composer = append(&mut doc, column, "composer-wrap");
    append(&mut doc, composer, "composer");
    doc.resolve(1.0);
    doc.resolve(1.025);
    let history_y = |doc: &BaseDocument| doc.get_node(prev).unwrap().absolute_position(0.0, 0.0).y;
    let y = history_y(&doc);
    assert_eq!(doc.get_node(messages).unwrap().final_layout.scroll_height(), 0.0);
    doc.resolve(1.23);
    assert_eq!(history_y(&doc), y);
    let popup = append(&mut doc, composer, "mention-popup");
    append(&mut doc, popup, "mention-option");
    doc.resolve(1.4);
    assert_eq!(history_y(&doc), y);
    let panel = doc.get_node(popup).unwrap();
    assert!(
        panel.absolute_position(0.0, panel.final_layout.size.height).y
            <= doc.get_node(composer).unwrap().absolute_position(0.0, 0.0).y
    );
}

fn row(doc: &mut BaseDocument, parent: usize, key: &str, class: &str, height: u32) -> usize {
    let node = append(doc, parent, class);
    let mut dom = doc.mutate();
    dom.set_attribute(node, attr("data-row-key"), key);
    dom.set_attribute(node, attr("style"), &format!("height: {height}px"));
    node
}

fn chat_list(doc: &mut BaseDocument, body: usize) -> usize {
    let messages = append(doc, body, "messages");
    doc.mutate().set_attribute(messages, attr("style"), "height: 230px");
    doc.mutate().set_attribute(messages, attr("data-stick-bottom"), "chat");
    append(doc, messages, "messages-spacer");
    messages
}

fn top(doc: &BaseDocument, id: usize) -> f32 {
    doc.get_node(id).unwrap().absolute_position(0.0, 0.0).y
}

#[test]
fn burst_retargets_from_current_positions_and_moves_hit_boxes_with_text() {
    let (mut doc, body) = document();
    let list = chat_list(&mut doc, body);
    let first = row(&mut doc, list, "first", "msg grouped", 42);
    let reaction = append(&mut doc, first, "reaction");
    doc.resolve(0.0);
    let rest = top(&doc, first);
    let second = row(&mut doc, list, "second", "msg grouped arriving", 68);
    doc.resolve(1.0);
    assert_eq!(top(&doc, first), rest);
    doc.frame_presented(1.0, 1.15);
    doc.resolve_animation_frame(1.19);
    let during = top(&doc, first);
    assert!(during < rest && during > rest - 68.0);
    let p = doc.get_node(reaction).unwrap().absolute_position(4.0, 4.0);
    assert_eq!(doc.hit(p.x, p.y).unwrap().node_id, reaction);
    let third = row(&mut doc, list, "third", "msg grouped arriving", 36);
    doc.resolve(1.2);
    assert!((top(&doc, first) - during).abs() < 0.01);
    assert!((top(&doc, second) - top(&doc, first) - 42.0).abs() < 0.01);
    assert!((top(&doc, third) - top(&doc, second) - 68.0).abs() < 0.01);
    doc.resolve_animation_frame(1.25);
    assert!(top(&doc, first) < during);
    doc.resolve(1.31);
    doc.resolve_animation_frame(1.44);
    assert_eq!(top(&doc, first), rest - 104.0);
    assert!(!doc.is_animating());

    // Deleting in the middle moves the earlier rows only in a bottom-pinned chat.
    let third_y = top(&doc, third);
    doc.mutate().set_attribute(second, attr("class"), "msg grouped leaving");
    doc.resolve(2.0);
    doc.resolve_animation_frame(2.2);
    doc.mutate().remove_and_drop_node(second);
    doc.resolve(2.21);
    assert_eq!(top(&doc, first), rest - 104.0);
    doc.frame_presented(2.21, 2.4);
    doc.resolve_animation_frame(2.45);
    assert!((rest - 104.0..rest - 36.0).contains(&top(&doc, first)));
    assert_eq!(top(&doc, third), third_y);
    doc.resolve_animation_frame(2.6);
    assert_eq!(top(&doc, first), rest - 36.0);
    assert!(!doc.is_animating());
}

#[test]
fn long_chat_follows_the_bottom_but_preserves_the_reading_position() {
    let (mut doc, body) = document();
    let list = chat_list(&mut doc, body);
    let rows: Vec<_> = (0..10).map(|i| row(&mut doc, list, &i.to_string(), "msg grouped", 50)).collect();
    doc.resolve(0.0);
    let last_y = top(&doc, rows[9]);
    row(&mut doc, list, "a", "msg grouped arriving", 40);
    doc.resolve(1.0);
    assert_eq!(top(&doc, rows[9]), last_y);
    doc.resolve_animation_frame(1.05);
    assert!(top(&doc, rows[9]) < last_y && top(&doc, rows[9]) > last_y - 40.0);
    doc.resolve_animation_frame(1.25);
    assert_eq!(top(&doc, rows[9]), last_y - 40.0);
    doc.scroll_node_by(list, 0.0, 165.0);
    let reading = top(&doc, rows[4]);
    row(&mut doc, list, "b", "msg grouped arriving", 70);
    doc.resolve(2.0);
    doc.resolve_animation_frame(2.3);
    assert_eq!(top(&doc, rows[4]), reading);
    doc.mutate().set_attribute(rows[0], attr("class"), "msg grouped leaving");
    doc.resolve(3.0);
    doc.resolve_animation_frame(3.2);
    doc.mutate().remove_and_drop_node(rows[0]);
    doc.resolve(3.3);
    assert_eq!(top(&doc, rows[4]), reading);
    assert!(!doc.is_animating());

    // Inside the viewport, rows below the gap slide up toward the reading position.
    let below = top(&doc, rows[6]);
    doc.mutate().set_attribute(rows[5], attr("class"), "msg grouped leaving");
    doc.resolve(3.4);
    doc.resolve_animation_frame(3.6);
    doc.mutate().remove_and_drop_node(rows[5]);
    doc.resolve(3.65);
    assert_eq!(top(&doc, rows[6]), below);
    doc.resolve_animation_frame(3.7);
    assert!((below - 50.0..below).contains(&top(&doc, rows[6])));
    assert_eq!(top(&doc, rows[4]), reading);
    doc.resolve_animation_frame(3.9);
    assert_eq!(top(&doc, rows[6]), below - 50.0);
    assert_eq!(top(&doc, rows[4]), reading);

    doc.mutate().set_attribute(list, attr("data-stick-bottom"), "other");
    doc.resolve(4.0);
    let container = doc.get_node(list).unwrap();
    assert_eq!(container.scroll_offset.y as f32, container.final_layout.scroll_height());
    assert!(!doc.is_animating());
}

#[test]
fn cached_chat_rows_reflow_after_text_changes_and_resizing() {
    let (mut doc, body) = document();
    let list = chat_list(&mut doc, body);
    let message = append(&mut doc, list, "msg grouped");
    doc.mutate().set_attribute(message, attr("data-row-key"), "message");
    let content = append(&mut doc, message, "msg-content");
    let line = append(&mut doc, content, "msg-body");
    let text = doc.mutate().create_text_node("Short");
    doc.mutate().append_children(line, &[text]);
    doc.resolve(0.0);
    let one_line = top(&doc, line);
    doc.resolve(0.1);
    doc.mutate().set_node_text(text, &"Longer text ".repeat(24));
    doc.resolve(0.2);
    let wrapped = top(&doc, line);
    assert!(wrapped < one_line);
    doc.viewport_mut().window_size = (490, 720);
    doc.resolve(0.3);
    assert!(top(&doc, line) < wrapped);
    doc.mutate().remove_and_drop_all_children(line);
    doc.resolve(0.4);
    assert!(top(&doc, line) >= one_line);
    assert!(!doc.is_animating());
}

#[test]
fn a_wrapping_reaction_strip_moves_following_rows_when_reading_history() {
    let (mut doc, body) = document();
    let list = chat_list(&mut doc, body);
    for i in 0..6 {
        row(&mut doc, list, &i.to_string(), "msg grouped", 50);
    }
    let message = append(&mut doc, list, "msg grouped");
    doc.mutate().set_attribute(message, attr("data-row-key"), "message");
    let content = append(&mut doc, message, "msg-content");
    let bar = append(&mut doc, content, "reactions");
    doc.mutate().set_attribute(bar, attr("data-reactions"), "message");
    doc.mutate().set_attribute(bar, attr("style"), "width: 110px");
    let badge = |doc: &mut BaseDocument, key| {
        let id = append(doc, bar, "reaction");
        doc.mutate().set_attribute(id, attr("data-badge-key"), key);
        doc.mutate().set_attribute(id, attr("style"), "width: 45px");
        id
    };
    badge(&mut doc, "a");
    badge(&mut doc, "b");
    let below = row(&mut doc, list, "below", "msg grouped", 50);
    row(&mut doc, list, "last", "msg grouped", 50);
    doc.resolve(0.0);
    doc.scroll_node_by(list, 0.0, 40.0);
    doc.resolve_animation_frame(0.1);
    let reading = top(&doc, message);
    let rest = top(&doc, below);
    let third = badge(&mut doc, "c");
    doc.resolve(1.0);
    assert_eq!(top(&doc, below), rest);
    doc.resolve_animation_frame(1.05);
    let during = top(&doc, below);
    doc.resolve_animation_frame(1.2);
    assert!(rest < during && during < top(&doc, below));
    assert_eq!(top(&doc, message), reading);
    doc.mutate().remove_and_drop_node(third);
    doc.resolve(2.0);
    doc.resolve_animation_frame(2.08);
    assert!(top(&doc, below) > rest);
    doc.resolve_animation_frame(2.2);
    assert_eq!(top(&doc, below), rest);
    assert_eq!(top(&doc, message), reading);
    assert!(!doc.is_animating());
}

#[test]
fn tooltip_over_a_reaction_does_not_intercept_the_pointer() {
    let (mut doc, body) = document();
    let root = append(&mut doc, body, "root theme-dark");
    let reaction = append(&mut doc, root, "reaction");
    let tip = append(&mut doc, root, "emoji-tooltip");
    {
        let mut dom = doc.mutate();
        dom.set_attribute(tip, attr("style"), "left: 0; top: 0;");
        let label = dom.create_text_node(":smile:");
        dom.append_children(tip, &[label]);
    }
    doc.resolve(1.0);
    doc.resolve(1.2);
    let pos = doc.get_node(tip).unwrap().absolute_position(15.0, 12.0);
    assert_eq!(doc.hit(pos.x, pos.y).unwrap().node_id, reaction);
}

#[test]
fn hover_hits_individual_glyphs_and_the_entire_reaction() {
    use blitz_dom::{EventDriver, NoopEventHandler, hover};
    use blitz_traits::events::{BlitzMouseButtonEvent, UiEvent};
    use std::sync::mpsc;

    blitz_dom::bundled_fonts::register(include_bytes!("../assets/fonts/TwemojiMozilla.ttf"));
    let (mut doc, body) = document();
    let message = append(&mut doc, body, "msg-body selectable jumbo");
    let joined = append(&mut doc, body, "msg-body selectable jumbo");
    let cell = append(&mut doc, body, "emoji-cell emoji");
    let reaction = append(&mut doc, body, "reaction");
    let draft;
    let password;
    {
        let mut dom = doc.mutate();
        let span = dom.create_element(element("span"), vec![]);
        let text = dom.create_text_node("a😄🔥");
        dom.append_children(span, &[text]);
        dom.append_children(message, &[span]);
        let family = dom.create_text_node("👩‍💻");
        dom.append_children(joined, &[family]);
        let face = dom.create_text_node("😄");
        dom.append_children(cell, &[face]);
        dom.set_attribute(cell, attr("data-tooltip"), ":smile:");
        dom.set_attribute(reaction, attr("data-tooltip"), ":smile: Reaktion von Ada");
        let count = dom.create_element(element("span"), vec![]);
        let counter = dom.create_text_node("1");
        dom.append_children(count, &[counter]);
        dom.append_children(reaction, &[count]);
        draft = dom.create_element(element("textarea"), vec![]);
        password = dom.create_element(element("input"), vec![]);
        dom.set_attribute(password, attr("type"), "password");
        dom.append_children(body, &[draft, password]);
    }
    doc.mutate().set_attribute(draft, attr("value"), "😄");
    doc.mutate().set_attribute(password, attr("value"), "😄");
    doc.resolve(1.0);

    let (send, hits) = mpsc::channel();
    hover::set_handler(move |hit| {
        let label = hit.and_then(|hit| match hit.target {
            hover::Target::Tooltip(label) => Some(label.to_owned()),
            hover::Target::Text { text, byte } => text[byte..].chars().next().map(|c| c.to_string()),
        });
        let _ = send.send(label);
    });
    let mut scan = |id| {
        let node = doc.get_node(id).unwrap();
        let origin = node.absolute_position(0.0, 0.0);
        let mut labels = Vec::new();
        for dx in (1..node.final_layout.size.width.min(180.0) as i32).step_by(3) {
            let event = BlitzMouseButtonEvent {
                x: origin.x + dx as f32,
                y: origin.y + 10.0,
                button: Default::default(),
                buttons: Default::default(),
                mods: Default::default(),
            };
            EventDriver::new(doc.mutate(), NoopEventHandler).handle_ui_event(UiEvent::MouseMove(event));
            if let Some(label) = hits.try_recv().unwrap() {
                labels.push(label);
            }
        }
        labels.dedup();
        labels
    };
    assert_eq!(scan(message), ["a", "😄", "🔥"]);
    assert_eq!(scan(reaction), [":smile: Reaktion von Ada"]);
    assert_eq!(scan(draft), ["😄"]);
    assert!(scan(password).is_empty());

    // The right side of the ligature is a continuation with no glyph of
    // its own. Both halves must still report a hit on the same text.
    let point = |doc: &mut BaseDocument, id, dx| {
        let pos = doc.get_node(id).unwrap().absolute_position(dx, 20.0);
        let event = BlitzMouseButtonEvent {
            x: pos.x,
            y: pos.y,
            button: Default::default(),
            buttons: Default::default(),
            mods: Default::default(),
        };
        EventDriver::new(doc.mutate(), NoopEventHandler).handle_ui_event(UiEvent::MouseMove(event));
        hits.try_recv().unwrap()
    };
    assert_eq!(point(&mut doc, joined, 4.0).as_deref(), Some("👩"));
    assert!(point(&mut doc, joined, 36.0).is_some());

    // Hovering a flex cell recreates its anonymous text box. The button
    // must keep its hover target and tooltip until the pointer leaves it.
    assert_eq!(point(&mut doc, cell, 20.0).as_deref(), Some(":smile:"));
    doc.resolve(1.2);
    doc.resolve(1.4);
    assert_eq!(doc.get_hover_node_id(), Some(cell));
    assert!(hits.try_recv().is_err());
    point(&mut doc, joined, 5.0);
    assert!(!doc.get_node(cell).unwrap().is_hovered());

    // With no new mouse event, the tooltip must follow the row now under the pointer.
    let (mut doc, body) = document();
    let list = chat_list(&mut doc, body);
    let first = row(&mut doc, list, "first", "msg grouped", 42);
    doc.mutate().set_attribute(first, attr("data-tooltip"), ":fire:");
    doc.resolve(0.0);
    let p = doc.get_node(first).unwrap().absolute_position(12.0, 15.0);
    doc.refresh_row_hover(p.x, p.y);
    assert_eq!(hits.try_recv().unwrap().as_deref(), Some(":fire:"));
    let next = row(&mut doc, list, "next", "msg grouped arriving", 42);
    doc.mutate().set_attribute(next, attr("data-tooltip"), ":smile:");
    doc.resolve(1.0);
    doc.refresh_row_hover(p.x, p.y);
    assert!(hits.try_recv().unwrap().is_none());
    doc.resolve_animation_frame(1.3);
    doc.refresh_row_hover(p.x, p.y);
    assert_eq!(hits.try_recv().unwrap().as_deref(), Some(":smile:"));
    assert_eq!(doc.get_hover_node_id(), Some(next));
}

#[test]
fn closing_menu_mid_animation_releases_the_node() {
    let (mut doc, body) = document();
    let menu = append(&mut doc, body, "context-menu");
    doc.resolve(1.0);
    assert!(doc.is_animating());
    doc.mutate().remove_and_drop_node(menu);
    doc.resolve(1.02);
    assert!(!doc.is_animating());
}

#[test]
fn pointer_move_between_message_deletion_and_redraw() {
    let (mut doc, body) = document();
    let messages = append(&mut doc, body, "messages");
    let previous = append(&mut doc, messages, "msg");
    let sent = append(&mut doc, messages, "msg arriving");
    append(&mut doc, messages, "messages-end");
    doc.resolve(1.0);
    doc.resolve(1.2);
    let pos = doc.get_node(sent).unwrap().absolute_position(12.0, 3.0);
    assert_eq!(doc.hit(pos.x, pos.y).unwrap().node_id, sent);

    // Windows can deliver CursorMoved after the DOM update but before RedrawRequested.
    doc.mutate().remove_node(sent);
    assert_eq!(doc.hit(pos.x, pos.y).unwrap().node_id, messages);
    doc.mutate().remove_node_if_unparented(sent);
    assert!(doc.get_node(sent).is_none());
    doc.scrollbar_move(pos.x, pos.y);
    assert_eq!(doc.hit(pos.x, pos.y).unwrap().node_id, messages);
    let next = append(&mut doc, messages, "msg arriving");
    assert_eq!(next, sent, "the vacant node ID was reused");
    assert_eq!(doc.hit(pos.x, pos.y).unwrap().node_id, messages);
    doc.resolve(1.3);
    doc.resolve(1.35);
    let pos = doc.get_node(next).unwrap().absolute_position(12.0, 3.0);
    assert_eq!(doc.hit(pos.x, pos.y).unwrap().node_id, next);

    // A second delete can happen while the new message is still animating.
    assert!(doc.is_animating());
    doc.mutate().remove_and_drop_node(next);
    doc.scrollbar_move(pos.x, pos.y);
    doc.set_hover_to(pos.x, pos.y);
    assert_eq!(doc.get_hover_node_id(), Some(messages));
    doc.resolve(1.36);
    let pos = doc.get_node(previous).unwrap().absolute_position(12.0, 3.0);
    assert_eq!(doc.hit(pos.x, pos.y).unwrap().node_id, previous);
}

#[test]
fn removed_inline_text_cannot_target_another_element_before_redraw() {
    let (mut doc, body) = document();
    let message = append(&mut doc, body, "msg-body selectable");
    let span;
    {
        let mut dom = doc.mutate();
        span = dom.create_element(element("span"), vec![]);
        let text = dom.create_text_node("Test");
        dom.append_children(span, &[text]);
        dom.append_children(message, &[span]);
    }
    doc.resolve(1.0);
    let pos = doc.get_node(message).unwrap().absolute_position(3.0, 8.0);
    assert_eq!(doc.hit(pos.x, pos.y).unwrap().node_id, span);
    doc.mutate().remove_and_drop_all_children(message);
    doc.scrollbar_move(pos.x, pos.y);
    assert_eq!(doc.hit(pos.x, pos.y).unwrap().node_id, message);
    let first = append(&mut doc, body, "reaction");
    let second = append(&mut doc, body, "reaction");
    assert!([first, second].contains(&span));
    assert_eq!(doc.hit(pos.x, pos.y).unwrap().node_id, message);
}
