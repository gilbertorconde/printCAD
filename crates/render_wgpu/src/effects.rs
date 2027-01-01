//! Depth-only presentation passes, evaluated into the cached scene before
//! either the window blit or a scene capture reads it.

use crate::mesh::{MeshCache, Pane, placed_bounds};
use crate::{FrameSubmission, GroundPlane, SceneEffects, ViewportRect};
use egui_wgpu::wgpu;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct EffectUniform {
    view_proj: [[f32; 4]; 4],
    inverse: [[f32; 4]; 4],
    viewport: [f32; 4],
    ground_center_radius: [f32; 4],
    ground_normal_enabled: [f32; 4],
    // Silhouette width in physical pixels, AO enabled, AO world radius, valid camera.
    options: [f32; 4],
}

fn valid_ground(ground: GroundPlane) -> bool {
    let normal = glam::Vec3::from(ground.normal);
    ground.center.iter().all(|v| v.is_finite())
        && normal.is_finite()
        && normal.length_squared() > 0.0
        && ground.radius.is_finite()
        && ground.radius > 0.0
}

pub(crate) fn enabled(effects: SceneEffects) -> bool {
    !effects.xray
        && ((effects.silhouette.is_finite() && effects.silhouette > 0.0)
            || effects.ambient_occlusion
            || effects.ground.is_some_and(valid_ground))
}

impl EffectUniform {
    fn new(frame: &FrameSubmission, pane: Pane, rect: ViewportRect, radius: f32) -> Self {
        let view_proj = glam::Mat4::from_cols_array_2d(&pane.camera(frame).view_proj);
        let inverse = view_proj.inverse();
        let valid = view_proj.is_finite() && inverse.is_finite();
        let mut uniform = Self {
            view_proj: view_proj.to_cols_array_2d(),
            inverse: inverse.to_cols_array_2d(),
            viewport: [
                rect.x as f32,
                rect.y as f32,
                rect.width as f32,
                rect.height as f32,
            ],
            ground_center_radius: [0.0; 4],
            ground_normal_enabled: [0.0; 4],
            options: [
                if frame.effects.silhouette.is_finite() {
                    frame.effects.silhouette.clamp(0.0, 4.0)
                } else {
                    0.0
                },
                if frame.effects.ambient_occlusion {
                    1.0
                } else {
                    0.0
                },
                radius * 0.06,
                if valid { 1.0 } else { 0.0 },
            ],
        };
        if let Some(ground) = frame.effects.ground.filter(|g| valid_ground(*g)) {
            uniform.ground_center_radius = [
                ground.center[0],
                ground.center[1],
                ground.center[2],
                ground.radius,
            ];
            let normal = glam::Vec3::from(ground.normal).normalize();
            uniform.ground_normal_enabled = [normal.x, normal.y, normal.z, 1.0];
        }
        uniform
    }
}

/// Allocated only when an effect is enabled. All textures, pipelines and
/// bind groups survive camera motion; only two small uniforms are updated.
pub(crate) struct Effects {
    pipeline: wgpu::RenderPipeline,
    resolve_pipeline: wgpu::RenderPipeline,
    restore_pipeline: Option<wgpu::RenderPipeline>,
    resolve_group: wgpu::BindGroup,
    groups: [wgpu::BindGroup; 2],
    uniforms: [wgpu::Buffer; 2],
    source: wgpu::Texture,
    depth_view: wgpu::TextureView,
    size: wgpu::Extent3d,
}

fn shader_source(multisampled: bool) -> String {
    let depth = if multisampled {
        "@group(1) @binding(0) var source_depth: texture_depth_multisampled_2d;\n\
         fn load_source_depth(p: vec2<i32>) -> f32 {\n\
         var depth = 1.0;\n\
         for (var sample = 0u; sample < textureNumSamples(source_depth); sample++) {\n\
         depth = min(depth, textureLoad(source_depth, p, i32(sample)));\n\
         }\nreturn depth;\n}\n"
    } else {
        "@group(1) @binding(0) var source_depth: texture_depth_2d;\n\
         fn load_source_depth(p: vec2<i32>) -> f32 {\n\
         return textureLoad(source_depth, p, 0);\n}\n"
    };
    format!("{depth}{}", include_str!("../shaders/effects.wgsl"))
}

