//! Android's `Context`, handed to `ndk-context`, where `netdev` takes it from.
//!
//! Kotlin declares `object NativeContext { external fun install(context: Context) }` in the package
//! `app.homeflight.core` and calls it once `System.loadLibrary("hf_ffi")` has run, before the engine
//! starts: without it `netdev` stops asking Android for good.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Mutex, PoisonError};

use jni::objects::JObject;
use jni::{Env, EnvUnowned, jni_sig, jni_str};

/// Whether the context has been handed over: `ndk-context` panics if it is given twice.
static INSTALLED: Mutex<bool> = Mutex::new(false);

/// `NativeContext.install(context)`. It does nothing with a null context or after the first success,
/// and neither a panic nor a Java exception reaches the caller.
// SAFETY: this is the one definition of the symbol the JVM looks up for that Kotlin method, and its
// signature is the JNI one for an `object`'s method: the environment, the instance and the argument.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_homeflight_core_NativeContext_install<'local>(
    mut env: EnvUnowned<'local>,
    _instance: JObject<'local>,
    context: JObject<'local>,
) {
    let _ = env
        .with_env_no_catch(|env| {
            // A failure leaves nothing to tell the app: `netdev` then does without.
            let _ = catch_unwind(AssertUnwindSafe(|| install(env, &context)));
            env.exception_clear();
            Ok::<(), jni::errors::Error>(())
        })
        .into_outcome();
}

/// Hands the application's context to iroh, once per process.
fn install(env: &mut Env<'_>, context: &JObject<'_>) -> jni::errors::Result<()> {
    if context.is_null() {
        return Ok(());
    }
    // Held until the end, so that of two threads at once only one installs.
    let mut installed = INSTALLED.lock().unwrap_or_else(PoisonError::into_inner);
    if *installed {
        return Ok(());
    }
    let application = env
        .call_method(
            context,
            jni_str!("getApplicationContext"),
            jni_sig!("()Landroid/content/Context;"),
            &[],
        )?
        .l()?;
    let chosen = if application.is_null() {
        context
    } else {
        &application
    };
    let vm = env.get_java_vm()?;
    // Never deleted: iroh and netdev use it until the process ends.
    let global = env.new_global_ref(chosen)?.into_raw();
    // Set first: if ndk-context panics, it has a context already and must not be given another.
    *installed = true;
    // SAFETY: `vm` is the running JVM, which lives as long as the process, and `global` is a global
    // reference to a `Context` that is never deleted. `INSTALLED` keeps this to one call.
    unsafe {
        iroh::dns::install_android_jni_context(vm.get_raw().cast(), global.cast());
    }
    Ok(())
}
