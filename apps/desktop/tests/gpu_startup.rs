//! Exercise startup before the first frame. CI runs the device-independent case.
#![cfg(windows)]

use std::{fs, process::Command};

#[test]
fn failed_probe_records_gpu_error_without_touching_the_app_log() {
    let root = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("gpu-test-{}", std::process::id()));
    let logs = root.join("Sivryn");
    fs::create_dir_all(&logs).unwrap();
    fs::write(logs.join("sivryn.log"), "active session").unwrap();
    fs::write(logs.join("gpu-test.log"), "previous probe").unwrap();

    // Browser WebGPU cannot provide a native Windows surface.
    let output = Command::new(env!("CARGO_BIN_EXE_sivryn-desktop"))
        .args(["--gpu-test", "sivryn://join/example.test/secret-invite"])
        .env("LOCALAPPDATA", &root)
        .env("WGPU_BACKEND", "webgpu")
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert_eq!(fs::read_to_string(logs.join("sivryn.log")).unwrap(), "active session");
    assert_eq!(fs::read_to_string(logs.join("gpu-test.old.log")).unwrap(), "previous probe");
    let probe = fs::read_to_string(logs.join("gpu-test.log")).unwrap();
    assert!(probe.contains("initializing graphics backends") && probe.contains("start failed"), "{probe}");
    assert!(!probe.contains("secret-invite") && !probe.contains("first window frame presented"));
    let crash = fs::read_to_string(logs.join("crash.log")).unwrap();
    assert!(crash.contains("gpu_test true, first_frame_presented false"));

    for file in ["sivryn.log", "gpu-test.log", "gpu-test.old.log", "crash.log"] {
        fs::remove_file(logs.join(file)).unwrap();
    }
    fs::remove_dir(logs).unwrap();
    fs::remove_dir(root).unwrap();
}

#[test]
#[ignore = "requires a Windows desktop with DX12 and no WGPU overrides"]
fn automatic_selection_retries_a_missing_backend_and_reuses_dx12() {
    use std::sync::Arc;
    use wgpu_context::{SurfaceRendererConfiguration, WGPUContext};
    use winit::event_loop::EventLoop;
    use winit::platform::windows::EventLoopBuilderExtWindows;
    use winit::window::Window;

    let event_loop = EventLoop::builder().with_any_thread(true).build().unwrap();
    #[allow(deprecated)] // No event pump needed to test surface creation on Windows.
    let window = Arc::new(event_loop.create_window(Window::default_attributes().with_visible(false)).unwrap());
    let config = SurfaceRendererConfiguration {
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        formats: vec![wgpu::TextureFormat::Bgra8Unorm, wgpu::TextureFormat::Rgba8Unorm],
        width: 128,
        height: 128,
        present_mode: wgpu::PresentMode::AutoVsync,
        desired_maximum_frame_latency: 2,
        alpha_mode: wgpu::CompositeAlphaMode::Auto,
        view_formats: vec![],
    };
    let mut context = WGPUContext::for_window(None, None);
    assert!(context.instance.enumerate_adapters(wgpu::Backends::DX12).is_empty());
    // Simulate a missing Vulkan driver without modifying the host or depending
    // on whether the Vulkan loader accepts environment overrides.
    context.instance =
        wgpu::Instance::new(&wgpu::InstanceDescriptor { backends: wgpu::Backends::empty(), ..Default::default() });
    let mut previous = None;
    for _ in 0..2 {
        let surface = futures::executor::block_on(context.create_window_surface(window.clone(), config.clone(), None))
            .expect("DX12 fallback");
        assert_eq!(surface.device_handle.adapter.get_info().backend, wgpu::Backend::Dx12);
        if let Some(device) = previous.replace(surface.device().clone()) {
            assert_eq!(surface.device(), &device);
        }
    }
}
