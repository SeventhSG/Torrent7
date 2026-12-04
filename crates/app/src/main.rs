//! Torrent7. Startup, shutdown and the wiring between the interface and the app.

#![windows_subsystem = "windows"]

mod actions;
mod app;
mod instance;
mod pages;
mod platform;
mod uistate;
mod view;

use std::{cell::Cell, time::Duration};

use slint::{
    CloseRequestResponse, ComponentHandle, Timer, TimerMode,
    winit_030::{EventResult, WinitWindowAccessor, winit},
};
use t7_core::{log, paths, settings::Settings};
use t7_engine::service::Service;

use crate::app::{App, later, with};

slint::include_modules!();

fn main() {
    let args: Vec<String> =
        std::env::args().skip(1).filter(|a| !a.starts_with("--")).collect();
    // Starting minimised to the tray, for launching with the system.
    let hidden = std::env::args().any(|a| a == "--hidden");
    let dir = match platform::quiet() {
        // A test run never reads or writes the real list.
        Some(_) => paths::DataDir::at(
            std::env::var_os("T7_QUIET_DATA")
                .map_or_else(|| std::env::temp_dir().join("t7-quiet"), Into::into),
        ),
        None => paths::data_dir().clone(),
    };
    // Clicking a magnet link starts a second copy. Hand the link to the one running.
    if platform::quiet().is_none() && instance::hand_over(&args) {
        return;
    }
    log::init(&dir);
    std::panic::set_hook(Box::new(|info| log::error(&format!("panic: {info}"))));
    if let Err(e) = run(dir, args, hidden) {
        log::error(&format!("could not start: {e}"));
        if platform::quiet().is_some() {
            return;
        }
        rfd::MessageDialog::new()
            .set_title("Torrent7 could not start")
            .set_description(e)
            .set_level(rfd::MessageLevel::Error)
            .show();
    }
}

fn select_backend() -> Result<(), String> {
    let mut selector = slint::BackendSelector::new().backend_name("winit".into()).renderer_name("software".into());
    if let Some((x, y)) = platform::quiet() {
        selector = selector.with_winit_window_attributes_hook(move |a| {
            a.with_active(false).with_position(winit::dpi::PhysicalPosition::new(x, y))
        });
    }
    selector.select().map_err(|e| e.to_string())
}

fn run(dir: paths::DataDir, args: Vec<String>, hidden: bool) -> Result<(), String> {
    select_backend()?;
    let quiet = platform::quiet().is_some();
    // Listen before the engine starts, so a quick second launch cannot start a second one.
    // What arrives waits in the event loop until the app exists.
    if !quiet {
        let listening = instance::listen(|line| {
            later(move |app| {
                app.show_window();
                if !line.is_empty() {
                    app.add_text(&line, false);
                }
            });
        });
        if !listening && instance::hand_over(&args) {
            return Ok(());
        }
        if !dir.portable {
            platform::identify(&dir.cache());
        }
    }

    let mut settings = Settings::load(&dir);
    let mut bind = None;
    if quiet {
        settings.dht = false;
        settings.local_peer_discovery = false;
        settings.port_forwarding = false;
        settings.tracker_boost = false;
        bind = Some("127.0.0.1".to_string());
    } else if let Err(e) = settings.save(&dir) {
        log::warn(&format!("settings: {e}"));
    }
    let service = Service::start(settings, dir.clone(), bind).map_err(|e| {
        format!("{e}\n\nAnother program may be using the same port. Change ListenPort in settings.json and start again.")
    })?;

    let ui = AppWindow::new().map_err(|e| e.to_string())?;
    let tray = Tray::new().map_err(|e| e.to_string())?;
    platform::add_font_fallbacks();
    ui.global::<Theme>().set_motion(platform::motion_allowed());

    let app = App::new(service, ui.clone_strong(), tray.clone_strong(), dir);
    let (width, height) = (app.state.width as f32, app.state.height as f32);
    ui.window().set_size(slint::LogicalSize::new(width, height));
    if !quiet {
        if let (Some(x), Some(y)) = (app.state.x, app.state.y)
            && platform::on_screen(x as i32, y as i32)
        {
            ui.window().set_position(slint::PhysicalPosition::new(x as i32, y as i32));
        }
        if app.state.maximized {
            ui.window().set_maximized(true);
        }
    }
    app::install(app);
    wire(&ui);
    wire_tray(&tray);
    with(|app| {
        app.start();
        app.load_settings();
        app.refresh_tray();
        if platform::quiet().is_none() {
            app.check_for_updates();
        } else {
            quiet_view(app);
        }
    });

    let timer = Timer::default();
    timer.start(TimerMode::Repeated, Duration::from_secs(1), || with(App::tick));

    // Some Linux desktops have no tray. Without one, closing the window has to quit.
    let has_tray = !quiet
        && match tray.show() {
            Ok(()) => true,
            Err(e) => {
                log::warn(&format!("no tray icon: {e}"));
                false
            }
        };
    let has_tray = has_tray && platform::has_tray_host();
    with(|app| app.has_tray = has_tray);
    if !hidden || !has_tray {
        ui.show().map_err(|e| e.to_string())?;
        ui.invoke_focus_keys();
    }
    with(|app| {
        for arg in &args {
            app.add_text(arg, false);
        }
    });
    slint::run_event_loop_until_quit().map_err(|e| e.to_string())?;

    timer.stop();
    if let Some(mut app) = app::take() {
        app.service.shutdown();
        log::info("quit");
        if let Some(action) = app.power_after_quit {
            platform::power(action);
        }
    }
    Ok(())
}

