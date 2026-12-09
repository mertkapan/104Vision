//! 104Vision GPU — wgpu üzerinden gerçek donanım tespiti ve GPU compute upscaling.
//!
//! Tasarım kuralları:
//! - GPU yoksa veya adapter alınamazsa `create()` `None` döner; uygulama CPU yoluna düşer.
//! - Hiçbir bilgi uydurulmaz: VRAM `nvidia-smi`'den okunabiliyorsa kaynağı belirtilir, aksi
//!   halde "estimate" olarak işaretlenir.
//! - Çekirdek WGSL'dedir (`upscale.wgsl`): Catmull-Rom + yerel min/max sınırlı adaptif iyileştirme.

use std::borrow::Cow;

use vision_core::{CancelToken, Frame, Result, VisionError};

const WGSL: &str = include_str!("upscale.wgsl");
const DR_WGSL: &str = include_str!("detail.wgsl");
const MAX_GPU_TEXTURE_PIXELS: u64 = 20_000_000;

struct FrameResources {
    src_width: u32,
    src_height: u32,
    dst_width: u32,
    dst_height: u32,
    src_texture: wgpu::Texture,
    dst_texture: wgpu::Texture,
    detail_texture: wgpu::Texture,
    uniform_buffer: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    detail_uniform: wgpu::Buffer,
    detail_bind_group: wgpu::BindGroup,
    readback: wgpu::Buffer,
    padded_row: u32,
}

impl FrameResources {
    fn new(
        device: &wgpu::Device,
        bind_group_layout: &wgpu::BindGroupLayout,
        detail_bind_group_layout: &wgpu::BindGroupLayout,
        src_width: u32,
        src_height: u32,
        dst_width: u32,
        dst_height: u32,
    ) -> Self {
        let src_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("104vision-sr-src"),
            size: wgpu::Extent3d {
                width: src_width,
                height: src_height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba32Float,
            usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let dst_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("104vision-sr-dst"),
            size: wgpu::Extent3d {
                width: dst_width,
                height: dst_height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba32Float,
            usage: wgpu::TextureUsages::STORAGE_BINDING
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let detail_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("104vision-dr-dst"),
            size: wgpu::Extent3d {
                width: dst_width,
                height: dst_height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba32Float,
            usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("104vision-sr-uniforms"),
            size: 32,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let src_view = src_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let dst_view = dst_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let detail_view = detail_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let detail_uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("104vision-dr-uniform"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("104vision-sr-bind-group"),
            layout: bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&src_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&dst_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: uniform_buffer.as_entire_binding(),
                },
            ],
        });
        let detail_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("104vision-dr-bind-group"),
            layout: detail_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&dst_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&detail_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: detail_uniform.as_entire_binding(),
                },
            ],
        });
        let padded_row = (dst_width * 16).div_ceil(256) * 256;
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("104vision-sr-readback"),
            size: (padded_row as u64) * (dst_height as u64),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        Self {
            src_width,
            src_height,
            dst_width,
            dst_height,
            src_texture,
            dst_texture,
            detail_texture,
            uniform_buffer,
            bind_group,
            detail_uniform,
            detail_bind_group,
            readback,
            padded_row,
        }
    }

    fn matches(&self, src_width: u32, src_height: u32, dst_width: u32, dst_height: u32) -> bool {
        (
            self.src_width,
            self.src_height,
            self.dst_width,
            self.dst_height,
        ) == (src_width, src_height, dst_width, dst_height)
    }
}

/// GPU hakkında gerçek bilgiler.
#[derive(Clone, Debug, serde::Serialize)]
pub struct GpuInfo {
    pub name: String,
    pub backend: String,
    pub device_type: String,
    pub driver: String,
    pub driver_info: String,
    pub vendor: u32,
    pub vram_mb: u32,
    pub vram_source: String,
    pub fp16: bool,
}

