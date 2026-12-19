//! Sivryn patch: notify the UI once a marked element's opacity transition finishes.
//! The UI and document run on the same thread. Drop the subscription if the
//! view disappears or the window stops drawing.

use crate::Node;
use std::cell::RefCell;
use std::collections::HashMap;

thread_local! {
    static HANDLERS: RefCell<HashMap<String, Box<dyn FnOnce()>>> = RefCell::default();
}

pub struct Subscription(String);

impl Drop for Subscription {
    fn drop(&mut self) {
        HANDLERS.with_borrow_mut(|handlers| handlers.remove(&self.0));
    }
}

#[must_use]
pub fn subscribe(key: String, callback: impl FnOnce() + 'static) -> Subscription {
    HANDLERS.with_borrow_mut(|handlers| handlers.insert(key.clone(), Box::new(callback)));
    Subscription(key)
}

pub(crate) fn notify(node: &Node) {
    let Some(key) = node.attrs().and_then(|attrs| attrs.iter().find(|a| &*a.name.local == "data-animation-end")) else {
        return;
    };
    if let Some(callback) = HANDLERS.with_borrow_mut(|handlers| handlers.remove(&key.value)) {
        callback();
    }
}
