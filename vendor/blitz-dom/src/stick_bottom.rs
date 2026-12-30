//! Sivryn patch: `data-stick-bottom` lists follow new content until scrolled
//! up. Keyed chat rows move from their last displayed positions to the new
//! layout without changing the scroll range or reflowing text on every frame.

use crate::{BaseDocument, Node};
use std::collections::HashMap;
use taffy::Point;

const ENTER: f64 = 0.205;
const CLOSE_GAP: f64 = 0.155;

#[derive(Default)]
pub(crate) struct State(HashMap<usize, List>, Vec<usize>);

struct List {
    channel: String,
    pinned: bool,
    scroll: f32,
    target: String,
    rows: HashMap<String, Row>,
    start: f64,
    duration: f64,
    remaining: f32,
}

struct Row {
    node: usize,
    // The text ends here even if a group header appears or disappears above it.
    content_bottom: f32,
    reactions: Reactions,
    leaving: bool,
    from: f32,
}

#[derive(Default)]
struct Reactions {
    height: f32,
    badges: Vec<Badge>,
}

struct Badge {
    key: String,
    node: usize,
    position: Point<f32>,
    from: Point<f32>,
}

impl Reactions {
    fn measure(doc: &BaseDocument, bar: &Node) -> Self {
        let layout = bar.unrounded_layout;
        let badges = bar
            .children
            .iter()
            .filter_map(|&node| {
                let n = &doc.nodes[node];
                Some(Badge {
                    key: attr(n, "data-badge-key")?.to_owned(),
                    node,
                    position: n.unrounded_layout.location,
                    from: Point::default(),
                })
            })
            .collect();
        Self { height: layout.size.height + layout.margin.top, badges }
    }

    fn changed(&self, old: &Self) -> bool {
        self.height != old.height
            || self.badges.len() != old.badges.len()
            || self.badges.iter().zip(&old.badges).any(|(a, b)| a.key != b.key || a.position != b.position)
    }

    // Positions here are relative to the strip. Its parent already carries
    // the vertical shift shared by the message and all its reactions.
    fn resume(&mut self, old: &Self, remaining: f32, retarget: bool) -> bool {
        let mut moving = false;
        for badge in &mut self.badges {
            let Some(prev) = old.badges.iter().find(|b| b.key == badge.key) else { continue };
            badge.from = if retarget {
                Point {
                    x: prev.position.x + prev.from.x * remaining - badge.position.x,
                    y: prev.position.y + prev.from.y * remaining - badge.position.y,
                }
            } else {
                prev.from
            };
            moving |= badge.from.x.abs() > 0.01 || badge.from.y.abs() > 0.01;
        }
        moving
    }
}

impl Row {
    fn paint_badges(&self, nodes: &mut slab::Slab<Node>, remaining: f32) {
        for badge in &self.reactions.badges {
            if let Some(node) = nodes.get_mut(badge.node)
                && node.flags.is_in_document()
                && attr(node, "data-badge-key") == Some(&badge.key)
            {
                node.motion_offset = Point { x: badge.from.x * remaining, y: badge.from.y * remaining };
            }
        }
    }
}

impl List {
    fn advance(&mut self, now: f64) {
        let t = ((now - self.start) / self.duration).clamp(0.0, 1.0) as f32;
        self.remaining = (1.0 - t).powi(3);
    }
}

fn attr<'a>(node: &'a Node, name: &str) -> Option<&'a str> {
    node.attrs()?.iter().find(|a| &*a.name.local == name).map(|a| a.value.as_str())
}

impl State {
    pub(crate) fn is_moving(&self) -> bool {
        self.0.values().any(|list| list.remaining > 0.0)
    }

    pub(crate) fn frame_presented(&mut self, frame_start: f64, presented: f64) {
        for list in self.0.values_mut() {
            if list.start == frame_start && list.remaining == 1.0 {
                list.start = presented;
            }
        }
    }
}