impl Effects {
    pub(crate) fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        samples: u32,
        [width, height]: [u32; 2],
        scene_depth: &wgpu::TextureView,
    ) -> Self {
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let source = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("effects source"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let source_view = source.create_view(&Default::default());
        let depth = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("effects resolved depth"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let depth_view = depth.create_view(&Default::default());
        let texture_entry = |binding, sample_type, multisampled| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type,
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("effects"),
            entries: &[
                texture_entry(
                    0,
                    wgpu::TextureSampleType::Float { filterable: false },
                    false,
                ),
                texture_entry(
                    1,
                    wgpu::TextureSampleType::Float { filterable: false },
                    false,
                ),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(
                            std::mem::size_of::<EffectUniform>() as u64,
                        ),
                    },
                    count: None,
                },
            ],
        });
        let resolve_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("effects depth resolve"),
            entries: &[texture_entry(
                0,
                wgpu::TextureSampleType::Depth,
                samples > 1,
            )],
        });
        let resolve_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("effects depth resolve"),
            layout: &resolve_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(scene_depth),
            }],
        });
        let uniforms = std::array::from_fn(|_| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("effects camera"),
                size: std::mem::size_of::<EffectUniform>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        });
        let groups = std::array::from_fn(|i| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("effects"),
                layout: &layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&source_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&depth_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: uniforms[i].as_entire_binding(),
                    },
                ],
            })
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("effects"),
            source: wgpu::ShaderSource::Wgsl(shader_source(samples > 1).into()),
        });
        let composite_pipeline =
            pipeline(device, &shader, &[Some(&layout)], format, "fs_effects", 1);
        let resolve_pipeline = pipeline(
            device,
            &shader,
            &[None, Some(&resolve_layout)],
            wgpu::TextureFormat::R32Float,
            "fs_resolve",
            1,
        );
        let restore_pipeline = (samples > 1).then(|| {
            pipeline(
                device,
                &shader,
                &[Some(&layout)],
                format,
                "fs_restore",
                samples,
            )
        });
        Self {
            pipeline: composite_pipeline,
            resolve_pipeline,
            restore_pipeline,
            resolve_group,
            groups,
            uniforms,
            source,
            depth_view,
            size,
        }
    }

    pub(crate) fn prepare(
        &self,
        queue: &wgpu::Queue,
        frame: &FrameSubmission,
        cache: &MeshCache,
        main: ViewportRect,
    ) {
        for (i, pane) in [Pane::Main, Pane::Side].into_iter().enumerate() {
            if pane == Pane::Side && frame.side_pane.is_none() {
                continue;
            }
            let rect =
                super::core::clamp_rect(pane.rect(frame, main), self.size.width, self.size.height);
            let mut lo = glam::Vec3::splat(f32::INFINITY);
            let mut hi = glam::Vec3::splat(f32::NEG_INFINITY);
            for body in &frame.bodies {
                if body.on_top
                    || body.is_wireframe
                    || body.opacity < 1.0
                    || !pane.draws(frame, body)
                {
                    continue;
                }
                if let Some((a, b)) = cache.of(body).and_then(|c| placed_bounds(body, c)) {
                    lo = lo.min(glam::Vec3::from(a));
                    hi = hi.max(glam::Vec3::from(b));
                }
            }
            let radius = if lo.is_finite() && hi.is_finite() {
                (hi - lo).length() * 0.5
            } else {
                0.0
            };
            let uniform = EffectUniform::new(frame, pane, rect, radius);
            queue.write_buffer(&self.uniforms[i], 0, bytemuck::bytes_of(&uniform));
        }
    }

    pub(crate) fn draw(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        scene: &wgpu::Texture,
        target: &wgpu::TextureView,
        frame: &FrameSubmission,
        main: ViewportRect,
    ) {
        encoder.copy_texture_to_texture(
            scene.as_image_copy(),
            self.source.as_image_copy(),
            self.size,
        );
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("effects depth resolve"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.depth_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::WHITE),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.resolve_pipeline);
            pass.set_bind_group(1, &self.resolve_group, &[]);
            pass.draw(0..3, 0..1);
        }
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("effects"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.pipeline);
        for (i, pane) in [Pane::Main, Pane::Side].into_iter().enumerate() {
            if pane == Pane::Side && frame.side_pane.is_none() {
                continue;
            }
            let rect =
                super::core::clamp_rect(pane.rect(frame, main), self.size.width, self.size.height);
            super::core::set_viewport(&mut pass, rect);
            pass.set_bind_group(0, &self.groups[i], &[]);
            pass.draw(0..3, 0..1);
        }
    }

    /// Snapshot the effected color before the multisample decoration pass
    /// resolves back into the scene. No model geometry is drawn again.
    pub(crate) fn snapshot_for_decorations(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        scene: &wgpu::Texture,
    ) {
        if self.restore_pipeline.is_some() {
            encoder.copy_texture_to_texture(
                scene.as_image_copy(),
                self.source.as_image_copy(),
                self.size,
            );
        }
    }

    pub(crate) fn restore_multisample_color(&self, pass: &mut wgpu::RenderPass<'_>) {
        if let Some(pipeline) = &self.restore_pipeline {
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &self.groups[0], &[]);
            pass.draw(0..3, 0..1);
        }
    }
}

