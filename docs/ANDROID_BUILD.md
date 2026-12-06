# Android Build

The Android client is a Rust `cdylib` built with Bevy and loaded by a GameActivity host. The Gradle project lives in `client/android-game/android`.

## Required toolchain

| Tool | Version |
| --- | --- |
| Rust | 1.97.1 (pinned by `rust-toolchain.toml`) |
| Android target | `aarch64-linux-android` |
| cargo-ndk | 4.1.2 |
| Android SDK platform | 37 |
| Android NDK | 28.2.13676358 |
| JDK | 21 |
| Gradle | 9.8.0 (wrapper included) |
| Android Gradle Plugin | 9.4.1 |
| games-activity | 4.4.2 |
| minSdk | 26 |
| compileSdk / targetSdk | 37 |

Install Rust pieces:

```sh
rustup toolchain install 1.97.1
rustup target add aarch64-linux-android --toolchain 1.97.1
rustup component add rustfmt clippy --toolchain 1.97.1
cargo install cargo-ndk --version 4.1.2 --locked
```

Install SDK, NDK, and JDK through Android Studio or the command-line tools. The examples below use Homebrew paths on macOS.

```sh
export ANDROID_HOME="/opt/homebrew/share/android-commandlinetools"
export ANDROID_NDK_ROOT="$ANDROID_HOME/ndk/28.2.13676358"
export JAVA_HOME="/opt/homebrew/opt/openjdk@21/libexec/openjdk.jdk/Contents/Home"
export PATH="$HOME/.cargo/bin:$JAVA_HOME/bin:$PATH"
```

If your SDK is elsewhere, use that path. Confirm the NDK exists:

```sh
ls "$ANDROID_NDK_ROOT/toolchains/llvm/prebuilt"
```

## Build the native library

From the repository root:

```sh
cargo ndk -t arm64-v8a -P 26 \
  -o client/android-game/android/app/src/main/jniLibs \
  build -p tol-client --release
```

This writes `libthe_open_lands.so` into `app/src/main/jniLibs/arm64-v8a/`. The library name must match both:

- `[lib] name = "the_open_lands"` in `client/android-game/Cargo.toml`.
- `System.loadLibrary("the_open_lands")` in `MainActivity.java`.
- `android.app.lib_name` = `the_open_lands` in `AndroidManifest.xml`.

For a faster unoptimized build during development, omit `--release`.

## Build the APK

```sh
cd client/android-game/android
./gradlew assembleDebug
```

Output:

```
client/android-game/android/app/build/outputs/apk/debug/app-debug.apk
```

Install on a connected device:

```sh
adb install -r app/build/outputs/apk/debug/app-debug.apk
```

## Desktop run

The same Bevy library builds for desktop:

```sh
cargo run -p tol-client
```

The desktop binary calls the library entry point, which carries `#[bevy_main]` for Android.

## How the pieces fit

- `client/android-game/src/lib.rs` contains the Bevy `App`, title UI, and procedurally drawn hex backdrop. It is compiled as both `lib` and `cdylib`.
- `#[bevy_main]` generates the Android entry point (`android_main`) and stores the `AndroidApp` handle.
- `MainActivity` extends `com.google.androidgamesdk.GameActivity` and loads the native library before the activity starts.
- Gradle packages `assets/` from the repository root into the APK. The client does not currently require custom assets; the default font is embedded by Bevy.
- `abiFilters` is set to `arm64-v8a`, matching the single cargo-ndk target.

## Troubleshooting

**`libthe_open_lands.so` not found at runtime.** Confirm the cargo-ndk output directory matches `app/src/main/jniLibs`, the ABI is `arm64-v8a`, and the library name matches `System.loadLibrary`.

**NDK not found.** `cargo ndk` uses `ANDROID_NDK_HOME`, `ANDROID_NDK_ROOT`, or the SDK's `ndk/` directory. Set `ANDROID_NDK_ROOT` explicitly.

**Unsupported compileSdk warning.** `gradle.properties` contains `android.suppressUnsupportedCompileSdk=37` for older AGP patch releases. AGP 9.4.1 supports API 37.

**Gradle uses the wrong Java.** Set `JAVA_HOME` to JDK 21 before running `./gradlew`. Verify with `./gradlew -version`.

**Stale native library after Rust changes.** Re-run the `cargo ndk` command before `./gradlew assembleDebug`. Gradle does not invoke Cargo.

**Clean build.** Remove `client/android-game/android/.gradle`, `app/build`, and the generated `jniLibs/arm64-v8a` directory, then rebuild both steps.

## Release builds

Release signing is intentionally not configured. Add a keystore through local Gradle properties or environment variables, configure a `release` signing config, and never commit keystores or passwords. Keep `minifyEnabled false` until ProGuard rules are validated against the JNI and GameActivity surface.

## Live state (SpacetimeDB mirror)

`tol-client` depends on `spacetime/tol-stdb-client`. For a build that connects, export the dev values before `cargo ndk` (see `docs/SPACETIMEDB.md`):

```sh
read P E M <<< "$(python3 scripts/stdb-device-driver.py link <player-uuid>)"
export TOL_LIVE_URL=http://<mac-lan-ip>:3000 TOL_LIVE_DB=tol-mirror-test \
       TOL_LIVE_PLAYER=$P TOL_LIVE_EXPIRES=$E TOL_LIVE_MAC=$M
```

Without them the app builds and shows "live state off". The manifest requires `INTERNET`.

These values are a development credential compiled into the binary. A release build (`--release`) with `TOL_LIVE_MAC` set **fails** (`client/android-game/build.rs`) unless you also export `TOL_LIVE_ALLOW_DEV=1`; use that only for local device tests, never for a build you distribute. The built `.so` and APK are git-ignored.