/// Test only: `T7_QUIET_VIEW` opens a screen that would otherwise need a click.
fn quiet_view(app: &mut App) {
    match std::env::var("T7_QUIET_VIEW").unwrap_or_default().as_str() {
        "speed" => {
            app.ui.set_page(1);
            app.show_speed_page();
        }
        "settings" => app.ui.set_page(2),
        "link" => app.ui.set_dialog(1),
        "create" => app.open_create(),
        view @ ("details" | "files") => {
            app.ui.set_details_tab(i32::from(view == "files"));
            Timer::single_shot(Duration::from_millis(1500), || {
                with(|app| {
                    if let Some(id) = app.visible.last().cloned() {
                        app.select(vec![id]);
                    }
                });
            });
        }
        _ => {}
    }
}

/// Keeps the window's size and the columns for next time.
fn remember(app: &mut App) {
    let window = app.ui.window();
    // Hidden or minimised windows report nonsense, so what was last seen is kept.
    if platform::quiet().is_some() || !window.is_visible() || window.is_minimized() {
        app.state.details_height = f64::from(app.ui.get_details_height());
        app.state.tidy();
        app.state.save(&app.dir);
        return;
    }
    app.state.maximized = window.is_maximized();
    if !app.state.maximized {
        let position = window.position();
        app.state.x = Some(f64::from(position.x));
        app.state.y = Some(f64::from(position.y));
        let size = window.size().to_logical(window.scale_factor());
        if size.width > 0.0 {
            app.state.width = f64::from(size.width);
            app.state.height = f64::from(size.height);
        }
    }
    app.state.details_height = f64::from(app.ui.get_details_height());
    app.state.tidy();
    app.state.save(&app.dir);
}

/// Stops transfers cleanly. Saving can take a few seconds after the loop ends, and a window
/// that no longer answers is worse than none, so everything leaves the screen first.
pub fn quit() {
    // Posted rather than run here, so it also works from inside the app's own tick.
    later(|app| {
        if app.quitting {
            return;
        }
        app.quitting = true;
        remember(app);
        let _ = app.ui.hide();
        let _ = app.tray.hide();
        Timer::single_shot(Duration::from_millis(60), || {
            let _ = slint::quit_event_loop();
        });
    });
}

macro_rules! on {
    ($ui:ident . $callback:ident ( $($arg:ident),* ) $app:ident => $body:expr) => {
        $ui.$callback(move |$($arg),*| with(|$app| { $body; }));
    };
}