/// Controls the GPU SR and optional fused DR passes.
#[derive(Clone, Copy, Debug)]
pub struct GpuUpscaleOptions {
    pub sr_amount: f32,
    pub ring_tolerance: f32,
    pub dr_amount: f32,
}

/// GPU bağlamı: cihaz, kuyruk, kaynak bilgisi ve oturum boyunca yeniden kullanılan SR pipeline'ı.
pub struct GpuContext {
    info: GpuInfo,
    device: wgpu::Device,
    queue: wgpu::Queue,
    bind_group_layout: wgpu::BindGroupLayout,
    pipeline: wgpu::ComputePipeline,
    detail_bind_group_layout: wgpu::BindGroupLayout,
    detail_pipeline: wgpu::ComputePipeline,
    frame_resources: std::sync::Mutex<Option<FrameResources>>,
}

impl GpuContext {
    /// Kullanılabilir ilk gerçek adapter üzerinden bağlam kurar.
    pub async fn create() -> Option<Self> {
        let instance = wgpu::Instance::default();
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: None,
                force_fallback_adapter: false,
            })
            .await?;

        let adapter_info = adapter.get_info();
        let (device, queue) = adapter
            .request_device(
                &wgpu::DeviceDescriptor {
                    label: Some("104vision-gpu"),
                    required_features: wgpu::Features::empty(),
                    required_limits: wgpu::Limits::default(),
                },
                None,
            )
            .await
            .ok()?;

        device.push_error_scope(wgpu::ErrorFilter::Validation);
        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("104vision-sr-layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::StorageTexture {
                        access: wgpu::StorageTextureAccess::WriteOnly,
                        format: wgpu::TextureFormat::Rgba32Float,
                        view_dimension: wgpu::TextureViewDimension::D2,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let detail_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("104vision-dr-layout"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: false },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::StorageTexture {
                            access: wgpu::StorageTextureAccess::WriteOnly,
                            format: wgpu::TextureFormat::Rgba32Float,
                            view_dimension: wgpu::TextureViewDimension::D2,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                ],
            });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("104vision-sr-pipeline-layout"),
            bind_group_layouts: &[&bind_group_layout],
            push_constant_ranges: &[],
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("104vision-sr-shader"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(WGSL)),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("104vision-sr-pipeline"),
            layout: Some(&pipeline_layout),
            module: &shader,
            entry_point: "main",
            compilation_options: Default::default(),
        });
        let detail_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("104vision-dr-pipeline-layout"),
            bind_group_layouts: &[&detail_bind_group_layout],
            push_constant_ranges: &[],
        });
        let detail_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("104vision-dr-shader"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(DR_WGSL)),
        });
        let detail_pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("104vision-dr-pipeline"),
            layout: Some(&detail_layout),
            module: &detail_shader,
            entry_point: "main",
            compilation_options: Default::default(),
        });
        if let Some(error) = device.pop_error_scope().await {
            eprintln!("104Vision GPU pipeline initialization failed: {error}");
            return None;
        }

        let fp16 = adapter.features().contains(wgpu::Features::SHADER_F16);
        let (vram_mb, vram_source) = probe_vram(&adapter_info.name);

        let info = GpuInfo {
            name: adapter_info.name,
            backend: format!("{:?}", adapter_info.backend),
            device_type: format!("{:?}", adapter_info.device_type),
            driver: adapter_info.driver,
            driver_info: adapter_info.driver_info,
            vendor: adapter_info.vendor,
            vram_mb,
            vram_source,
            fp16,
        };

        Some(Self {
            info,
            device,
            queue,
            bind_group_layout,
            pipeline,
            detail_bind_group_layout,
            detail_pipeline,
            frame_resources: std::sync::Mutex::new(None),
        })
    }

    pub fn info(&self) -> &GpuInfo {
        &self.info
    }
}

