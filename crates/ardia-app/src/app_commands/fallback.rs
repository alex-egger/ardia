use crate::coordinator::AppCoordinator;

pub(super) fn open_external(app: &AppCoordinator, url: &str) {
    crate::native_ui::shell::open_link(url, app.config().background);
}

pub(super) fn info_string(_key: &str) -> Option<String> {
    None
}

pub fn arrange_in_front(cx: &mut gpui::App) {
    for handle in cx.windows() {
        let _ = handle.update(cx, |_, window, _| window.activate_window());
    }
}

pub fn show_about_panel(_background: bool) {}
