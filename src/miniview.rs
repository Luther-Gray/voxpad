//! Offscreen mini-viewport (ROADMAP C12): a third camera renders the volume
//! into an `Image`, shown in a plain egui panel at a fixed hero angle. The
//! camera is only active on dirty frames, so an idle editor renders nothing.

use crate::render::RenderState;
use crate::state::Editor;
use bevy::camera::visibility::RenderLayers;
use bevy::camera::{ImageRenderTarget, RenderTarget};
use bevy::core_pipeline::tonemapping::{DebandDither, Tonemapping};
use bevy::prelude::*;
use bevy::render::render_resource::{
    Extent3d, TextureDescriptor, TextureDimension, TextureFormat, TextureUsages,
};
use bevy_egui::{EguiTextureHandle, EguiUserTextures};

#[derive(Resource)]
pub struct MiniView {
    pub image: Handle<Image>,
    pub camera: Entity,
    /// Recompute the hero angle on the next active frame (once per dirty batch).
    pub reframe: bool,
}

pub fn setup_mini_view(
    mut commands: Commands,
    mut images: ResMut<Assets<Image>>,
    mut egui_textures: ResMut<EguiUserTextures>,
    editor: Res<Editor>,
) {
    let size = Extent3d {
        width: 512,
        height: 512,
        ..default()
    };
    let mut image = Image {
        texture_descriptor: TextureDescriptor {
            label: Some("voxpad-mini-viewport"),
            size,
            dimension: TextureDimension::D2,
            format: TextureFormat::Bgra8UnormSrgb,
            mip_level_count: 1,
            sample_count: 1,
            usage: TextureUsages::TEXTURE_BINDING
                | TextureUsages::COPY_DST
                | TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        },
        ..default()
    };
    image.resize(size);
    let image_handle = images.add(image);
    egui_textures.add_image(EguiTextureHandle::Strong(image_handle.clone()));

    let dims = editor.layers.dims();
    let center = Vec3::new(
        dims[0] as f32 * 0.5,
        dims[1] as f32 * 0.5,
        dims[2] as f32 * 0.5,
    );
    let distance = dims.iter().copied().max().unwrap_or(64) as f32 * 1.9;
    let direction = Vec3::new(1.0, 0.8, 1.0).normalize();

    let camera = commands
        .spawn((
            Camera3d::default(),
            Camera {
                order: -1,
                is_active: true,
                clear_color: ClearColorConfig::Custom(Color::srgb(0.075, 0.08, 0.095)),
                ..default()
            },
            RenderTarget::Image(ImageRenderTarget::from(image_handle.clone())),
            Projection::Perspective(PerspectiveProjection {
                fov: 0.62,
                ..default()
            }),
            Transform::from_translation(center + direction * distance)
                .looking_at(center, Vec3::Y),
            Tonemapping::None,
            DebandDither::Disabled,
            RenderLayers::layer(0),
            MiniCamera,
        ))
        .id();

    commands.insert_resource(MiniView {
        image: image_handle,
        camera,
        reframe: true,
    });
}

#[derive(Component)]
pub struct MiniCamera;

pub fn mini_view_tick_system(
    mut render: ResMut<RenderState>,
    editor: Res<Editor>,
    mut mini: ResMut<MiniView>,
    mut cameras: Query<(&mut Camera, &mut Transform), With<MiniCamera>>,
) {
    let Ok((mut camera, mut transform)) = cameras.get_mut(mini.camera) else {
        return;
    };
    let active = render.mini_dirty > 0;
    camera.is_active = active;
    if !active {
        return;
    }
    render.mini_dirty = render.mini_dirty.saturating_sub(1);
    if !mini.reframe {
        return;
    }
    mini.reframe = false;

    // Re-frame the hero angle against the visible composite once per dirty
    // batch; the remaining active frames just re-render the same view.
    let dims = editor.layers.dims();
    let composite = editor.layers.composite();
    let (center, extent) = match composite.tight_bounds() {
        Some((min, max)) => {
            let min = min.as_vec3();
            let max = max.as_vec3() + Vec3::ONE;
            ((min + max) * 0.5, (max - min).max_element().max(4.0))
        }
        None => {
            let extent = dims.iter().copied().max().unwrap_or(64) as f32;
            (
                Vec3::new(
                    dims[0] as f32 * 0.5,
                    dims[1] as f32 * 0.5,
                    dims[2] as f32 * 0.5,
                ),
                extent,
            )
        }
    };
    let direction = Vec3::new(1.0, 0.8, 1.0).normalize();
    *transform = Transform::from_translation(center + direction * extent * 2.1)
        .looking_at(center, Vec3::Y);
}
