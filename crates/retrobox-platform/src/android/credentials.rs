#![cfg(target_os = "android")]

use crate::credentials::CredentialStore;
use jni::{
    objects::{GlobalRef, JObject, JString, JValue},
    JNIEnv, JavaVM,
};

pub struct AndroidKeystoreStore {
    vm: JavaVM,
    context: GlobalRef,
    bridge: GlobalRef,
}

impl AndroidKeystoreStore {
    /// Resolve with the application loader even on a Rust-created thread.
    /// Never keep an Activity or a thread-local JNI handle on the worker.
    pub fn from_vm_and_context(
        env: &mut JNIEnv<'_>,
        context: &JObject<'_>,
    ) -> jni::errors::Result<Self> {
        let app = env
            .call_method(
                context,
                "getApplicationContext",
                "()Landroid/content/Context;",
                &[],
            )?
            .l()?;
        let loader = env
            .call_method(&app, "getClassLoader", "()Ljava/lang/ClassLoader;", &[])?
            .l()?;
        let name = env.new_string("com.retrobox.security.CredentialBridge")?;
        let bridge = env
            .call_method(
                &loader,
                "loadClass",
                "(Ljava/lang/String;)Ljava/lang/Class;",
                &[JValue::Object(&name)],
            )?
            .l()?;
        Ok(Self {
            vm: env.get_java_vm()?,
            context: env.new_global_ref(app)?,
            bridge: env.new_global_ref(bridge)?,
        })
    }

    fn call(&self, method: &str, key: &str, value: Option<&str>) -> Result<Option<String>, String> {
        let mut env = self.vm.attach_current_thread().map_err(|e| e.to_string())?;
        let result = env.with_local_frame(8, |env| -> jni::errors::Result<Option<String>> {
            let key = env.new_string(key)?;
            let service = env.new_string("retrobox.metadata")?;
            let value = value.map(|s| env.new_string(s)).transpose()?;
            let mut args = vec![
                JValue::Object(self.context.as_obj()),
                JValue::Object(&service),
                JValue::Object(&key),
            ];
            let signature = if let Some(v) = &value {
                args.push(JValue::Object(v));
                "(Landroid/content/Context;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;"
            } else {
                "(Landroid/content/Context;Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;"
            };
            let object = env.call_static_method(&self.bridge, method, signature, &args)?.l()?;
            if object.is_null() {
                return Ok(None);
            }
            let text = JString::from(object);
            let result = String::from(env.get_string(&text)?);
            Ok(Some(result))
        });
        if env.exception_check().map_err(|e| e.to_string())? {
            env.exception_clear().map_err(|e| e.to_string())?;
            return Err("Android credential bridge failed".into());
        }
        result.map_err(|e| e.to_string())
    }

    fn write(&self, method: &str, key: &str, value: Option<&str>) -> Result<(), String> {
        match self.call(method, key, value)?.as_deref() {
            Some("ok") => Ok(()),
            _ => Err("Android credential update failed".into()),
        }
    }
}

impl CredentialStore for AndroidKeystoreStore {
    fn get(&self, key: &str) -> Result<Option<String>, String> {
        self.call("get", key, None)
    }
    fn set(&self, key: &str, value: &str) -> Result<(), String> {
        self.write("set", key, Some(value))
    }
    fn delete(&self, key: &str) -> Result<(), String> {
        self.write("delete", key, None)
    }
}
