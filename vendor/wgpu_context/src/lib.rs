// Copyright 2022 the Vello Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Simple helpers for managing wgpu state and surfaces.

use wgpu::{Adapter, Device, Features, Instance, Limits, MemoryHints, Queue, Surface, SurfaceTarget};

mod buffer_renderer;
mod error;
mod surface_renderer;
pub mod performance;
mod util;

pub use buffer_renderer::{BufferRenderer, BufferRendererConfig};
pub use error::WgpuContextError;
pub use surface_renderer::first_frame_presented;
pub use surface_renderer::{SurfaceRenderer, SurfaceRendererConfiguration, TextureConfiguration};
pub use util::block_on_wgpu;

/// A wgpu `Device`, it's associated `Queue`, and the `Adapter` and `Instance` used to create them
#[derive(Clone, Debug)]
pub struct DeviceHandle {
    pub instance: Instance,
    pub adapter: Adapter,
    pub device: Device,
    pub queue: Queue,
}

/// Simple render context that maintains wgpu state for rendering the pipeline.
pub struct WGPUContext {
    /// A WGPU `Instance`. This only needs to be created once per application.
    pub instance: Instance,
    /// A pool of already-created devices so that we can avoid recreating devices
    /// when we already have a suitable one available
    pub device_pool: Vec<DeviceHandle>,

    // Config
    extra_features: Option<Features>,
    override_limits: Option<Limits>,
    #[cfg(windows)]
    try_dx12: bool,
}

impl Default for WGPUContext {
    fn default() -> Self {
        Self::new()
    }
}

impl WGPUContext {
    pub fn new() -> Self {
        Self::with_features_and_limits(None, None)
    }

    pub fn with_features_and_limits(extra_features: Option<Features>, override_limits: Option<Limits>) -> Self {
        // Sivryn patch: a native driver can fail inside Instance::new.
        let backends = wgpu::Backends::from_env().unwrap_or_else(|| {
            if cfg!(windows) {
                // Vello compiles shaders concurrently. The Windows GL driver
                // can time out locking its single context during startup.
                wgpu::Backends::VULKAN | wgpu::Backends::DX12
            } else {
                wgpu::Backends::default()
            }
        });
        Self::with_backends(extra_features, override_limits, backends)
    }

    // Sivryn patch: wgpu enumerates adapters on *every* enabled backend,
    // including DX12 even when the first Vulkan adapter wins. Keep combined
    // selection for explicit GPU preferences and for offscreen renderers.
    pub fn for_window(extra_features: Option<Features>, override_limits: Option<Limits>) -> Self {
        #[cfg(windows)]
        if wgpu::Backends::from_env().is_none()
            && wgpu::PowerPreference::from_env().is_none()
            && std::env::var_os("WGPU_ADAPTER_NAME").is_none_or(|name| name.is_empty())
        {
            let mut context = Self::with_backends(extra_features, override_limits, wgpu::Backends::VULKAN);
            context.try_dx12 = true;
            return context;
        }
        Self::with_features_and_limits(extra_features, override_limits)
    }

    fn with_backends(
        extra_features: Option<Features>,
        override_limits: Option<Limits>,
        backends: wgpu::Backends,
    ) -> Self {
        tracing::info!(?backends, "initializing graphics backends");
        Self {
            instance: Instance::new(&wgpu::InstanceDescriptor {
                backends,
                flags: wgpu::InstanceFlags::from_build_config().with_env(),
                backend_options: wgpu::BackendOptions::from_env_or_default(),
                memory_budget_thresholds: wgpu::MemoryBudgetThresholds::default(),
            }),
            device_pool: Vec::new(),
            extra_features,
            override_limits,
            #[cfg(windows)]
            try_dx12: false,
        }
    }

