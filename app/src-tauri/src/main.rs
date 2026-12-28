#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod agent;
mod autostart;
mod behavior;
mod changebus;
mod cleanup;
mod commands;
mod dict;
mod fsutil;
mod hotkeys;
mod launch;
mod libwindow;
mod lookup;
mod models;
mod pipe_source;
mod popup;
mod preview;
mod service;
mod shell;
mod source;
mod status;
mod textdec;
mod tier1;
mod updates;
mod view;
mod watcher;
mod winhk;

use commands::AppState;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;
use tauri::menu::{MenuBuilder, MenuItemBuilder};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{Emitter, Manager, WindowEvent};

/// Prefer the real index (searchd); fall back to generated demo data when it is not running.
fn pick_source() -> Arc<dyn source::NameSource> {
    match pipe_source::PipeSource::connect(Duration::from_millis(300)) {
        Ok(p) => Arc::new(p),
        Err(e) => {
            eprintln!("winseek: searchd not reachable ({e}); using demo data");
            Arc::new(source::MockSource::generate(200_000))
        }
    }
}

fn main() {
    // Started from the Run key at login: stay in the tray. Any other launch (Start menu, installer,
    // a second double-click) shows the popup.
    let autostarted = std::env::args().any(|a| a == autostart::ARG);

    tauri::Builder::default()
        // must be the first plugin: a second launch hands over to the running instance and exits
        .plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
            if !argv.iter().any(|a| a == autostart::ARG) {
                popup::show(app);
            }
        }))
        .manage(models::Models::default())
        .manage(tier1::library::LibState::default())
        .manage(tier1::timeline::TimelineState::default())
        .manage(launch::Launcher::new())
        .manage(Arc::new(agent::AgentState::load()))
        .manage(AppState::new(pick_source()))
        .invoke_handler(tauri::generate_handler![
            agent::agent_get_config,
            agent::agent_set_config,
            agent::agent_log,
            agent::agent_clear_log,
            agent::agent_mcp_path,
            agent::agent_path_status,
            agent::agent_path_set,
            dict::dict_lookup,
            dict::dict_catalog,
            dict::dict_set_sources,
            dict::dict_install,
            dict::dict_remove,
            dict::dict_import_stardict,
            dict::dict_open_folder,
            dict::dict_vocab_list,
            dict::dict_vocab_toggle,
            dict::dict_recent_list,
            dict::dict_word_of_day,
            commands::search,
            commands::kind_counts,
            commands::status,
            commands::app_version,
            commands::drive_space,
            commands::recent,
            commands::disk_usage,
            commands::disk_usage_detail,
            cleanup::cleanup_catalog,
            cleanup::cleanup_scan_rule,
            cleanup::cleanup_preview,
            cleanup::cleanup_delete,
            cleanup::cleanup_run_system,
            commands::open_path,
            shell::deeplink::open_at_position,
            commands::open_terminal,
            commands::reveal_path,
            commands::copy_path,
            preview::preview_info,
            preview::preview_pdf_page,
            preview::preview_pdf_boxes,
            shell::copy_files,
            shell::copy_text_html,
            shell::recycle,
            shell::restore_recycled,
            shell::rename_path,
            shell::show_context_menu,
            shell::show_properties,
            shell::start_drag,
            shell::open_external,
            popup::move_popup,
            popup::minimize_popup,
            popup::toggle_maximize,
            popup::dismiss_popup,
            popup::close_popup,
            popup::open_popup,
            view::view_get,
            view::view_set_default,
            view::view_set_current,
            behavior::behavior_get,
            behavior::behavior_set,
            service::service_state,
            service::install_service,
            service::start_service,
            service::accent_palette,
            tier1::tier1_status,
            tier1::estimate::tier1_estimate,
            updates::updates_check,
            updates::updates_install,
            tier1::tier1_set_scopes,
            tier1::tier1_remove_folder,
            tier1::tier1_pause,
            tier1::tier1_get_ignore,
            tier1::tier1_set_ignore,
            tier1::tier1_get_index_code,
            tier1::tier1_set_index_code,
            tier1::semantic_search,
            tier1::parse_document,
            tier1::parser_present,
            tier1::rerank_set_enabled,
            tier1::get_profile,
            tier1::set_profile,
            tier1::get_processor_only,
            tier1::set_processor_only,
            tier1::get_index_hours,
            tier1::set_index_hours,
            tier1::library::library_images,
            tier1::timeline::library_timeline_load,
            tier1::timeline::library_timeline_view,
            tier1::timeline::library_timeline_rows,
            tier1::timeline::library_timeline_pick,
            tier1::library::library_collections,
            tier1::library::library_set_collections,
            tier1::library::library_collection,
            tier1::library::library_dup_groups,
            tier1::library::library_near_start,
            tier1::library::library_near_poll,
            tier1::library::library_big_files,
            tier1::library::library_dims,
            libwindow::open_library,
            status::status_page,
            status::rescan_volume,
            status::tier1_rebuild,
            status::parse_cache_clear,
            models::models_plan,
            models::models_download,
            models::models_cancel,
            models::models_import,
            models::ffmpeg_retry,
            autostart::autostart_get,
            autostart::autostart_set,
            hotkeys::hotkeys_get,
            hotkeys::hotkeys_set,
            hotkeys::hotkeys_capture,
            launch::launch_search,
            launch::launch_run,
            launch::launch_record,
            launch::launch_reindex,
            launch::launch_get_config,
            launch::launch_set_config,
            launch::launch_hide,
            launch::launch_unhide,
            launch::launch_clear_history,
            launch::launch_counts,
            launch::launch_copy,
            shell::thumbstream::thumbs_open,
            shell::thumbstream::thumbs_want,
            shell::thumbstream::thumbs_ack,
            launch::launch_reveal
        ])
        .register_asynchronous_uri_scheme_protocol("wsicon", |_ctx, req, responder| {
            shell::icons::handle(req, responder)
        })
        .register_asynchronous_uri_scheme_protocol("wsfile", |_ctx, req, responder| {
            preview::serve(req, responder)
        })
        .on_window_event(|win, ev| {
            if win.label() == popup::LABEL {
                match ev {
                    WindowEvent::Focused(false) => popup::on_blur(win.app_handle()),
                    // Win+Arrow / snap / maximize / drag-resize: follow the window's real state
                    // (full layout when it leaves the compact box) and remember bounds.
                    WindowEvent::Resized(_) => view::on_resized(win.app_handle()),
                    WindowEvent::Moved(_) => view::on_moved(win.app_handle()),
                    // Never destroy the pre-warmed window; close either hides to the tray or
                    // quits, depending on the window behavior.
                    WindowEvent::CloseRequested { api, .. } => {
                        api.prevent_close();
                        popup::on_close_requested(win.app_handle());
                    }
                    _ => {}
                }
            }
        })
        .setup(move |app| {
            // Apply the saved window behavior (taskbar / always-on-top / snap styles) before
            // the first show, including the tray-only start.
            if let Some(w) = popup::window(app.handle()) {
                behavior::apply_to_window(&w, &view::current_behavior());
            }
            app.manage(tier1::init()); // also starts the battery / full-screen pause policy
            app.manage(dict::DictState::load());
            agent::server::spawn(app.handle().clone());
            hotkeys::init(app.handle()); // registers the (possibly rebound) global hotkeys
            let show = MenuItemBuilder::with_id("show", "Show winseek").build(app)?;
            let pause = MenuItemBuilder::with_id("pause", "Pause indexing").build(app)?;
            app.manage(watcher::PauseItem(pause.clone()));
            let hk_pause =
                MenuItemBuilder::with_id("hk_pause", hotkeys::pause_label(false)).build(app)?;
            app.manage(hotkeys::PauseHotkeyItem(hk_pause.clone()));
            let hk_games = tauri::menu::CheckMenuItemBuilder::with_id(
                "hk_games",
                "Pause hotkey in full-screen games",
            )
            .checked(app.state::<hotkeys::Hotkeys>().current().pause_in_games)
            .build(app)?;
            let progress = MenuItemBuilder::with_id("progress", "Meaning index: up to date")
                .enabled(false)
                .build(app)?;
            app.manage(watcher::ProgressItem(progress.clone()));
            let library = MenuItemBuilder::with_id("library", "Library").build(app)?;
            let status = MenuItemBuilder::with_id("status", "Status").build(app)?;
            let quit = MenuItemBuilder::with_id("quit", "Quit").build(app)?;
            let menu = MenuBuilder::new(app)
                .items(&[
                    &show, &library, &progress, &pause, &hk_pause, &hk_games, &status, &quit,
                ])
                .build()?;
            let hk_games_for_event = hk_games.clone();
            let popup_combo = app
                .state::<hotkeys::Hotkeys>()
                .current()
                .popup
                .unwrap_or_default();
            let mut tray = TrayIconBuilder::with_id(watcher::TRAY_ID)
                .tooltip(format!(
                    "winseek ({})",
                    if popup_combo.is_empty() {
                        "no hotkey".into()
                    } else {
                        popup_combo
                    }
                ))
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(move |app, ev| match ev.id().as_ref() {
                    "show" => popup::show(app),
                    "library" => {
                        if let Err(e) = libwindow::open(app) {
                            eprintln!("winseek: could not open the library: {e}");
                        }
                    }
                    "status" => {
                        popup::show(app);
                        let _ = app.emit("open-status", ());
                    }
                    "pause" => {
                        // Flips the flag status() reports and pauses the Tier 1 worker.
                        let st = app.state::<AppState>();
                        // Toggle the user's pause (the panel may have changed it behind our back).
                        let now = match app.state::<tier1::Handle>().get() {
                            Ok(t) => {
                                !matches!(t.paused_reason(), Some(tier1::policy::PauseReason::User))
                            }
                            Err(_) => !st.paused.load(Ordering::Relaxed),
                        };
                        st.paused.store(now, Ordering::Relaxed);
                        if let Ok(t) = app.state::<tier1::Handle>().get() {
                            t.set_paused(now);
                        }
                        watcher::refresh_pause_item(app);
                    }
                    "hk_pause" => {
                        hotkeys::toggle_user_pause(app);
                    }
                    "hk_games" => {
                        // The check item already flipped itself; mirror it into hotkeys.json.
                        let on = hk_games_for_event.is_checked().unwrap_or(false);
                        if let Err(e) = hotkeys::set_pause_in_games(app, on) {
                            eprintln!("winseek: could not save the game-pause choice: {e}");
                        }
                    }
                    "quit" => app.exit(0),
                    _ => {}
                })
                .on_tray_icon_event(|tray, ev| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = ev
                    {
                        popup::show(tray.app_handle());
                    }
                });
            if let Some(icon) = app.default_window_icon() {
                tray = tray.icon(icon.clone());
            }
            tray.build(app)?;
            watcher::spawn(app.handle().clone());
            changebus::spawn(app.handle().clone());
            launch::Launcher::start_background(app.handle().clone());
            autostart::init_default();
            models::auto_download(app.handle().clone());
            if !autostarted {
                popup::show(app.handle());
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building winseek app")
        .run(|_app, event| {
            if let tauri::RunEvent::Exit = event {
                // Fallback for every helper child (llama-server, ffmpeg, probes, git): the shared
                // kill-on-close job also dies with the process, but exit kills them deterministically.
                winseek_llama::job::terminate_all();
            }
        });
}
