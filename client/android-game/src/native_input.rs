//! Text entry through Android's own dialog. The soft keyboard of a GameActivity opens and closes on its own, so a
//! tap on a field asks `MainActivity.showTextPrompt` (a dialog with a real `EditText`), and the answer comes back
//! through `nativeTextResult`. Elsewhere there is no dialog: fields take keys directly (see `textinput`).

use std::sync::Mutex;

/// The answer to the last dialog: (text, accepted).
static ANSWER: Mutex<Option<(String, bool)>> = Mutex::new(None);

/// Is there a native dialog to ask (Android)?
pub const AVAILABLE: bool = cfg!(target_os = "android");

/// Open the dialog. False if it could not be opened.
#[cfg(target_os = "android")]
pub fn prompt(title: &str, initial: &str, max: usize) -> bool {
    use jni::{
        JavaVM,
        objects::{JObject, JValue},
    };
    let Some(app) = bevy::android::ANDROID_APP.get() else {
        return false;
    };
    let run = || -> Result<(), jni::errors::Error> {
        // SAFETY: the pointers come from android-activity and stay valid while the activity lives.
        let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) }?;
        let mut env = vm.attach_current_thread()?;
        let activity = unsafe { JObject::from_raw(app.activity_as_ptr().cast()) };
        let title = env.new_string(title)?;
        let initial = env.new_string(initial)?;
        env.call_method(
            &activity,
            "showTextPrompt",
            "(Ljava/lang/String;Ljava/lang/String;I)V",
            &[
                JValue::Object(&title),
                JValue::Object(&initial),
                JValue::Int(i32::try_from(max).unwrap_or(32)),
            ],
        )?;
        Ok(())
    };
    run().is_ok()
}

#[cfg(not(target_os = "android"))]
pub fn prompt(_title: &str, _initial: &str, _max: usize) -> bool {
    false
}

/// Hand a PNG and a line of text to Android's share sheet. False when there is no share sheet (the desktop).
#[cfg(target_os = "android")]
pub fn share_image(path: &std::path::Path, text: &str) -> bool {
    use jni::{
        JavaVM,
        objects::{JObject, JValue},
    };
    let Some(app) = bevy::android::ANDROID_APP.get() else {
        return false;
    };
    let run = || -> Result<(), jni::errors::Error> {
        // SAFETY: as in `prompt`.
        let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) }?;
        let mut env = vm.attach_current_thread()?;
        let activity = unsafe { JObject::from_raw(app.activity_as_ptr().cast()) };
        let path = env.new_string(path.to_string_lossy())?;
        let text = env.new_string(text)?;
        env.call_method(
            &activity,
            "shareImage",
            "(Ljava/lang/String;Ljava/lang/String;)V",
            &[JValue::Object(&path), JValue::Object(&text)],
        )?;
        Ok(())
    };
    run().is_ok()
}

#[cfg(not(target_os = "android"))]
pub fn share_image(_path: &std::path::Path, _text: &str) -> bool {
    false
}

/// The answer of the last Google sign-in: (a server auth code or a reason, ok).
static GOOGLE: Mutex<Option<(String, bool)>> = Mutex::new(None);

/// Ask Android to sign in to Google Play Games and fetch a server auth code for `client_id`. False if it could
/// not be started (the desktop, or no activity).
#[cfg(target_os = "android")]
pub fn google_sign_in(client_id: &str) -> bool {
    use jni::{
        JavaVM,
        objects::{JObject, JValue},
    };
    let Some(app) = bevy::android::ANDROID_APP.get() else {
        return false;
    };
    let run = || -> Result<(), jni::errors::Error> {
        // SAFETY: as in `prompt`.
        let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) }?;
        let mut env = vm.attach_current_thread()?;
        let activity = unsafe { JObject::from_raw(app.activity_as_ptr().cast()) };
        let id = env.new_string(client_id)?;
        env.call_method(
            &activity,
            "googleSignIn",
            "(Ljava/lang/String;)V",
            &[JValue::Object(&id)],
        )?;
        Ok(())
    };
    run().is_ok()
}

#[cfg(not(target_os = "android"))]
pub fn google_sign_in(_client_id: &str) -> bool {
    false
}

pub fn take_google_answer() -> Option<(String, bool)> {
    GOOGLE.lock().ok()?.take()
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_theopenlands_game_MainActivity_nativeGoogleResult(
    mut env: jni::JNIEnv,
    _class: jni::objects::JClass,
    text: jni::objects::JString,
    ok: jni::sys::jboolean,
) {
    let text: String = env.get_string(&text).map(Into::into).unwrap_or_default();
    if let Ok(mut answer) = GOOGLE.lock() {
        *answer = Some((text, ok != 0));
    }
}

/// The dialog's answer, once, if there is one.
pub fn take_answer() -> Option<(String, bool)> {
    ANSWER.lock().ok()?.take()
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_theopenlands_game_MainActivity_nativeTextResult(
    mut env: jni::JNIEnv,
    _class: jni::objects::JClass,
    text: jni::objects::JString,
    ok: jni::sys::jboolean,
) {
    let text: String = env.get_string(&text).map(Into::into).unwrap_or_default();
    if let Ok(mut answer) = ANSWER.lock() {
        *answer = Some((text, ok != 0));
    }
}
