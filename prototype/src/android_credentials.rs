#![cfg(target_os = "android")]

use crate::credentials::CredentialStore;
use jni::{
    objects::{JObject, JValue},
    JNIEnv, JavaVM,
};

pub struct AndroidKeystoreStore {
    vm: JavaVM,
    context: JObject<'static>,
}

impl AndroidKeystoreStore {
    /// The Android activity/application context must be supplied by the platform shell.
    /// The context is retained by the Java bridge, so this wrapper only stores a global handle.
    pub unsafe fn from_vm_and_context(vm: JavaVM, context: JObject<'static>) -> Self {
        Self { vm, context }
    }

    fn call(&self, method: &str, key: &str, value: Option<&str>) -> Result<Option<String>, String> {
        let mut env = self.vm.attach_current_thread().map_err(|e| e.to_string())?;
        let class = env
            .find_class("com/retrobox/security/CredentialBridge")
            .map_err(|e| e.to_string())?;
        let key = env.new_string(key).map_err(|e| e.to_string())?;
        let service = env
            .new_string("retrobox.metadata")
            .map_err(|e| e.to_string())?;
        let args = match value {
            Some(value) => {
                let value = env.new_string(value).map_err(|e| e.to_string())?;
                vec![
                    JValue::Object(&self.context),
                    JValue::Object(&service),
                    JValue::Object(&key),
                    JValue::Object(&value),
                ]
            }
            None => vec![
                JValue::Object(&self.context),
                JValue::Object(&service),
                JValue::Object(&key),
            ],
        };
        let result = env.call_static_method(class, method, if value.is_some() { "(Landroid/content/Context;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;" } else { "(Landroid/content/Context;Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;" }, &args).map_err(|e| e.to_string())?;
        if result.l().is_err() {
            return Ok(None);
        }
        let object = result.l().map_err(|e| e.to_string())?;
        if object.is_null() {
            return Ok(None);
        }
        Ok(Some(
            env.get_string((&object).into())
                .map_err(|e| e.to_string())?
                .to_string_lossy()
                .into_owned(),
        ))
    }
}

impl CredentialStore for AndroidKeystoreStore {
    fn get(&self, key: &str) -> Result<Option<String>, String> {
        self.call("get", key, None)
    }
    fn set(&self, key: &str, value: &str) -> Result<(), String> {
        self.call("set", key, Some(value)).map(|_| ())
    }
    fn delete(&self, key: &str) -> Result<(), String> {
        self.call("delete", key, None).map(|_| ())
    }
}
