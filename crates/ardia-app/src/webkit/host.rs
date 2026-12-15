use crate::coordinator::AppCoordinator;
#[cfg(target_os = "macos")]
use ardia_state::TabId;
use ardia_webkit::host::{Host, PageHost};

struct Adapter;

pub(super) fn install() {
    ardia_webkit::host::install(&Adapter);
}

impl Host for Adapter {
    fn coordinator(&self) -> Option<std::sync::Arc<dyn PageHost>> {
        Some(super::notifications::coordinator()?)
    }

    #[cfg(target_os = "macos")]
    fn native(&self) -> &dyn ardia_webkit::host::NativeHost {
        self
    }
}

impl PageHost for AppCoordinator {
    fn capture(&self, profile: String, origin: String, id: u64) {
        self.post(move |c| {
            c.load_webkit_answers(&profile, &origin, move |c| {
                c.webkit_capture_answers_loaded(id)
            })
        });
    }

    #[cfg(target_os = "macos")]
    fn can_go_back(&self, tab: &TabId) -> bool {
        self.store()
            .snapshot()
            .tab(tab.as_str())
            .is_some_and(|t| t.live.can_go_back)
    }

    #[cfg(target_os = "macos")]
    fn search_engine(&self) -> (String, String) {
        let engine = self.store().snapshot().default_search_engine();
        (engine.name, engine.id)
    }

    #[cfg(target_os = "macos")]
    fn load_answers(&self, profile: String, origin: String, done: Box<dyn FnOnce() + Send>) {
        self.post(move |c| c.load_webkit_answers(&profile, &origin, move |_| done()));
    }

    #[cfg(target_os = "macos")]
    fn load_policy(&self, profile: String, origin: String, done: Box<dyn FnOnce() + Send>) {
        self.post(move |c| c.load_webkit_policy(&profile, &origin, done));
    }

    #[cfg(target_os = "macos")]
    fn display(&self, tab: TabId, origin: String, frame_origin: String) {
        self.post(move |c| c.webkit_display_request(&tab, origin, frame_origin));
    }

    #[cfg(target_os = "macos")]
    fn drop_capture(&self, tab: TabId, ids: Vec<String>) {
        self.post(move |c| c.webkit_capture_dropped(&tab, ids));
    }
}

#[cfg(target_os = "macos")]
impl ardia_webkit::host::NativeHost for Adapter {
    fn selection_open_mode(
        &self,
        platform: bool,
        shift: bool,
        alt: bool,
    ) -> super::context_menu::OpenMode {
        use super::context_menu::OpenMode;
        use ardia_ui::pages::bookmarks::open::OpenMode as Mode;
        match ardia_ui::site::selection_open_mode(platform, shift, alt) {
            Mode::Current => OpenMode::Current,
            Mode::Background => OpenMode::Background,
            Mode::Foreground => OpenMode::Foreground,
            Mode::Window => OpenMode::Window,
            Mode::Incognito => OpenMode::Incognito,
            Mode::Split => OpenMode::Split,
        }
    }

    fn page_gone(&self, tab: &TabId) -> bool {
        super::media::page_gone(tab)
    }

    fn held(&self, handle: ardia_engine::NativeViewHandle, held: bool) {
        use ardia_ui::window::native_views;
        if let native_views::HeldRelease::Deferred(moved) =
            native_views::set_held_elsewhere(handle, held)
        {
            super::telemetry::note_webkit_count_for(moved.as_ref(), "fullscreenMovedWithTab");
        }
    }

    fn retired(&self, handle: ardia_engine::NativeViewHandle) {
        use ardia_ui::window::native_views;
        native_views::set_held_elsewhere(handle, false);
        native_views::page_retired(handle);
    }

    fn navigated(&self, tab: &TabId) {
        crate::control_ops::challenge::navigated(tab);
    }

    fn pip_return(&self, needs_activation: bool) {
        crate::pip_activation::claim_webkit_return(needs_activation);
    }

    fn open_external(&self, url: &str, from: Option<TabId>) {
        let opening = ardia_engine::macos::platform::open_external_url(url);
        let Some(coordinator) = super::notifications::coordinator() else {
            return;
        };
        let url = url.to_owned();
        coordinator.spawn_under(crate::counted::token(), async move {
            match opening.await {
                Ok(true) => Adapter.external_opened(&url, from),
                Ok(false) => {}
                Err(problem) => log::warn!("an external link didn't open: {problem}"),
            }
        });
    }

    fn external_opened(&self, url: &str, from: Option<TabId>) {
        if crate::little_handoff::is_app_link(url) {
            crate::little_handoff::app_link_opened_from(from);
        }
    }

    fn forget_asks(&self, tab: &TabId) -> Vec<String> {
        super::notifications::forget_asks(tab)
    }

    fn prime(&self, profile: &str) {
        super::notifications::prime(profile);
    }

    fn worker_notification(
        &self,
        note: super::notifications::WorkerNote,
        register: ardia_webkit::host::RegisterWorker,
    ) {
        super::notifications::worker_notification(note, register);
    }

    fn open_worker_window(
        &self,
        profile: &str,
        origin: Option<&str>,
        held: &str,
        url: &str,
    ) -> bool {
        super::notifications::open_worker_window(profile, origin, held, url)
    }
}