// Chat rows contain static content, inline text and SVG controls. Keep the
// constructed boxes and Taffy caches of unchanged rows. Taffy still measures
// them again if the parent supplies different constraints (e.g. on resize).
pub(crate) fn can_reuse_row(doc: &BaseDocument, node: &Node) -> bool {
    fn clean(doc: &BaseDocument, node: &Node) -> bool {
        node.stylo_element_data.borrow().as_ref().is_none_or(|data| data.damage.is_empty())
            && node.children.iter().all(|&id| clean(doc, &doc.nodes[id]))
    }
    attr(node, "data-row-key").is_some() && node.layout_children.borrow().is_some() && clean(doc, node)
}

// Sivryn patch: notify a virtualized list after native wheel or scrollbar
// movement. Dioxus Native does not dispatch a DOM scroll event here.
type ScrollHandler = Box<dyn Fn(f32, f32, f32)>;
thread_local! {
    static WATCHERS: std::cell::RefCell<std::collections::HashMap<String, ScrollHandler>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
}

pub fn watch_scroll(id: String, handler: impl Fn(f32, f32, f32) + 'static) {
    WATCHERS.with(|listeners| listeners.borrow_mut().insert(id, Box::new(handler)));
}

pub fn unwatch_scroll(id: &str) {
    WATCHERS.with(|listeners| listeners.borrow_mut().remove(id));
}

// Sivryn patch: Dioxus Native does not implement intersection events.
// Reuse the layout walk below and only revisit watched boxes on scroll.
type VisibilityHandler = Box<dyn Fn(bool)>;
thread_local! {
    static VISIBILITY: std::cell::RefCell<HashMap<String, VisibilityHandler>> =
        std::cell::RefCell::new(HashMap::new());
}

pub fn watch_visibility(id: String, handler: impl Fn(bool) + 'static) {
    VISIBILITY.with(|listeners| listeners.borrow_mut().insert(id, Box::new(handler)));
}

pub fn unwatch_visibility(id: &str) {
    VISIBILITY.with(|listeners| listeners.borrow_mut().remove(id));
}

fn vertically_visible<'a>(doc: &'a BaseDocument, mut node: &'a Node) -> bool {
    use style::values::computed::Overflow;

    // Use final layout positions so short arrival animations don't trigger
    // extra downloads. Intersect with each enclosing scrollport.
    let mut top = 0.0;
    let mut bottom = node.final_layout.size.height;
    while let Some(parent) = node.layout_parent.get() {
        let Some(container) = doc.nodes.get(parent) else { return false };
        let offset = node.final_layout.location.y - container.scroll_offset.y as f32;
        top += offset;
        bottom += offset;
        if container.primary_styles().is_some_and(|s| s.clone_overflow_y() != Overflow::Visible) {
            top = top.max(0.0);
            bottom = bottom.min(container.final_layout.size.height);
            if top >= bottom {
                return false;
            }
        }
        node = container;
    }
    let y = doc.viewport_scroll().y as f32;
    bottom > y && top < y + doc.viewport.window_size.1 as f32 / doc.viewport.scale()
}

fn notify_visibility(doc: &BaseDocument) {
    VISIBILITY.with(|listeners| {
        let listeners = listeners.borrow();
        for &idx in &doc.sticky.1 {
            let Some(node) = doc.nodes.get(idx) else { continue };
            let Some(id) = attr(node, "data-visibility-watch") else { continue };
            if let Some(notify) = listeners.get(id) {
                let size = node.final_layout.size;
                notify(size.width > 0.0 && size.height > 0.0 && vertically_visible(doc, node));
            }
        }
    });
}

pub(crate) fn after_scroll(doc: &mut BaseDocument, node: usize) {
    notify_visibility(doc);
    let n = &doc.nodes[node];
    if let Some(id) = attr(n, "data-scroll-watch") {
        WATCHERS.with(|listeners| {
            if let Some(notify) = listeners.borrow().get(id) {
                notify(n.scroll_offset.y as f32, n.final_layout.size.height, n.final_layout.scroll_height());
            }
        });
    }
    let Some(list) = doc.sticky.0.get_mut(&node) else { return };
    let n = &doc.nodes[node];
    list.scroll = n.scroll_offset.y as f32;
    list.pinned = list.scroll >= n.final_layout.scroll_height() - 2.0;
}

