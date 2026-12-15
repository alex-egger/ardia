#[cfg(target_os = "macos")]
use ardia_state::TabId;
use std::sync::{Arc, OnceLock};

pub trait PageHost: Send + Sync {
    fn capture(&self, profile: String, origin: String, id: u64);
    #[cfg(target_os = "macos")]
    fn can_go_back(&self, tab: &TabId) -> bool;
    #[cfg(target_os = "macos")]
    fn search_engine(&self) -> (String, String);
    #[cfg(target_os = "macos")]
    fn load_answers(&self, profile: String, origin: String, done: Box<dyn FnOnce() + Send>);
    #[cfg(target_os = "macos")]
    fn load_policy(&self, profile: String, origin: String, done: Box<dyn FnOnce() + Send>);
    #[cfg(target_os = "macos")]
    fn display(&self, tab: TabId, origin: String, frame_origin: String);
    #[cfg(target_os = "macos")]
    fn drop_capture(&self, tab: TabId, ids: Vec<String>);
}

pub trait Host: Sync {
    fn coordinator(&self) -> Option<Arc<dyn PageHost>>;
    #[cfg(target_os = "macos")]
    fn native(&self) -> &dyn NativeHost;
}

static HOST: OnceLock<&'static dyn Host> = OnceLock::new();

pub fn install(host: &'static dyn Host) {
    let _ = HOST.set(host);
}

pub(crate) fn coordinator() -> Option<Arc<dyn PageHost>> {
    HOST.get()?.coordinator()
}

#[cfg(target_os = "macos")]
pub(crate) fn current() -> Option<&'static dyn NativeHost> {
    Some(HOST.get()?.native())
}

#[cfg(target_os = "macos")]
pub type RegisterWorker =
    Box<dyn FnOnce(&crate::notification_workers::WorkerNote, &str) -> Option<String>>;

#[cfg(target_os = "macos")]
pub trait NativeHost {
    fn selection_open_mode(
        &self,
        platform: bool,
        shift: bool,
        alt: bool,
    ) -> crate::context_menu::OpenMode;
    fn page_gone(&self, tab: &TabId) -> bool;
    fn held(&self, handle: ardia_engine::NativeViewHandle, held: bool);
    fn retired(&self, handle: ardia_engine::NativeViewHandle);
    fn navigated(&self, tab: &TabId);
    fn pip_return(&self, needs_activation: bool);
    fn open_external(&self, url: &str, from: Option<TabId>);
    fn external_opened(&self, url: &str, from: Option<TabId>);
    fn forget_asks(&self, tab: &TabId) -> Vec<String>;
    fn prime(&self, profile: &str);
    fn worker_notification(
        &self,
        note: crate::notification_workers::WorkerNote,
        register: RegisterWorker,
    );
    fn open_worker_window(
        &self,
        profile: &str,
        origin: Option<&str>,
        held: &str,
        url: &str,
    ) -> bool;
}
