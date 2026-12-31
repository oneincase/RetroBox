//! 后端注册表与优先级链决策 (`BackendRegistry`)。

use super::caps::{EnhancementCaps, TargetPlatform};
use super::options::BackendPreference;
use super::traits::{DefaultPlatformHost, EnhancementBackend, PlatformEnhancementHost};
use std::sync::Arc;

/// 持有当前平台注册的全部可用画质增强后端（原生优先，通用 wgpu/CPU 兜底）。
pub struct BackendRegistry {
    backends: Vec<(Arc<dyn EnhancementBackend>, EnhancementCaps)>,
    host: Arc<dyn PlatformEnhancementHost>,
}

impl BackendRegistry {
    pub fn new(host: Arc<dyn PlatformEnhancementHost>) -> Self {
        Self {
            backends: Vec::new(),
            host,
        }
    }

    pub fn with_default_host() -> Self {
        Self::new(Arc::new(DefaultPlatformHost::default()))
    }

    /// 注册并探测后端能力；探测失败（如驱动缺失）则静默跳过，保证宿主可启动。
    pub fn register(&mut self, backend: Arc<dyn EnhancementBackend>) {
        if let Ok(caps) = backend.probe_capabilities() {
            self.backends.push((backend, caps));
            self.backends
                .sort_by(|a, b| b.1.priority.cmp(&a.1.priority));
        }
    }

    pub fn host(&self) -> &Arc<dyn PlatformEnhancementHost> {
        &self.host
    }

    pub fn available_caps(&self) -> Vec<&EnhancementCaps> {
        self.backends.iter().map(|(_, caps)| caps).collect()
    }

    /// 按偏好与能力需求返回候选后端序列（越靠前优先级越高）。
    pub fn ordered_candidates(
        &self,
        preference: BackendPreference,
        needs_frame_gen: bool,
    ) -> Vec<Arc<dyn EnhancementBackend>> {
        let mut selected: Vec<(Arc<dyn EnhancementBackend>, &EnhancementCaps)> = self
            .backends
            .iter()
            .filter(|(_, caps)| !needs_frame_gen || caps.supports_frame_gen)
            .map(|(b, c)| (Arc::clone(b), c))
            .collect();

        match preference {
            BackendPreference::Auto => {}
            BackendPreference::PlatformNative => {
                selected.sort_by_key(|(_, c)| {
                    let native = !c.backend_id.starts_with("portable.");
                    (!native, std::cmp::Reverse(c.priority))
                });
            }
            BackendPreference::PortableGpu => {
                selected.sort_by_key(|(_, c)| {
                    let portable_gpu = c.backend_id == "portable.wgpu";
                    (!portable_gpu, std::cmp::Reverse(c.priority))
                });
            }
            BackendPreference::PortableCpu => {
                selected.sort_by_key(|(_, c)| {
                    let portable_cpu = c.backend_id == "portable.cpu";
                    (!portable_cpu, std::cmp::Reverse(c.priority))
                });
            }
        }

        selected.into_iter().map(|(b, _)| b).collect()
    }

    pub fn current_platform(&self) -> TargetPlatform {
        self.host.platform()
    }

    /// 释放所有已注册后端持有的空闲 GPU/CPU 中间缓冲，降低游戏退出后的常驻占用。
    pub fn release_all_resources(&self) {
        for (backend, _) in &self.backends {
            backend.release_resources();
        }
    }
}
