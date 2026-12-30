# hf-ffi

The engine (`hf-core`) for Kotlin and Swift, through UniFFI 0.33: copies of its interface's types and the
conversions and callbacks that cross the border, and nothing else. Errors cross as `FfiException` in Kotlin.

## Android's Context

The app declares `package app.homeflight.core; object NativeContext { external fun install(context: Context) }`
and calls it after `System.loadLibrary("hf_ffi")`, before it starts the engine (`src/android.rs`). Without it
`netdev` stops asking Android about its networks. Names need none of it: the system resolves them. JNA's `libhf_ffi.so` is that same loaded library.

## Tests

`cargo test -p hf-ffi`; `scripts/verify changed` runs them with the other checks.

## Android library

`scripts/build-android-ffi [--release]` builds `hf-ffi` for `arm64-v8a`, `armeabi-v7a` and `x86_64` with
`cargo ndk`, generates the Kotlin bindings into `crates/hf-ffi/android/src/main/kotlin`, strips the
libraries, packs them with `crates/hf-ffi/android` into one AAR and copies it to
`~/.cache/homeflight/artifacts/hf-ffi-<version>-<short hash>.aar`, whose path it prints. The AAR depends on
`net.java.dev.jna:jna:5.17.0@aar` and has `minSdk` 26.

It needs, and never installs: `cargo-ndk` 4.1.2, an Android NDK pointed to by `ANDROID_NDK_HOME`, a JDK 17
or 21, Gradle 8.13 (for AGP 8.13.2) and the Rust targets `aarch64-linux-android`,
`armv7-linux-androideabi` and `x86_64-linux-android`. It names whatever is missing before building.

The bindings are generated from an unstripped library; only the copies packed into the AAR are stripped. The
`.so` files, the generated Kotlin and Gradle's build directories are ignored by git: the phone builds them
from the `ffi-*` tag and they are never committed.

The `uniffi-bindgen` binary needs the `bindgen` feature, which the phone's library does not carry:

    cargo run -p hf-ffi --features bindgen --bin uniffi-bindgen -- generate <library> --language kotlin --out-dir <dir>

## No trace of who builds it

Both scripts build with `scripts/neutral-paths.sh` and fail if `scripts/check-paths` finds the home folder or the
name of who builds them. The finished app has code of its own, so look at it too, with other names after commas:

    HF_NAMES="Name,Surname" python3 -I scripts/check-paths app-release.apk    # or the .aab, the .ipa

## iOS libraries

`scripts/build-ios-ffi` runs on macOS and builds `hf-ffi` `--release` for `aarch64-apple-ios`,
`aarch64-apple-ios-sim` and `x86_64-apple-ios` twice: with default features (`HomeflightCore`, with the
direct connection) and with `--no-default-features` (`HomeflightCoreLite`, for the app extensions), each in
its own target directory under `~/hf-build/ios-ffi`. `IPHONEOS_DEPLOYMENT_TARGET` is 17.0, as in the iOS
apps. `HomeflightCore` also builds one macOS slice, `x86_64-apple-darwin`, with `MACOSX_DEPLOYMENT_TARGET`
14.0 and without `IPHONEOS_DEPLOYMENT_TARGET`; only for tests, the iPhone app does not carry it, and
`HomeflightCoreLite` has no macOS slice. It lipos the two simulator slices, strips debug information only
(`strip -S`), generates the Swift bindings of each variant with its own FFI module name (`HomeflightCoreFFI`
and `HomeflightCoreLiteFFI`), and makes one XCFramework per variant whose `Headers` folder holds that
variant's header and module map (`module.modulemap`). Both export the same Swift API; a target links only
one of them: the app `HomeflightCore`, the extensions `HomeflightCoreLite`.

It needs, and never installs: Xcode 16 or later (`xcodebuild`), `lipo`, `cargo` 1.95, `git` and the Rust
targets `aarch64-apple-ios`, `aarch64-apple-ios-sim`, `x86_64-apple-ios` and `x86_64-apple-darwin`. It
names whatever is missing before building.

The zip goes to `${HF_ARTIFACTS:-~/hf-build/artifacts}/hf-ffi-ios-<version>-<short hash>.zip` (`HF_ARTIFACTS`
overrides the output folder). It is a local Swift package (iOS 17 and macOS 14; `HomeflightCoreLite` is
valid for iOS only) with products `HomeflightCore` and `HomeflightCoreLite`; its `Package.swift` is
`crates/hf-ffi/ios/Package.swift.in` filled with the version and the iOS major version:

    HomeflightCore.xcframework
    HomeflightCoreLite.xcframework
    Package.swift
    Sources/HomeflightCore/HomeflightCore.swift
    Sources/HomeflightCoreLite/HomeflightCoreLite.swift

The script prints the zip's path, its SHA-256 and the sizes of the two `ios-arm64` libraries. The
XCFrameworks, the generated Swift files and `Package.swift` are never committed: the phone builds them from
the `ffi-*` tag.

The bindings are generated from the unstripped device library with the `bindgen` feature's binary, and each
variant gets its own Swift module and FFI module names through a small global config:

    cargo build --locked --release -p hf-ffi --features bindgen --bin uniffi-bindgen --target-dir <dir>
    uniffi-bindgen generate --language swift --out-dir <dir> --no-format --config <toml> <libhf_ffi.a>

with `[crates.hf_ffi.bindings.swift]` setting `module_name`, `ffi_module_name` and `ffi_module_filename`.