    // Sivryn patch: retry with a new instance and surface. The original
    // surface belongs to its instance and cannot be reused with the other API.
    pub async fn create_window_surface<'w>(
        &mut self,
        window: impl Into<SurfaceTarget<'w>> + Clone,
        config: SurfaceRendererConfiguration,
        texture: Option<TextureConfiguration>,
    ) -> Result<SurfaceRenderer<'w>, WgpuContextError> {
        #[cfg(windows)]
        if self.try_dx12 {
            match self.create_surface(window.clone(), config.clone(), texture.clone()).await {
                Ok(renderer) => return Ok(renderer),
                Err(error) => tracing::warn!(?error, "Vulkan window setup failed, trying DX12"),
            }
            let mut fallback = Self::with_backends(self.extra_features, self.override_limits.clone(), wgpu::Backends::DX12);
            let renderer = fallback.create_surface(window, config, texture).await?;
            *self = fallback;
            return Ok(renderer);
        }
        self.create_surface(window, config, texture).await
    }

    /// Creates a new surface for the specified window and dimensions.
    pub async fn create_surface<'w>(
        &mut self,
        window: impl Into<SurfaceTarget<'w>>,
        surface_config: SurfaceRendererConfiguration,
        intermediate_texture_config: Option<TextureConfiguration>,
    ) -> Result<SurfaceRenderer<'w>, WgpuContextError> {
        // Sivryn patch: preserve the actual error, including the failing backend.
        tracing::info!(width = surface_config.width, height = surface_config.height, "creating window surface");
        let surface = self.instance.create_surface(window.into())?;

        #[cfg(windows)]
        let dev_id = self.surface_device(&surface, &surface_config).await?;
        #[cfg(not(windows))]
        let dev_id = self.find_or_create_device(Some(&surface)).await?;
        let device_handle = self.device_pool[dev_id].clone();

        let renderer =
            SurfaceRenderer::new(surface, surface_config, intermediate_texture_config, device_handle, dev_id).await?;
        tracing::info!(format = ?renderer.config.format, "surface configured, initializing renderer");
        Ok(renderer)
    }

    /// Creates a new `BufferRenderer` for the specified dimensions.
    pub async fn create_buffer_renderer(
        &mut self,
        config: BufferRendererConfig,
    ) -> Result<BufferRenderer, WgpuContextError> {
        // Find or create a suitable device for rendering to the surface
        let dev_id = self.find_or_create_device(None).await.or(Err(WgpuContextError::NoCompatibleDevice))?;
        let device_handle = self.device_pool[dev_id].clone();

        Ok(BufferRenderer::new(config, device_handle, dev_id))
    }

    /// Finds or creates a compatible device handle id.
    pub async fn find_or_create_device(
        &mut self,
        compatible_surface: Option<&Surface<'_>>,
    ) -> Result<usize, WgpuContextError> {
        match self.find_existing_device(compatible_surface) {
            Some(device_id) => Ok(device_id),
            None => self.create_device(compatible_surface).await,
        }
    }

    /// Finds or creates a compatible device handle id.
    fn find_existing_device(&self, compatible_surface: Option<&Surface<'_>>) -> Option<usize> {
        match compatible_surface {
            Some(s) => {
                self.device_pool.iter().enumerate().find(|(_, d)| d.adapter.is_surface_supported(s)).map(|(i, _)| i)
            }
            None => (!self.device_pool.is_empty()).then_some(0),
        }
    }

    /// Creates a compatible device handle id.
    async fn create_device(&mut self, compatible_surface: Option<&Surface<'_>>) -> Result<usize, WgpuContextError> {
        let adapter = wgpu::util::initialize_adapter_from_env_or_default(&self.instance, compatible_surface).await?;
        self.open_device(adapter).await
    }

    // Sivryn patch: try another surface-compatible GPU or backend if the
    // preferred device cannot be opened, e.g. on switchable graphics.
    #[cfg(windows)]
    async fn surface_device(
        &mut self,
        surface: &Surface<'_>,
        config: &SurfaceRendererConfiguration,
    ) -> Result<usize, WgpuContextError> {
        if let Some(id) = self.find_existing_device(Some(surface)) {
            return Ok(id);
        }

        let power_preference = wgpu::PowerPreference::from_env().unwrap_or_default();
        let name = std::env::var("WGPU_ADAPTER_NAME").unwrap_or_default().to_lowercase();
        tracing::info!(?power_preference, name_override = !name.is_empty(), "selecting graphics adapter");
        // wgpu's environment helper panics if a named adapter is no longer
        // available, e.g. after unplugging a dock. Prefer it when present.
        let named = if name.is_empty() {
            None
        } else {
            let mut selected = None;
            for adapter in self.instance.enumerate_adapters(wgpu::Backends::all()) {
                let info = adapter.get_info();
                tracing::info!(?info, "available graphics adapter");
                if selected.is_none()
                    && info.name.to_lowercase().contains(&name)
                    && adapter.is_surface_supported(surface)
                {
                    selected = Some(adapter);
                }
            }
            if selected.is_none() {
                tracing::warn!("requested graphics adapter unavailable, using automatic selection");
            }
            selected
        };
        let preferred = match named {
            Some(adapter) => adapter,
            None => {
                self.instance
                    .request_adapter(&wgpu::RequestAdapterOptions {
                        power_preference,
                        compatible_surface: Some(surface),
                        force_fallback_adapter: false,
                    })
                    .await?
            }
        };
        let first = preferred.get_info();
        let mut last_error = match self.try_surface_device(preferred, surface, config).await {
            Ok(id) => return Ok(id),
            Err(error) => error,
        };
        tracing::warn!(?last_error, "preferred graphics adapter failed, looking for alternatives");
        for adapter in self.instance.enumerate_adapters(wgpu::Backends::all()) {
            if adapter.get_info() == first || !adapter.is_surface_supported(surface) {
                continue;
            }
            match self.try_surface_device(adapter, surface, config).await {
                Ok(id) => return Ok(id),
                Err(error) => {
                    tracing::warn!(?error, "alternative graphics adapter failed");
                    last_error = error;
                }
            }
        }
        Err(last_error)
    }

    #[cfg(windows)]
    async fn try_surface_device(
        &mut self,
        adapter: Adapter,
        surface: &Surface<'_>,
        config: &SurfaceRendererConfiguration,
    ) -> Result<usize, WgpuContextError> {
        let info = adapter.get_info();
        tracing::info!(?info, "checking graphics adapter");
        if info.backend == wgpu::Backend::Gl {
            tracing::warn!("skipping OpenGL due to Windows shader initialization lock timeouts");
            return Err(WgpuContextError::NoCompatibleDevice);
        }
        let formats = surface.get_capabilities(&adapter).formats;
        if !formats.iter().any(|f| config.formats.contains(f)) {
            tracing::warn!(?formats, "incompatible surface formats");
            return Err(WgpuContextError::UnsupportedSurfaceFormat);
        }
        let limits = self.override_limits.clone().unwrap_or_default();
        let mut compatible = true;
        limits.check_limits_with_fail_fn(&adapter.limits(), true, |limit, required, available| {
            tracing::warn!(limit, required, available, "insufficient graphics device limits");
            compatible = false;
        });
        if !compatible {
            return Err(WgpuContextError::NoCompatibleDevice);
        }
        tracing::info!(name = %info.name, backend = ?info.backend, "opening graphics device");
        let id = self.open_device(adapter).await?;
        let _ = performance::ADAPTER.set(format!("{} · {:?}", info.name, info.backend));
        tracing::info!(?info, "graphics device ready");
        self.device_pool[id].device.set_device_lost_callback(move |reason, message| {
            if reason != wgpu::DeviceLostReason::Destroyed {
                tracing::error!(?info, ?reason, message, "graphics device lost");
            }
        });
        Ok(id)
    }

    async fn open_device(&mut self, adapter: Adapter) -> Result<usize, WgpuContextError> {
        // Determine features to request
        // The user may request additional features
        let requested_features = self.extra_features.unwrap_or(Features::empty());
        let available_features = adapter.features();
        let required_features = requested_features & available_features;

        // Determine limits to request
        // The user may override the limits
        let required_limits = self.override_limits.clone().unwrap_or_default();

        // Create the device and the queue
        let descripter = wgpu::DeviceDescriptor {
            label: None,
            required_features,
            required_limits,
            memory_hints: MemoryHints::MemoryUsage,
            trace: wgpu::Trace::default(),
        };
        let (device, queue) = adapter.request_device(&descripter).await?;

        // Create the device handle and store in the pool
        let device_handle = DeviceHandle { instance: self.instance.clone(), adapter, device, queue };
        self.device_pool.push(device_handle);

        // Return the ID
        Ok(self.device_pool.len() - 1)
    }
}
