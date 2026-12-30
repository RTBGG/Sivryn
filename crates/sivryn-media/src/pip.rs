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
            let mut converted = None;
            while !c.stop.load(Ordering::Acquire) {
                if frames.has_changed().is_err() {
                    break;
                }
                let (changed, frame) = {
                    let snapshot = frames.borrow_and_update();
                    (snapshot.has_changed(), snapshot.clone())
                };
                if changed || first {
                    converted = frame.as_ref().filter(|f| f.packed_i420).map(|f| f.rgba().into_owned());
                }
                let (data, w, h) = frame
                    .as_ref()
                    .filter(|f| {
                        f.width <= 16384
                            && f.height <= 16384
                            && converted.as_deref().unwrap_or(&f.data).len() == f.width as usize * f.height as usize * 4
                    })
                    .map(|f| (converted.as_deref().unwrap_or(&f.data).as_ptr(), f.width as i32, f.height as i32))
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

unsafe extern "C" {
    fn sivryn_overlay(window: *mut c_void, text: *const u16, corner: i32, scale: i32, alpha: i32) -> *mut c_void;
    fn sivryn_minimized(id: u64) -> bool;
    fn sivryn_app(id: u64, out: *mut u16) -> bool;
}
pub fn minimized(id: u64) -> bool {
    unsafe { sivryn_minimized(id) }
}
pub fn app_name(id: u64) -> Option<String> {
    let mut name = [0u16; 260];
    if !unsafe { sivryn_app(id, name.as_mut_ptr()) } {
        return None;
    }
    Some(String::from_utf16_lossy(&name[..name.iter().position(|v| *v == 0)?]).to_lowercase())
}
#[derive(Default)]
pub struct Overlay(*mut c_void);
impl Overlay {
    pub fn show(&mut self, text: &str, corner: u8, scale: u8, alpha: u8) {
        let wide: Vec<_> = text.encode_utf16().chain([0]).collect();
        // The window and the thread-affine handle stay on the main event loop.
        self.0 = unsafe {
            sivryn_overlay(
                self.0,
                wide.as_ptr(),
                corner.into(),
                scale.clamp(70, 175).into(),
                alpha.clamp(20, 100).into(),
            )
        };
    }
}
impl Drop for Overlay {
    fn drop(&mut self) {
        self.show("", 0, 0, 0);
    }
}
#[test]
fn overlay_lifetime() {
    let mut p = Overlay::default();
    p.show("+Alice", 0, 100, 75);
    assert!(!p.0.is_null());
    p.show("", 0, 0, 0);
    assert!(p.0.is_null());
}