fn pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    groups: &[Option<&wgpu::BindGroupLayout>],
    format: wgpu::TextureFormat,
    fragment: &str,
    samples: u32,
) -> wgpu::RenderPipeline {
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(fragment),
        bind_group_layouts: groups,
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(fragment),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_effects"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: (fragment == "fs_restore").then_some(wgpu::DepthStencilState {
            format: crate::mesh::DEPTH_FORMAT,
            depth_write_enabled: Some(false),
            depth_compare: Some(wgpu::CompareFunction::Always),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: wgpu::MultisampleState {
            count: samples,
            ..Default::default()
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(fragment),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_depth_sampling_variants_validate_without_optional_capabilities() {
        for multisampled in [false, true] {
            let source = shader_source(multisampled);
            let module = naga::front::wgsl::parse_str(&source)
                .unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
            naga::valid::Validator::new(
                naga::valid::ValidationFlags::all(),
                naga::valid::Capabilities::empty(),
            )
            .validate(&module)
            .unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
        }
    }

    #[test]
    fn depth_reconstruction_follows_each_projection_and_pane() {
        let rect = ViewportRect {
            x: 211,
            y: 37,
            width: 320,
            height: 240,
        };
        let view = glam::camera::rh::view::look_at_mat4(
            glam::Vec3::new(3.0, -4.0, 5.0),
            glam::Vec3::ZERO,
            glam::Vec3::Z,
        );
        let perspective = glam::camera::rh::proj::directx::perspective(0.8, 4.0 / 3.0, 0.1, 100.0);
        let orthographic = glam::Mat4::from_cols_array_2d(&[
            [0.25, 0.0, 0.0, 0.0],
            [0.0, -1.0 / 3.0, 0.0, 0.0],
            [0.0, 0.0, -0.01, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ]);
        for (projection, scale) in [
            (perspective, 1.0),
            (orthographic, 1.0),
            (perspective, 0.001),
            (orthographic, 1000.0),
        ] {
            let frame = FrameSubmission {
                side_pane: Some(crate::SidePane {
                    rect,
                    bodies: Vec::new(),
                    camera: Some(crate::PaneCamera {
                        view_proj: (projection
                            * view
                            * glam::Mat4::from_scale(glam::Vec3::splat(1.0 / scale)))
                        .to_cols_array_2d(),
                        camera_pos: [3.0, -4.0, 5.0],
                    }),
                }),
                ..Default::default()
            };
            let uniform = EffectUniform::new(&frame, Pane::Side, rect, 2.0 * scale);
            let p = glam::Vec3::new(0.3, 0.7, 0.2) * scale;
            let projected = glam::Mat4::from_cols_array_2d(&uniform.view_proj) * p.extend(1.0);
            let ndc = projected / projected.w;
            let pixel = glam::Vec2::new(rect.x as f32, rect.y as f32)
                + (ndc.truncate().truncate() + glam::Vec2::ONE)
                    * glam::Vec2::new(rect.width as f32, rect.height as f32)
                    * 0.5;
            let uv = (pixel - glam::Vec2::new(uniform.viewport[0], uniform.viewport[1]))
                / glam::Vec2::new(uniform.viewport[2], uniform.viewport[3]);
            let world = glam::Mat4::from_cols_array_2d(&uniform.inverse)
                * glam::Vec4::new(uv.x * 2.0 - 1.0, uv.y * 2.0 - 1.0, ndc.z, 1.0);
            assert!((world.truncate() / world.w - p).length() < 2e-4 * scale);
        }
    }

    #[test]
    fn depth_styles_are_lazy_and_uniforms_keep_physical_width_and_world_scale() {
        assert!(!enabled(SceneEffects::default()));
        assert!(!enabled(SceneEffects {
            technical: true,
            xray: true,
            ..Default::default()
        }));
        let mut frame = FrameSubmission::default();
        frame.effects.silhouette = 9.0;
        frame.effects.ambient_occlusion = true;
        frame.effects.ground = Some(GroundPlane {
            center: [3.0, -7.0, 2.0],
            normal: [0.0, 4.0, 0.0],
            radius: 20.0,
        });
        assert!(enabled(frame.effects));
        frame.effects.xray = true;
        assert!(!enabled(frame.effects));
        frame.effects.xray = false;
        let rect = ViewportRect {
            x: 30,
            y: 20,
            width: 100,
            height: 80,
        };
        let uniform = EffectUniform::new(&frame, Pane::Main, rect, 20.0);
        assert_eq!(uniform.options[0], 4.0);
        assert!((uniform.options[2] - 1.2).abs() < 1e-6);
        assert_eq!(uniform.ground_center_radius, [3.0, -7.0, 2.0, 20.0]);
        assert_eq!(uniform.ground_normal_enabled, [0.0, 1.0, 0.0, 1.0]);
    }
}
