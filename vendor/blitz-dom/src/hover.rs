//! Sivryn patch: expose the text under the pointer without changing layout,
//! selection or event targets. An explicit tooltip takes priority over text.

use crate::{BaseDocument, Node, local_name};
use blitz_traits::events::{HitResult, MouseEventButtons};
use parley::Cluster;
use std::cell::RefCell;

pub enum Target<'a> {
    Tooltip(&'a str),
    Text { text: &'a str, byte: usize },
}

pub struct Hover<'a> {
    pub target: Target<'a>,
    pub x: f32,
    /// Vertical bounds of the control or text line, in CSS pixels.
    pub top: f32,
    pub bottom: f32,
    pub width: f32,
    pub height: f32,
}

pub(crate) struct TextHit<'a> {
    pub text: &'a str,
    pub byte: usize,
    pub above: f32,
    pub below: f32,
}

type Handler = Box<dyn Fn(Option<Hover<'_>>) + Send + Sync>;
// The handler belongs to the event loop on this UI thread. A different
// document being laid out on a worker must never clear the active tooltip.
thread_local! {
    static HANDLER: RefCell<Option<Handler>> = const { RefCell::new(None) };
}

pub fn set_handler(handler: impl Fn(Option<Hover<'_>>) + Send + Sync + 'static) {
    HANDLER.with_borrow_mut(|current| *current=Some(Box::new(handler)));
}

pub fn clear() {
    HANDLER.with_borrow(|h|if let Some(handler)=h {handler(None);});
}

fn input_text<'a>(node: &'a Node, hit: &HitResult, scale: f32) -> Option<TextHit<'a>> {
    let element = node.element_data()?;
    let input = element.text_input_data()?;
    if element.attr(local_name!("type")).is_some_and(|kind| kind.eq_ignore_ascii_case("password")) {
        return None;
    }
    let bounds = node.final_layout;
    let x = (hit.x - bounds.padding.left - bounds.border.left) * scale;
    let y = (hit.y - bounds.padding.top - bounds.border.top) * scale;
    let (cluster, _) = Cluster::from_point(input.editor.try_layout()?, x, y)?;
    let line = cluster.line();
    let m = line.metrics();
    if y < m.min_coord || y > m.max_coord || x < m.offset || x > m.offset + m.advance {
        return None;
    }
    Some(TextHit {
        text: input.editor.raw_text(),
        byte: cluster.text_range().start,
        above: (y - m.min_coord) / scale,
        below: (m.max_coord - y) / scale,
    })
}

fn target<'a>(doc: &'a BaseDocument, hit: &HitResult, text: Option<TextHit<'a>>, x: f32, y: f32) -> Option<Hover<'a>> {
    let node = doc.get_node(hit.node_id)?;
    let viewport = doc.viewport();
    let scale = viewport.scale();
    let at = |target, top, bottom| Hover {
        target,
        x,
        top,
        bottom,
        width: viewport.window_size.0 as f32 / scale,
        height: viewport.window_size.1 as f32 / scale,
    };
    let mut current = Some(node);
    while let Some(n) = current {
        if let Some(el) = n.element_data()
            && let Some(attr) = el.attrs().iter().find(|a| &*a.name.local == "data-tooltip")
        {
            let top = n.absolute_position(0.0, n.scroll_offset.y as f32).y;
            return Some(at(Target::Tooltip(&attr.value), top, top + n.final_layout.size.height));
        }
        current = n.parent.and_then(|id| doc.get_node(id));
    }
    let t = text.or_else(|| input_text(node, hit, scale))?;
    Some(at(Target::Text { text: t.text, byte: t.byte }, y - t.above, y + t.below))
}

pub(crate) fn pointer_move(doc: &BaseDocument, x: f32, y: f32, buttons: MouseEventButtons) -> Option<usize> {
    let (hit, text) = doc.try_root_element()?.hit_with_text(x, y).unzip();
    HANDLER.with_borrow(|h|if let Some(handler)=h {
        handler(if buttons == MouseEventButtons::None {
            hit.as_ref().and_then(|h| target(doc, h, text.flatten(), x, y))
        } else {
            None
        });
    });
    hit.map(|hit| hit.node_id)
}
