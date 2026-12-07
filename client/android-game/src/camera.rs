//! Camera pan and zoom: mouse (drag + wheel), trackpad pinch and +/- keys on desktop; one finger drags and
//! two fingers pinch on the phone. Zoom is eased and anchored on the pointer (the spot under the cursor or
//! between the fingers stays put), and a released drag glides to a stop. World units equal logical pixels
//! at zoom 1.

use bevy::{
    input::{
        gestures::PinchGesture,
        mouse::{AccumulatedMouseMotion, AccumulatedMouseScroll, MouseScrollUnit},
    },
    prelude::*,
    window::PrimaryWindow,
};

const MIN_SCALE: f32 = 0.3;
const MAX_SCALE: f32 = 1.6;
/// How quickly the zoom eases toward its target (per second).
const ZOOM_EASE: f32 = 10.0;
/// How quickly a released drag slows down (per second).
const GLIDE_DECAY: f32 = 5.0;

/// World-space rectangle the camera centre may move in (the whole map).
#[derive(Resource)]
pub struct Bounds(pub Rect);

#[derive(Resource)]
struct Motion {
    /// Scale the zoom is easing toward.
    target: f32,
    /// Offset of the zoom anchor from the screen centre, in screen pixels (y up).
    anchor: Vec2,
    /// Pan speed in world units per second (the glide after a drag).
    glide: Vec2,
}

pub struct CameraPlugin;

impl Plugin for CameraPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(Motion {
            target: 1.0,
            anchor: Vec2::ZERO,
            glide: Vec2::ZERO,
        })
        .add_systems(Startup, initial_view.after(crate::setup))
        .add_systems(Update, (fit_zoom, control).chain());
    }
}

#[allow(clippy::too_many_arguments)]
fn control(
    time: Res<Time>,
    mouse: Res<ButtonInput<MouseButton>>,
    keys: Res<ButtonInput<KeyCode>>,
    motion: Res<AccumulatedMouseMotion>,
    scroll: Res<AccumulatedMouseScroll>,
    mut pinch: MessageReader<PinchGesture>,
    touches: Res<Touches>,
    bounds: Option<Res<Bounds>>,
    ui: Res<crate::ui::UiBlock>,
    window: Query<&Window, With<PrimaryWindow>>,
    mut state: ResMut<Motion>,
    mut camera: Query<(&mut Transform, &mut Projection), With<Camera2d>>,
) {
    // A press that began on the bar or the panel belongs to the interface.
    if ui.0 {
        return;
    }
    // A press that began on the bar or the panel belongs to the interface.
    if ui.0 {
        return;
    }
    // Screenshot runs ignore input, so a stray mouse cannot move the view.
    if std::env::var_os("TOL_SCREENSHOT").is_some() {
        return;
    }
    let (Ok((mut transform, mut projection)), Ok(window)) = (camera.single_mut(), window.single())
    else {
        return;
    };
    let Projection::Orthographic(ortho) = &mut *projection else {
        return;
    };
    let dt = time.delta_secs().max(1.0e-4);
    let half = Vec2::new(window.width(), window.height()) * 0.5;
    let mut drag = Vec2::ZERO; // screen pixels this frame
    let mut zoom_factor = 1.0_f32; // < 1 zooms in
    let mut anchor = None::<Vec2>;

    let cursor = window
        .cursor_position()
        .map(|c| Vec2::new(c.x - half.x, half.y - c.y));
    if mouse.pressed(MouseButton::Left) {
        drag += motion.delta;
    }
    if scroll.delta.y != 0.0 {
        let lines = match scroll.unit {
            MouseScrollUnit::Line => scroll.delta.y,
            MouseScrollUnit::Pixel => scroll.delta.y / 24.0,
        };
        zoom_factor *= (1.0 - 0.12 * lines).clamp(0.5, 2.0);
        anchor = cursor;
    }
    for gesture in pinch.read() {
        zoom_factor *= (1.0 - gesture.0 * 1.5).clamp(0.5, 2.0);
        anchor = cursor;
    }
    if keys.pressed(KeyCode::Equal) || keys.pressed(KeyCode::NumpadAdd) {
        zoom_factor *= 1.0 - 1.5 * dt;
    }
    if keys.pressed(KeyCode::Minus) || keys.pressed(KeyCode::NumpadSubtract) {
        zoom_factor *= 1.0 + 1.5 * dt;
    }

    let active: Vec<&bevy::input::touch::Touch> = touches.iter().collect();
    match active.as_slice() {
        [one] => drag += one.delta(),
        [a, b] => {
            let now = a.position().distance(b.position());
            let before = (a.position() - a.delta()).distance(b.position() - b.delta());
            if now > 1.0 && before > 1.0 {
                zoom_factor *= before / now; // fingers apart = zoom in = smaller scale
            }
            let mid = (a.position() + b.position()) * 0.5;
            anchor = Some(Vec2::new(mid.x - half.x, half.y - mid.y));
            drag += (a.delta() + b.delta()) * 0.5;
        }
        _ => {}
    }

    if zoom_factor != 1.0 {
        state.target = (state.target * zoom_factor).clamp(MIN_SCALE, MAX_SCALE);
        if let Some(anchor) = anchor {
            state.anchor = anchor;
        }
    }

    // Ease the scale toward the target and keep the anchored point under the pointer while it changes.
    let before = ortho.scale;
    let eased = before + (state.target - before) * (1.0 - (-ZOOM_EASE * dt).exp());
    ortho.scale = if (eased - state.target).abs() < 1.0e-3 {
        state.target
    } else {
        eased
    };
    let shift = state.anchor * (before - ortho.scale);
    transform.translation.x += shift.x;
    transform.translation.y += shift.y;

    // Screen y points down, world y points up.
    let pan = Vec2::new(-drag.x, drag.y) * ortho.scale;
    if drag != Vec2::ZERO {
        let instant = pan / dt;
        state.glide = state.glide.lerp(instant, 0.4);
        transform.translation.x += pan.x;
        transform.translation.y += pan.y;
    } else {
        let glide = state.glide;
        transform.translation.x += glide.x * dt;
        transform.translation.y += glide.y * dt;
        state.glide *= (-GLIDE_DECAY * dt).exp();
        if state.glide.length() < 1.0 {
            state.glide = Vec2::ZERO;
        }
    }
    let area = bounds.map_or(Rect::new(-1.0e6, -1.0e6, 1.0e6, 1.0e6), |b| b.0);
    transform.translation.x = transform.translation.x.clamp(area.min.x, area.max.x);
    transform.translation.y = transform.translation.y.clamp(area.min.y, area.max.y);
}

