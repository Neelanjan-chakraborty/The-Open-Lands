//! Google Play Games sign-in. "Link" ties this account to the player's Google account; "Sign in" (from the home
//! screen) switches this device to the account that was linked earlier, for a new phone or a reinstall. On Android the
//! sign-in goes through `MainActivity.googleSignIn`; on a dev server (client id `dev`) a code is made up locally, so
//! the flow can be tried on the desktop.

use bevy::prelude::*;

use crate::{
    api::{Api, Command, Session},
    native_input,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Intent {
    Link,
    Login,
}

#[derive(Resource, Default)]
pub struct Google {
    waiting: Option<Intent>,
}

pub struct GooglePlugin;

impl Plugin for GooglePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Google>().add_systems(Update, drive);
    }
}

/// Start a sign-in for `intent`.
pub fn begin(google: &mut Google, session: &Session, api: &Api, intent: Intent) {
    let s = &session.state;
    let Some(client_id) = s.google_client_id.clone().filter(|_| s.google_enabled) else {
        api.send(Command::Toast {
            text: "Google sign-in is not set up on this server".into(),
        });
        return;
    };
    if client_id == "dev" {
        // a dev server takes any `dev:<subject>` code
        let subject = std::env::var("TOL_GOOGLE_SUBJECT")
            .ok()
            .or_else(|| s.player_id.map(|p| p.simple().to_string()))
            .unwrap_or_default();
        send(api, intent, format!("dev:{subject}"));
    } else if native_input::google_sign_in(&client_id) {
        google.waiting = Some(intent);
    } else {
        api.send(Command::Toast {
            text: "Google sign-in needs the Android app".into(),
        });
    }
}

fn send(api: &Api, intent: Intent, code: String) {
    api.send(match intent {
        Intent::Link => Command::LinkGoogle { code },
        Intent::Login => Command::GoogleLogin { code },
    });
}

fn drive(mut google: ResMut<Google>, api: Res<Api>) {
    let Some((text, ok)) = native_input::take_google_answer() else {
        return;
    };
    let Some(intent) = google.waiting.take() else {
        return;
    };
    if ok {
        send(&api, intent, text);
    } else {
        api.send(Command::Toast { text });
    }
}