fn wire(ui: &AppWindow) {
    ui.window().on_close_requested(|| {
        let mut keep = true;
        with(|app| {
            remember(app);
            keep = app.service.settings.close_to_tray && app.has_tray;
        });
        if keep {
            CloseRequestResponse::HideWindow
        } else {
            quit();
            CloseRequestResponse::KeepWindowShown
        }
    });

    // Dropped files and coming back to the window only reach us through winit.
    let dropped = Cell::new(false);
    ui.window().on_winit_window_event(move |_, event| {
        use winit::event::WindowEvent;
        match event {
            WindowEvent::HoveredFile(_) => later(|app| app.ui.set_drop_hover(true)),
            WindowEvent::HoveredFileCancelled => later(|app| app.ui.set_drop_hover(false)),
            WindowEvent::DroppedFile(path) => {
                dropped.set(true);
                let path = path.to_string_lossy().into_owned();
                later(move |app| {
                    app.ui.set_drop_hover(false);
                    app.add_text(&path, false);
                });
            }
            WindowEvent::Focused(true) => later(|app| app.offer_clipboard()),
            _ => {}
        }
        EventResult::Propagate
    });

    on!(ui.on_pick_filter(i) app => {
        app.filter = (i.max(0) as usize).min(view::FILTERS.len() - 1);
        app.ui.set_filter(app.filter as i32);
        app.ui.set_page(0);
        app.refresh();
    });
    on!(ui.on_open_page(page) app => {
        app.ui.set_page(page);
        if page == 1 {
            app.show_speed_page();
        } else if page == 2 && !app.ui.get_settings_dirty() {
            app.load_settings();
        }
    });
    on!(ui.on_search_edited(text) app => {
        app.search = text.to_string();
        app.refresh_rows();
    });
    on!(ui.on_set_slow(on_) app => app.set_slow_mode(on_));

    on!(ui.on_sort(column) app => {
        let name = uistate::COLUMNS.get(column as usize).map(|c| c.0.to_string());
        if app.state.sort_column == name {
            app.state.sort_descending = !app.state.sort_descending;
        } else {
            app.state.sort_column = name;
            app.state.sort_descending = false;
        }
        app.refresh_columns();
        app.refresh_rows();
    });
    on!(ui.on_resize_column(column, width) app => {
        let name = uistate::COLUMNS.get(column as usize).map(|c| c.0);
        if let Some(c) = app.state.columns.iter_mut().find(|c| Some(c.header.as_str()) == name) {
            c.width = width.clamp(48.0, 600.0);
        }
        app.refresh_columns();
    });
    on!(ui.on_move_column(column, by) app => {
        if let Some(c) = uistate::COLUMNS.get(column as usize) {
            app.state.move_column(c.0, by);
        }
        app.refresh_columns();
    });
    on!(ui.on_toggle_column(column) app => {
        let name = uistate::COLUMNS.get(column as usize).map(|c| c.0);
        if let Some(c) = app.state.columns.iter_mut().find(|c| Some(c.header.as_str()) == name) {
            c.visible = !c.visible;
        }
        app.refresh_columns();
        app.refresh_rows();
    });

    on!(ui.on_row_pressed(id, ctrl, shift) app => app.press_row(id.to_string(), ctrl, shift));
    on!(ui.on_row_open(id) app => {
        app.select(vec![id.to_string()]);
        app.action("open-folder");
    });
    on!(ui.on_action(name) app => app.action(&name));
    on!(ui.on_key_command(name) app => key_command(app, &name));

    on!(ui.on_details_tab_changed(_tab) app => app.refresh_details(false));
    on!(ui.on_set_limits() app => app.set_torrent_limits());
    on!(ui.on_set_sequential(on_) app => {
        if let Some(id) = app.selection.first().cloned() {
            app.service.set_sequential(&id, on_);
        }
    });
    on!(ui.on_copy_hash() app => app.copy_hash());
    on!(ui.on_include_file(path, on_) app => app.set_file_wanted(Some(path.as_str()), on_));
    on!(ui.on_include_all(on_) app => app.set_file_wanted(None, on_));
    on!(ui.on_file_priority(path, index) app => app.set_file_priority(&path, index));
    on!(ui.on_open_file(path) app => app.open_file(&path));

    on!(ui.on_dialog_dismissed() app => {
        match app.ui.get_dialog() {
            2 => app.cancel_add(),
            5 => app.cancel_countdown(),
            _ => {}
        }
        app.ui.set_dialog(0);
        app.ui.invoke_focus_keys();
        app.next_source();
    });
    on!(ui.on_link_accept() app => {
        let text = app.ui.get_link_text();
        app.ui.set_dialog(0);
        app.ui.invoke_focus_keys();
        app.add_text(&text, false);
    });
    on!(ui.on_add_browse() app => browse_for_add(app));
    on!(ui.on_add_folder_edited() app => app.refresh_add());
    on!(ui.on_add_include(path, on_) app => app.add_include(Some(path.as_str()), on_));
    on!(ui.on_add_include_all(on_) app => app.add_include(None, on_));
    on!(ui.on_add_confirm() app => app.confirm_add(true));
    on!(ui.on_add_without_waiting() app => app.confirm_add(false));
    on!(ui.on_remove_confirm() app => app.confirm_remove());
    on!(ui.on_create_pick_file() app => app.create_pick(false));
    on!(ui.on_create_pick_folder() app => app.create_pick(true));
    on!(ui.on_create_confirm() app => app.create_confirm());
    on!(ui.on_countdown_now() app => app.countdown_now());

    on!(ui.on_clipboard_accept() app => app.answer_clipboard(true));
    on!(ui.on_clipboard_dismiss() app => app.answer_clipboard(false));
    on!(ui.on_open_update() _app => {
        let _ = open::that_detached(t7_net::fetch::RELEASES_PAGE);
    });
    on!(ui.on_toast_close(id) app => app.close_toast(id));

    on!(ui.on_settings_save() app => app.save_settings());
    on!(ui.on_settings_discard() app => app.load_settings());
    on!(ui.on_pick_download_dir() app => app.pick_download_dir());
    on!(ui.on_pick_watch_folder() app => app.pick_watch_folder());
    on!(ui.on_clear_watch_folder() app => app.clear_watch_folder());
    on!(ui.on_random_port() app => app.random_port());
    on!(ui.on_register(on_) app => app.register(on_));
    on!(ui.on_open_data_folder() app => app.open_data_folder());

    on!(ui.on_st_start() app => app.speed_start());
    on!(ui.on_st_cancel() app => app.speed_cancel());
    on!(ui.on_st_apply() app => app.speed_apply());
}

