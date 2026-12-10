//! Android-only JNI glue that UniFFI cannot express (it passes no `JNIEnv`).

use jni::objects::{JClass, JObject};
use jni::JNIEnv;

/// Hand `rustls-platform-verifier` the app `Context`. Must run once, before the
/// first TLS handshake (the core's first request): call it from
/// `Application.onCreate`. Kotlin side: class `dev.jait.core.NativeInit`,
/// `@JvmStatic external fun init(context: Context)`, after
/// `System.loadLibrary("jait_ffi")`.
#[no_mangle]
pub extern "system" fn Java_dev_jait_core_NativeInit_init(mut env: JNIEnv, _class: JClass, context: JObject) {
    if let Err(e) = rustls_platform_verifier::android::init_with_env(&mut env, context) {
        let _ = env.throw_new("java/lang/IllegalStateException", format!("rustls-platform-verifier init failed: {e:?}"));
    }
}
