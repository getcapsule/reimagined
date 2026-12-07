use iced::widget::shader::{Pipeline, Primitive, Program, Viewport};
use iced::{Rectangle, mouse, wgpu as gpu};
use std::collections::HashMap;

#[derive(Debug, Clone, Copy)]
pub(super) enum Edge {
    Top,
    Bottom,
}

impl<Message> Program<Message> for Edge {
    type State = ();
    type Primitive = Self;

    fn draw(&self, _: &(), _: mouse::Cursor, _: Rectangle) -> Self {
        *self
    }
}

pub(super) struct BlurPipeline {
    format: gpu::TextureFormat,
    layout: gpu::BindGroupLayout,
    sampler: gpu::Sampler,
    top: gpu::RenderPipeline,
    bottom: gpu::RenderPipeline,
    sources: HashMap<(u32, u32), Source>,
}

struct Source {
    texture: gpu::Texture,
    binding: gpu::BindGroup,
    used: bool,
}

impl Pipeline for BlurPipeline {
    fn new(device: &gpu::Device, _: &gpu::Queue, format: gpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(gpu::ShaderModuleDescriptor {
            label: Some("Lyric edge blur"),
            source: gpu::ShaderSource::Wgsl(include_str!("edge_blur.wgsl").into()),
        });
        let sampler = device.create_sampler(&gpu::SamplerDescriptor {
            mag_filter: gpu::FilterMode::Linear,
            min_filter: gpu::FilterMode::Linear,
            ..Default::default()
        });
        let layout = device.create_bind_group_layout(&gpu::BindGroupLayoutDescriptor {
            label: Some("Lyric edge source"),
            entries: &[
                gpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: gpu::ShaderStages::FRAGMENT,
                    ty: gpu::BindingType::Texture {
                        sample_type: gpu::TextureSampleType::Float { filterable: true },
                        view_dimension: gpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                gpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: gpu::ShaderStages::FRAGMENT,
                    ty: gpu::BindingType::Sampler(gpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&gpu::PipelineLayoutDescriptor {
            label: Some("Lyric edge blur"),
            bind_group_layouts: &[&layout],
            push_constant_ranges: &[],
        });
        let top = create_pass(device, &shader, format, "top", &pipeline_layout);
        let bottom = create_pass(device, &shader, format, "bottom", &pipeline_layout);
        Self {
            format,
            layout,
            sampler,
            top,
            bottom,
            sources: HashMap::new(),
        }
    }

    fn trim(&mut self) {
        self.sources
            .retain(|_, source| std::mem::take(&mut source.used));
    }
}

fn create_pass(
    device: &gpu::Device,
    shader: &gpu::ShaderModule,
    format: gpu::TextureFormat,
    entry_point: &str,
    layout: &gpu::PipelineLayout,
) -> gpu::RenderPipeline {
    device.create_render_pipeline(&gpu::RenderPipelineDescriptor {
        label: Some("Lyric edge blur"),
        layout: Some(layout),
        vertex: gpu::VertexState {
            module: shader,
            entry_point: Some("vertex"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        fragment: Some(gpu::FragmentState {
            module: shader,
            entry_point: Some(entry_point),
            compilation_options: Default::default(),
            targets: &[Some(format.into())],
        }),
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        multiview: None,
        cache: None,
    })
}

impl Primitive for Edge {
    type Pipeline = BlurPipeline;

    fn prepare(
        &self,
        pipeline: &mut BlurPipeline,
        device: &gpu::Device,
        _: &gpu::Queue,
        bounds: &Rectangle,
        viewport: &Viewport,
    ) {
        let physical_size = viewport.physical_size();
        let screen = Rectangle::with_size(iced::Size::new(
            physical_size.width as f32,
            physical_size.height as f32,
        ));
        let Some(bounds) = (*bounds * viewport.scale_factor())
            .intersection(&screen)
            .and_then(Rectangle::snap)
        else {
            return;
        };
        pipeline
            .sources
            .entry((bounds.width, bounds.height))
            .or_insert_with(|| {
                let texture = device.create_texture(&gpu::TextureDescriptor {
                    label: Some("Lyric edge source"),
                    size: gpu::Extent3d {
                        width: bounds.width,
                        height: bounds.height,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: gpu::TextureDimension::D2,
                    format: pipeline.format,
                    usage: gpu::TextureUsages::COPY_DST | gpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                });
                let binding = device.create_bind_group(&gpu::BindGroupDescriptor {
                    label: Some("Lyric edge source"),
                    layout: &pipeline.layout,
                    entries: &[
                        gpu::BindGroupEntry {
                            binding: 0,
                            resource: gpu::BindingResource::TextureView(
                                &texture.create_view(&Default::default()),
                            ),
                        },
                        gpu::BindGroupEntry {
                            binding: 1,
                            resource: gpu::BindingResource::Sampler(&pipeline.sampler),
                        },
                    ],
                });
                Source {
                    texture,
                    binding,
                    used: false,
                }
            })
            .used = true;
    }

    fn render(
        &self,
        pipeline: &BlurPipeline,
        encoder: &mut gpu::CommandEncoder,
        target: &gpu::TextureView,
        bounds: &Rectangle<u32>,
    ) {
        let Some(source) = pipeline.sources.get(&(bounds.width, bounds.height)) else {
            return;
        };
        encoder.copy_texture_to_texture(
            gpu::TexelCopyTextureInfo {
                texture: target.texture(),
                mip_level: 0,
                origin: gpu::Origin3d {
                    x: bounds.x,
                    y: bounds.y,
                    z: 0,
                },
                aspect: gpu::TextureAspect::All,
            },
            source.texture.as_image_copy(),
            source.texture.size(),
        );
        let mut pass = encoder.begin_render_pass(&gpu::RenderPassDescriptor {
            label: Some("Lyric edge blur"),
            color_attachments: &[Some(gpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: gpu::Operations {
                    load: gpu::LoadOp::Load,
                    store: gpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_viewport(
            bounds.x as f32,
            bounds.y as f32,
            bounds.width as f32,
            bounds.height as f32,
            0.,
            1.,
        );
        pass.set_pipeline(match self {
            Self::Top => &pipeline.top,
            Self::Bottom => &pipeline.bottom,
        });
        pass.set_bind_group(0, &source.binding, &[]);
        pass.draw(0..3, 0..1);
    }
}