/// `TOL_CAMERA=dx,dy,scale` starts the camera offset from the start tile (to check pan and zoom in a screenshot).
fn initial_view(
    mut camera: Query<(&mut Transform, &mut Projection), With<Camera2d>>,
    mut state: ResMut<Motion>,
) {
    let Ok(spec) = std::env::var("TOL_CAMERA") else {
        return;
    };
    let v: Vec<f32> = spec
        .split(',')
        .filter_map(|p| p.trim().parse().ok())
        .collect();
    if let (Ok((mut transform, mut projection)), [x, y, scale]) =
        (camera.single_mut(), v.as_slice())
    {
        transform.translation.x += *x;
        transform.translation.y += *y;
        if let Projection::Orthographic(o) = &mut *projection {
            o.scale = scale.clamp(MIN_SCALE, MAX_SCALE);
            state.target = o.scale;
        }
    }
}

/// A small screen starts zoomed out so it shows about the same stretch of land as a desktop window (about 1100
/// world units across); `TOL_CAMERA` overrides this.
fn fit_zoom(
    window: Query<&Window, With<PrimaryWindow>>,
    mut camera: Query<&mut Projection, With<Camera2d>>,
    mut state: ResMut<Motion>,
    mut done: Local<bool>,
) {
    if *done || std::env::var_os("TOL_CAMERA").is_some() {
        return;
    }
    let (Ok(window), Ok(mut projection)) = (window.single(), camera.single_mut()) else {
        return;
    };
    if window.width() < 1.0 {
        return;
    }
    *done = true;
    if let Projection::Orthographic(o) = &mut *projection {
        let scale = (1100.0 / window.width()).clamp(MIN_SCALE, MAX_SCALE);
        o.scale = scale;
        state.target = scale;
    }
}
