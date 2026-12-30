//! `--gpu-test` exercises the desktop renderer in a hidden window. It does
//! not open accounts, start the tray, or signal an already running client.

use std::sync::Arc;

use anyrender::WindowRenderer;
use dioxus_native::DioxusNativeWindowRenderer;
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::window::{Window, WindowId};

// Native chat tests and the shader readback test create separate WGPU
// instances. Overlapping creation and teardown can crash the Windows
// Vulkan loader. Production uses a single UI renderer.
#[cfg(test)]
pub(crate) static RENDERER: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct Probe(DioxusNativeWindowRenderer);

impl ApplicationHandler for Probe {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        let attributes = Window::default_attributes()
            .with_title("Sivryn GPU test")
            .with_visible(false)
            .with_inner_size(winit::dpi::PhysicalSize::new(1280, 800));
        let window = Arc::new(event_loop.create_window(attributes).expect("GPU test window"));
        let size = window.inner_size();
        self.0.resume(window, size.width, size.height);
        self.0.render(|_| {});
        self.0.suspend();
        event_loop.exit();
    }

    fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, _: WindowEvent) {}
}

pub fn run() {
    tracing::info!("starting graphics test");
    let event_loop = EventLoop::new().expect("GPU test event loop");
    let mut probe = Probe(DioxusNativeWindowRenderer::new());
    event_loop.run_app(&mut probe).expect("GPU test event loop failed");
    assert!(wgpu_context::first_frame_presented(), "GPU test ended before the first frame");
    tracing::info!("graphics test passed");
}