fn browse_for_add(app: &mut App) {
    let picked = rfd::AsyncFileDialog::new()
        .set_title("Save in")
        .set_directory(app.ui.get_add_save_dir().as_str())
        .set_parent(&app.ui.window().window_handle())
        .pick_folder();
    let _ = slint::spawn_local(async move {
        if let Some(folder) = picked.await {
            let folder = folder.path().to_string_lossy().into_owned();
            with(|app| {
                app.ui.set_add_save_dir(folder.into());
                app.refresh_add();
            });
        }
    });
}

fn pick_torrent_files(app: &mut App) {
    let mut dialog = rfd::AsyncFileDialog::new()
        .set_title("Open torrent files")
        .add_filter("Torrent files", &["torrent"]);
    if app.window_shown() {
        dialog = dialog.set_parent(&app.ui.window().window_handle());
    }
    let picked = dialog.pick_files();
    let _ = slint::spawn_local(async move {
        let Some(files) = picked.await else { return };
        with(|app| {
            for file in files {
                app.add_text(&file.path().to_string_lossy(), false);
            }
        });
    });
}

fn key_command(app: &mut App, name: &str) {
    match name {
        "open" => pick_torrent_files(app),
        "link" => {
            let clip = actions::clipboard_text().unwrap_or_default();
            let useful = !matches!(
                t7_core::input::classify(&clip).0,
                t7_core::input::InputKind::None | t7_core::input::InputKind::File
            );
            app.ui.set_link_text(if useful { clip.trim().into() } else { "".into() });
            app.ui.set_dialog(1);
        }
        "paste" => app.paste(),
        "create" => app.open_create(),
        "find" => {
            app.ui.set_page(0);
            // The search box only exists once the page is up.
            Timer::single_shot(Duration::from_millis(1), || {
                with(|app| app.ui.set_find_tick(app.ui.get_find_tick().wrapping_add(1)));
            });
        }
        "escape" => {
            app.select(Vec::new());
            app.ui.invoke_focus_keys();
        }
        "select-all" => app.select(app.visible.clone()),
        "up" => app.step_selection(-1, false),
        "down" => app.step_selection(1, false),
        "extend-up" => app.step_selection(-1, true),
        "extend-down" => app.step_selection(1, true),
        "pause-all" => {
            app.service.pause_all();
            app.refresh();
        }
        "resume-all" => {
            app.service.resume_all();
            app.refresh();
        }
        _ => {}
    }
}

fn wire_tray(tray: &Tray) {
    on!(tray.on_show_window() app => app.show_window());
    on!(tray.on_pause_all() app => {
        app.service.pause_all();
        app.refresh();
    });
    on!(tray.on_resume_all() app => {
        app.service.resume_all();
        app.refresh();
    });
    on!(tray.on_set_slow(on_) app => app.set_slow_mode(on_));
    on!(tray.on_add_clipboard() app => app.paste());
    on!(tray.on_add_file() app => pick_torrent_files(app));
    on!(tray.on_open_recent(i) app => app.open_recent(i.max(0) as usize));
    on!(tray.on_open_downloads() app => app.open_downloads());
    on!(tray.on_open_settings() app => {
        app.ui.set_page(2);
        if !app.ui.get_settings_dirty() {
            app.load_settings();
        }
        app.show_window();
    });
    tray.on_quit(quit);
}