impl BaseDocument {
    pub fn rows_are_moving(&self) -> bool {
        self.sticky.is_moving()
    }

    /// A stationary cursor doesn't generate a pointer event when a different
    /// message moves underneath it. Recheck once at rest, without sending a
    /// synthetic mouse move to application drag handlers on every frame.
    pub fn refresh_row_hover(&mut self, x: f32, y: f32) {
        let scroll = self.viewport_scroll();
        let zoom = self.viewport.zoom();
        let (x, y) = (x + scroll.x as f32 / zoom, y + scroll.y as f32 / zoom);
        let inside = self.sticky.0.keys().any(|&id| {
            let Some(node) = self.nodes.get(id) else { return false };
            let pos = node.absolute_position(node.scroll_offset.x as f32, node.scroll_offset.y as f32);
            let size = node.final_layout.size;
            (pos.x..pos.x + size.width).contains(&x) && (pos.y..pos.y + size.height).contains(&y)
        });
        if !inside {
            return;
        }
        if self.rows_are_moving() {
            crate::hover::clear();
        } else {
            let hit = crate::hover::pointer_move(self, x, y, blitz_traits::events::MouseEventButtons::None);
            self.set_hover_node(hit);
        }
    }
}

/// The last frame's offsets are also the starting point for a burst of messages.
pub(crate) fn tick(doc: &mut BaseDocument, now: f64) {
    for list in doc.sticky.0.values_mut().filter(|l| l.remaining > 0.0) {
        list.advance(now);
        for (key, row) in &list.rows {
            row.paint_badges(&mut doc.nodes, list.remaining);
            if row.from == 0.0 {
                continue;
            }
            // A mutation can detach a row or reuse its slot before the next layout.
            if let Some(node) = doc.nodes.get_mut(row.node)
                && node.flags.is_in_document()
                && attr(node, "data-row-key") == Some(key.as_str())
            {
                node.motion_offset.y = row.from * list.remaining;
            }
        }
    }
}

