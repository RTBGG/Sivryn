//! Independent, resizable Win32 receiver. No second decoder or subscription.
use crate::video::VideoFeed;
use std::{
    ffi::c_void,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicI32, Ordering},
    },
    thread,
    time::Duration,
};

unsafe extern "C" {
    fn sivryn_pip_create(volume: i32, hidden: bool) -> *mut c_void;
    fn sivryn_pip_step(window: *mut c_void, pixels: *const u8, w: i32, h: i32, changed: bool, volume: i32) -> i32;
    fn sivryn_pip_destroy(window: *mut c_void);
    #[cfg(test)]
    fn sivryn_pip_probe() -> bool;
}

#[derive(Default)]
struct Control {
    stop: AtomicBool,
    incoming: AtomicI32,
    outgoing: AtomicI32,
}

pub struct Player {
    control: Arc<Control>,
    worker: thread::JoinHandle<()>,
}

impl Player {
    pub fn open(feed: &VideoFeed, mut volume: i32) -> std::io::Result<Self> {
        let control =
            Arc::new(Control { incoming: AtomicI32::new(-1), outgoing: AtomicI32::new(-1), ..Default::default() });
        let c = control.clone();
        let mut frames = feed.frames.clone();
        let worker = thread::Builder::new().name("stream-window".into()).spawn(move || {
            // SAFETY: all window operations run on the creating thread. No pointer
            // escapes the synchronous paint call, even during a modal resize.
            let window = unsafe { sivryn_pip_create(volume, false) };
            if window.is_null() {
                tracing::warn!("could not create player");
                return;
            }
            let mut first = true;
            while !c.stop.load(Ordering::Acquire) {
                if frames.has_changed().is_err() {
                    break;
                }
                let (changed, frame) = {
                    let snapshot = frames.borrow_and_update();
                    (snapshot.has_changed(), snapshot.clone())
                };
                let (data, w, h) = frame
                    .as_ref()
                    .filter(|f| {
                        f.width <= 16384
                            && f.height <= 16384
                            && f.data.len() == f.width as usize * f.height as usize * 4
                    })
                    .map(|f| (f.data.as_ptr(), f.width as i32, f.height as i32))
                    .unwrap_or((std::ptr::null(), 0, 0));
                let sync = c.incoming.swap(-1, Ordering::AcqRel);
                if sync >= 0 {
                    volume = sync;
                }
                let next = unsafe { sivryn_pip_step(window, data, w, h, first || changed, sync) };
                if next < 0 {
                    break;
                }
                if next != volume {
                    volume = next;
                    c.outgoing.store(next, Ordering::Release);
                }
                first = false;
                thread::sleep(Duration::from_millis(8));
            }
            unsafe { sivryn_pip_destroy(window) };
        })?;
        Ok(Self { worker, control })
    }
    pub fn closed(&self) -> bool {
        self.worker.is_finished()
    }
    pub fn volume(&self, current: i32) -> Option<i32> {
        let change = self.control.outgoing.swap(-1, Ordering::AcqRel);
        if change >= 0 {
            return Some(change);
        }
        self.control.incoming.store(current, Ordering::Release);
        None
    }
}
impl Drop for Player {
    fn drop(&mut self) {
        self.control.stop.store(true, Ordering::Release);
    }
}
#[test]
fn native_player_controls() {
    assert!(unsafe { sivryn_pip_probe() });
}