/// VRAM kapasitesini gerçek bir kaynaktan okumaya çalışır.
fn probe_vram(adapter_name: &str) -> (u32, String) {
    let output = std::process::Command::new("nvidia-smi")
        .args([
            "--query-gpu=name,memory.total",
            "--format=csv,noheader,nounits",
        ])
        .output();

    if let Ok(out) = output {
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout);
            for line in text.lines() {
                if let Some((name, memory)) = line.rsplit_once(',') {
                    if name.trim().eq_ignore_ascii_case(adapter_name.trim()) {
                        if let Ok(mb) = memory.trim().parse::<u32>() {
                            return (mb, "nvidia-smi".to_string());
                        }
                    }
                }
            }
        }
    }

    // Bilinmiyor: sıfır bir kapasite iddiası değildir ve profili temkinli tutar.
    (0, "unavailable".to_string())
}

fn floats_to_bytes(values: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(values.len() * 4);
    for v in values {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

impl GpuContext {
    /// GPU'da Catmull-Rom + adaptif iyileştirme ile yükseltir.
    ///
    /// `amount == 0.0` ise yalnızca yeniden örnekleme yapılır. Hata durumunda çağıran
    /// CPU yoluna düşmelidir; bu fonksiyon sessizce yanlış sonuç üretmez.
    pub fn upscale(
        &self,
        input: &Frame,
        dst_w: u32,
        dst_h: u32,
        amount: f32,
        tolerance: f32,
        cancel: &CancelToken,
    ) -> Result<Frame> {
        self.upscale_with_detail(
            input,
            dst_w,
            dst_h,
            GpuUpscaleOptions {
                sr_amount: amount,
                ring_tolerance: tolerance,
                dr_amount: 0.0,
            },
            cancel,
        )
    }

    /// Runs SR followed by a GPU detail-reconstruction pass before one readback.
    pub fn upscale_with_detail(
        &self,
        input: &Frame,
        dst_w: u32,
        dst_h: u32,
        options: GpuUpscaleOptions,
        cancel: &CancelToken,
    ) -> Result<Frame> {
        cancel.check()?;
        if dst_w == 0 || dst_h == 0 {
            return Err(VisionError::Invalid("hedef boyut sıfır olamaz".into()));
        }
        if dst_w < input.width || dst_h < input.height {
            return Err(VisionError::Invalid("GPU SR küçültme yapmaz".into()));
        }
        if input.width == 0 || input.height == 0 {
            return Err(VisionError::Invalid(
                "GPU kaynak boyutu sıfır olamaz".into(),
            ));
        }
        let source_pixels = u64::from(input.width) * u64::from(input.height);
        let output_pixels = u64::from(dst_w) * u64::from(dst_h);
        let expected_components = source_pixels
            .checked_mul(4)
            .ok_or_else(|| VisionError::Limit("GPU kaynak piksel sayısı taştı".into()))?;
        if input.pixels.len() as u64 != expected_components {
            return Err(VisionError::Invalid(
                "GPU kaynağının piksel belleği boyutlarla uyuşmuyor".into(),
            ));
        }
        let max_dimension = self.device.limits().max_texture_dimension_2d;
        if input.width > max_dimension
            || input.height > max_dimension
            || dst_w > max_dimension
            || dst_h > max_dimension
        {
            return Err(VisionError::Limit(format!(
                "GPU texture boyutu cihaz sınırını aşıyor ({max_dimension}px)"
            )));
        }
        if source_pixels > MAX_GPU_TEXTURE_PIXELS || output_pixels > MAX_GPU_TEXTURE_PIXELS {
            return Err(VisionError::Limit(
                "GPU görüntüsü 20 megapiksel sınırını aşıyor".into(),
            ));
        }

        let src_bytes = floats_to_bytes(&input.pixels);
        let mut frame_resources = self
            .frame_resources
            .lock()
            .map_err(|_| VisionError::Gpu("GPU kaynak önbelleği kilidi zehirlendi".into()))?;
        if frame_resources
            .as_ref()
            .is_none_or(|resources| !resources.matches(input.width, input.height, dst_w, dst_h))
        {
            *frame_resources = Some(FrameResources::new(
                &self.device,
                &self.bind_group_layout,
                &self.detail_bind_group_layout,
                input.width,
                input.height,
                dst_w,
                dst_h,
            ));
        }
        let resources = frame_resources
            .as_ref()
            .expect("frame resources are initialized before use");

        self.queue.write_texture(
            wgpu::ImageCopyTexture {
                texture: &resources.src_texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &src_bytes,
            wgpu::ImageDataLayout {
                offset: 0,
                bytes_per_row: Some(input.width * 16),
                rows_per_image: Some(input.height),
            },
            wgpu::Extent3d {
                width: input.width,
                height: input.height,
                depth_or_array_layers: 1,
            },
        );

        let uniforms = [
            dst_w as f32,
            dst_h as f32,
            input.width as f32,
            input.height as f32,
            input.width as f32 / dst_w as f32,
            input.height as f32 / dst_h as f32,
            options.sr_amount.clamp(0.0, 1.0),
            options.ring_tolerance.clamp(0.0, 0.5),
        ];
        self.queue
            .write_buffer(&resources.uniform_buffer, 0, &floats_to_bytes(&uniforms));

        let detail_amount = options.dr_amount.clamp(0.0, 1.0);
        if detail_amount > 0.0 {
            self.queue.write_buffer(
                &resources.detail_uniform,
                0,
                &floats_to_bytes(&[dst_w as f32, dst_h as f32, detail_amount, 2.0]),
            );
        }
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("104vision-sr-encoder"),
            });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("104vision-sr-pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &resources.bind_group, &[]);
            pass.dispatch_workgroups(dst_w.div_ceil(8), dst_h.div_ceil(8), 1);
        }
        if detail_amount > 0.0 {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("104vision-dr-pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.detail_pipeline);
            pass.set_bind_group(0, &resources.detail_bind_group, &[]);
            pass.dispatch_workgroups(dst_w.div_ceil(8), dst_h.div_ceil(8), 1);
        }
        encoder.copy_texture_to_buffer(
            wgpu::ImageCopyTexture {
                texture: if detail_amount > 0.0 {
                    &resources.detail_texture
                } else {
                    &resources.dst_texture
                },
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::ImageCopyBuffer {
                buffer: &resources.readback,
                layout: wgpu::ImageDataLayout {
                    offset: 0,
                    bytes_per_row: Some(resources.padded_row),
                    rows_per_image: Some(dst_h),
                },
            },
            wgpu::Extent3d {
                width: dst_w,
                height: dst_h,
                depth_or_array_layers: 1,
            },
        );
        self.queue.submit(Some(encoder.finish()));
        cancel.check()?;

        let slice = resources.readback.slice(..);
        let (sender, receiver) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
        self.device.poll(wgpu::Maintain::Wait);
        match receiver.recv() {
            Ok(Ok(())) => {}
            _ => return Err(VisionError::Gpu("GPU okuma tamponu eşlenemedi".into())),
        }

        let data = slice.get_mapped_range();
        let mut pixels = Vec::with_capacity(dst_w as usize * dst_h as usize * 4);
        for row in 0..dst_h as usize {
            let start = row * resources.padded_row as usize;
            let end = start + dst_w as usize * 16;
            for chunk in data[start..end].chunks_exact(4) {
                pixels.push(f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
            }
        }
        drop(data);
        resources.readback.unmap();

        Ok(Frame {
            width: dst_w,
            height: dst_h,
            pixels,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vision_sr::{upscale, Method, SrParams};

    #[test]
    fn float_bytes_roundtrip() {
        let bytes = floats_to_bytes(&[1.0, 0.5, -2.0, 0.0]);
        assert_eq!(bytes.len(), 16);
        let first = f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        assert!((first - 1.0).abs() < 1e-9);
    }

    #[test]
    fn upscale_preserves_constant_pixels_across_output_extent() {
        let Some(gpu) = pollster::block_on(GpuContext::create()) else {
            eprintln!("no wgpu adapter; skipping compute integration check");
            return;
        };
        let input = Frame::solid(64, 64, [0.4, 0.5, 0.6, 1.0]);
        for amount in [0.0, 0.35] {
            let output = gpu
                .upscale(&input, 128, 128, amount, 0.02, &CancelToken::new())
                .unwrap();
            assert_eq!((output.width, output.height), (128, 128));
            for pixel in output.pixels.chunks_exact(4) {
                for (channel, expected) in pixel.iter().zip([0.4, 0.5, 0.6, 1.0]) {
                    assert!(
                        (channel - expected).abs() < 1e-3,
                        "constant input changed at amount {amount}: {pixel:?}"
                    );
                }
            }
        }

        let resized = gpu
            .upscale(&input, 96, 80, 0.35, 0.02, &CancelToken::new())
            .unwrap();
        assert_eq!((resized.width, resized.height), (96, 80));
        for pixel in resized.pixels.chunks_exact(4) {
            for (channel, expected) in pixel.iter().zip([0.4, 0.5, 0.6, 1.0]) {
                assert!((channel - expected).abs() < 1e-3);
            }
        }
        let resources = gpu.frame_resources.lock().unwrap();
        assert!(resources
            .as_ref()
            .unwrap()
            .matches(input.width, input.height, 96, 80));
    }

    #[test]
    fn catmull_rom_matches_cpu_bicubic_on_varied_pixels() {
        let Some(gpu) = pollster::block_on(GpuContext::create()) else {
            eprintln!("no wgpu adapter; skipping CPU/GPU parity integration check");
            return;
        };
        let mut input = Frame::new(64, 48).unwrap();
        for y in 0..input.height {
            for x in 0..input.width {
                let red = ((x * 37 + y * 13) % 256) as f32 / 255.0;
                let green = ((x * 7 + y * 19) % 256) as f32 / 255.0;
                let blue = ((x ^ (y * 3)) % 256) as f32 / 255.0;
                input.set(x, y, [red, green, blue, 1.0]);
            }
        }
        let cpu = upscale(
            &input,
            128,
            96,
            SrParams {
                method: Method::Bicubic,
                amount: 0.0,
                ring_tolerance: 0.02,
            },
            &CancelToken::new(),
        )
        .unwrap();
        let actual = gpu
            .upscale(&input, 128, 96, 0.0, 0.02, &CancelToken::new())
            .unwrap();

        let max_error = cpu
            .pixels
            .iter()
            .zip(&actual.pixels)
            .map(|(expected, actual)| (expected - actual).abs())
            .fold(0.0f32, f32::max);
        assert!(
            max_error < 1e-4,
            "CPU/GPU Catmull-Rom max error {max_error}"
        );
    }

    #[test]
    fn rejects_gpu_dimensions_and_buffers_before_allocating_textures() {
        let Some(gpu) = pollster::block_on(GpuContext::create()) else {
            eprintln!("no wgpu adapter; skipping texture-limit check");
            return;
        };
        let input = Frame::solid(1, 1, [0.0, 0.0, 0.0, 1.0]);
        let too_wide = gpu.device.limits().max_texture_dimension_2d + 1;
        assert!(matches!(
            gpu.upscale(&input, too_wide, 1, 0.0, 0.02, &CancelToken::new()),
            Err(VisionError::Limit(_))
        ));
        assert!(matches!(
            gpu.upscale(&input, 5000, 5000, 0.0, 0.02, &CancelToken::new()),
            Err(VisionError::Limit(_))
        ));
        let malformed = Frame {
            width: 2,
            height: 2,
            pixels: vec![0.0; 4],
        };
        assert!(matches!(
            gpu.upscale(&malformed, 2, 2, 0.0, 0.02, &CancelToken::new()),
            Err(VisionError::Invalid(_))
        ));
    }
}