pub(crate) fn apply(doc: &mut BaseDocument, now: f64) {
    let mut previous = std::mem::take(&mut doc.sticky.0);
    let mut watched = std::mem::take(&mut doc.sticky.1);
    watched.clear();
    let watching = VISIBILITY.with(|listeners| !listeners.borrow().is_empty());
    let mut bars = HashMap::new();
    let lists: Vec<_> = doc
        .nodes
        .iter()
        .filter_map(|(id, n)| {
            if !n.flags.is_in_document() {
                return None;
            }
            if watching && attr(n, "data-visibility-watch").is_some() {
                watched.push(id);
            }
            if let Some(key) = attr(n, "data-reactions") {
                bars.insert(key.to_owned(), Reactions::measure(doc, n));
            }
            Some((id, attr(n, "data-stick-bottom")?.to_owned()))
        })
        .collect();
    for (id, channel) in lists {
        let old = previous.remove(&id).filter(|l| l.channel == channel);
        let container = &doc.nodes[id];
        let mut rows = HashMap::with_capacity(container.children.len());
        let mut order = Vec::with_capacity(container.children.len());
        let mut inserted = false;
        let mut reactions_changed = false;
        for &child in &container.children {
            let node = &doc.nodes[child];
            let Some(key) = attr(node, "data-row-key") else { continue };
            let classes = attr(node, "class").unwrap_or_default();
            let has = |name| classes.split_ascii_whitespace().any(|class| class == name);
            inserted |= has("arriving") && old.as_ref().is_some_and(|l| !l.rows.contains_key(key));
            let layout = node.unrounded_layout;
            let reactions = bars.remove(key).unwrap_or_default();
            if let Some(prev) = old.as_ref().and_then(|list| list.rows.get(key)) {
                reactions_changed |= reactions.changed(&prev.reactions);
            }
            order.push(key);
            rows.insert(
                key.to_owned(),
                Row {
                    node: child,
                    // Anchor the message body above the reaction strip. The
                    // first badge and each additional wrapped line change its height.
                    content_bottom: layout.location.y + layout.size.height - layout.padding.bottom - reactions.height,
                    reactions,
                    leaving: has("leaving"),
                    from: 0.0,
                },
            );
        }
        let removed =
            old.as_ref().is_some_and(|list| list.rows.iter().any(|(key, row)| row.leaving && !rows.contains_key(key)));
        let bottom = container.final_layout.scroll_height().max(0.0);
        let target = attr(container, "data-scroll-to").unwrap_or_default().to_owned();
        let follow = attr(container, "data-follow") != Some("off");
        let pinned = follow && old.as_ref().is_none_or(|l| l.pinned);
        let mut scroll = if pinned { bottom } else { container.scroll_offset.y as f32 };
        if !pinned
            && (removed || reactions_changed || old.as_ref().is_some_and(|l| l.rows.len()!=rows.len() || order.first().is_some_and(|k| !l.rows.contains_key(*k))))
            && let Some(old) = &old
        {
            // Keep the text being read in place when a row above it disappears.
            if let Some((before, after)) = order.iter().find_map(|&key| {
                let row = old.rows.get(key)?;
                (row.content_bottom + row.reactions.height > old.scroll).then(|| (row, &rows[key]))
            }) {
                scroll = old.scroll + after.content_bottom - before.content_bottom;
            }
        }
        if old.is_none() && let Some(y) = attr(container, "data-restore").and_then(|v|v.parse::<f32>().ok()) {
            scroll = y;
        }
        if !target.is_empty() && old.as_ref().is_none_or(|l|l.target!=target) {
            if target == "end" {
                scroll = bottom;
            } else if let Some(row) = rows.get(&target) {
                scroll = doc.nodes[row.node].unrounded_layout.location.y - container.final_layout.size.height * 0.3;
            }
        }
        scroll = scroll.clamp(0.0, bottom);
        let mut list = List {
            channel,
            target,
            pinned: follow && scroll >= bottom - 2.0,
            scroll,
            rows,
            start: now,
            duration: (if inserted { ENTER } else { CLOSE_GAP }) * match attr(container,"data-motion").and_then(|v|v.parse::<u8>().ok()){
                Some(0)=>0.001,Some(speed)=>100.0/f64::from(speed),None=>1.0,
            },
            remaining: 0.0,
        };
        if let Some(old) = old {
            if inserted || removed || reactions_changed {
                // Invert the layout change in viewport coordinates. A new row
                // follows the preceding one so they never draw over each other.
                let mut shift = 0.0;
                for key in order {
                    let row = list.rows.get_mut(key).unwrap();
                    if let Some(prev) = old.rows.get(key) {
                        let displayed = prev.content_bottom - old.scroll + prev.from * old.remaining;
                        shift = displayed - (row.content_bottom - scroll);
                        if row.reactions.resume(&prev.reactions, old.remaining, true) {
                            list.remaining = 1.0;
                        }
                    }
                    if shift.abs() > 0.01 {
                        row.from = shift;
                        list.remaining = 1.0;
                    }
                }
            } else if old.remaining > 0.0 {
                // Unrelated redraws (hover, typing) must not restart a slide.
                list.start = old.start;
                list.duration = old.duration;
                list.advance(now);
                for (key, row) in &mut list.rows {
                    if let Some(prev) = old.rows.get(key) {
                        row.from = prev.from;
                        row.reactions.resume(&prev.reactions, old.remaining, false);
                    }
                }
            }
        }
        doc.nodes[id].scroll_offset.y = scroll as f64;
        for row in list.rows.values() {
            doc.nodes[row.node].motion_offset.y = row.from * list.remaining;
            row.paint_badges(&mut doc.nodes, list.remaining);
        }
        doc.sticky.0.insert(id, list);
    }
    doc.sticky.1 = watched;
    notify_visibility(doc);
}
