//! The painted look of the interface: wood-and-brass buttons and dark leather panels (Magnific art, cut into
//! nine slices so one picture fits any size), plus the title logo and the full-screen backgrounds.
//! `tools/art/build_ui.py` makes the files in `assets/ui`.

use std::sync::OnceLock;

use bevy::{prelude::*, ui::widget::NodeImageMode};

pub struct Theme {
    pub panel: Handle<Image>,
    pub button: Handle<Image>,
    pub logo: Handle<Image>,
    pub home: Handle<Image>,
    pub loading: Handle<Image>,
}

static THEME: OnceLock<Theme> = OnceLock::new();

/// Load the interface art (once, at start-up).
pub fn load(assets: Res<AssetServer>) {
    let _ = THEME.set(Theme {
        panel: assets.load("ui/panel.webp"),
        button: assets.load("ui/button.webp"),
        logo: assets.load("ui/logo.webp"),
        home: assets.load("ui/home.webp"),
        loading: assets.load("ui/loading.webp"),
    });
}

/// The loaded art; `None` only in the very first frame.
pub fn get() -> Option<&'static Theme> {
    THEME.get()
}

fn sliced(image: Handle<Image>, border: BorderRect) -> ImageNode {
    ImageNode::new(image).with_mode(NodeImageMode::Sliced(TextureSlicer {
        border,
        center_scale_mode: SliceScaleMode::Stretch,
        sides_scale_mode: SliceScaleMode::Stretch,
        max_corner_scale: 1.0,
    }))
}

/// A leather-and-brass panel background.
pub fn panel() -> ImageNode {
    sliced(
        get().map(|t| t.panel.clone()).unwrap_or_default(),
        BorderRect::all(24.0),
    )
}

/// A wooden button plate; a button that cannot be used is darkened and greyed.
pub fn button(enabled: bool) -> ImageNode {
    let mut node = sliced(
        get().map(|t| t.button.clone()).unwrap_or_default(),
        BorderRect {
            min_inset: Vec2::new(30.0, 11.0),
            max_inset: Vec2::new(30.0, 11.0),
        },
    );
    node.color = if enabled {
        Color::WHITE
    } else {
        Color::srgb(0.45, 0.42, 0.4)
    };
    node
}

/// A button plate tinted (the picked tab, a highlighted choice).
pub fn button_tinted(tint: Color) -> ImageNode {
    let mut node = button(true);
    node.color = tint;
    node
}
