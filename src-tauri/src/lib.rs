mod actions;
mod brief;
#[cfg(target_os = "macos")]
mod calendar;
// Windows: the calendar is an ICS feed. The parser (calendar_ics) and the module with the cache
// (calendar_windows) are also built under test on the other platforms, so the Mac runs their tests.
#[cfg(any(windows, test))]
mod calendar_ics;
#[cfg(windows)]
#[path = "calendar_windows.rs"]
mod calendar;
#[cfg(all(test, not(windows)))]
#[path = "calendar_windows.rs"]
mod calendar_windows;
#[cfg(not(any(target_os = "macos", windows)))]
#[path = "calendar_stub.rs"]
mod calendar;
mod capture;
mod commands;
mod consent;
mod controller;
mod detect;
mod ekavian;
mod echo;
mod entities;
mod error;
mod index;
mod keychain;
mod labels;
mod live;
mod mail;
pub mod mcp;
mod meetings;
mod models;
mod moment;
mod notepad;
mod notes;
mod notice;
mod notify;
mod people;
mod map;
mod paths;
mod pending;
mod pipeline;
mod prompt;
mod queries;
mod reminders;
mod settings;
mod shortcut;
mod state;
mod huginn;
mod transcribe;
mod tray;
mod vir_hook;
mod vir_store;
mod voice_cards;
mod voice_store;
mod voices;
mod watch;
mod windows;

use tauri::Manager;
use tauri_specta::{collect_commands, collect_events, Builder};

const BINDINGS_PATH: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../src/bindings.ts");

fn specta_builder() -> Builder<tauri::Wry> {
    Builder::<tauri::Wry>::new()
        .commands(collect_commands![
            commands::ping,
            commands::start_recording,
            commands::start_idea,
            commands::start_in_person,
            commands::in_person_status,
            commands::consent_check_now,
            commands::set_mail_after,
            commands::start_voice_comment,
            commands::stop_recording,
            commands::discard_recording,
            commands::recording_status,
            commands::notepad_upsert_line,
            commands::notepad_remove_line,
            commands::notepad_add_moment,
            commands::notepad_lines,
            commands::live_lines,
            commands::live_status,
            map::map_centers,
            map::map_for,
            entities::map_graph,
            entities::map_read_now,
            entities::map_merge,
            entities::map_unmerge,
            map::map_node_detail,
            commands::set_live_transcript,
            commands::huginn_live,
            commands::current_brief,
            commands::live_huginn_state,
            commands::huginn_chat,
            commands::huginn_chat_state,
            commands::huginn_nudge,
            commands::huginn_toggles,
            commands::set_huginn_toggles,
            commands::set_huginn_auto,
            commands::models_status,
            commands::download_models,
            commands::cancel_download,
            commands::verify_models,
            commands::pipeline_status,
            commands::cancel_pipeline,
            commands::reprocess,
            commands::reprocess_note,
            commands::reprocess_blocked_reason,
            commands::print_note,
            commands::set_claude_key,
            commands::has_claude_key,
            commands::clear_claude_key,
            commands::test_claude_key,
            commands::open_privacy_pane,
            commands::set_speechmatics_key,
            commands::has_speechmatics_key,
            commands::clear_speechmatics_key,
            commands::rerun_summary,
            commands::suggest_for_note,
            commands::accept_suggestion,
            commands::ask_muninn,
            commands::get_settings,
            commands::vocabulary_status,
            commands::update_settings,
            commands::set_huginn_reference,
            commands::set_huginn_facts,
            commands::list_input_devices,
            commands::pick_folder,
            commands::voice_rename_info,
            voice_cards::voice_cards,
            voice_cards::voice_clip,
            voice_cards::skip_voices,
            commands::rename_voice,
            commands::dismiss_voice_suggestion,
            commands::remembered_voices,
            commands::forget_voice,
            commands::reminders_status,
            commands::connect_reminders,
            commands::reminders_sent,
            commands::add_to_reminders,
            commands::add_all_to_reminders,
            meetings::list_notes,
            meetings::get_note,
            meetings::rename_speaker,
            meetings::draft_summary_mail,
            meetings::open_in_obsidian,
            meetings::reveal_in_finder,
            meetings::trash_note,
            meetings::rename_note,
            meetings::set_note_project,
            meetings::list_projects,
            meetings::open_meetings,
            meetings::take_pending_note,
            queries::reindex_notes,
            queries::rebuild_index,
            queries::list_commitments,
            queries::tick_commitment,
            queries::people_list,
            queries::person,
            queries::search,
            queries::weekly_digest,
            vir_hook::vir_status,
            vir_hook::vir_detect,
            vir_hook::vir_retry_now,
            windows::open_window,
            windows::close_window,
            windows::open_notepad,
            windows::take_pending_notepad,
            prompt::current_prompt,
            prompt::answer_prompt,
            prompt::take_pending_in_person,
            calendar::calendar_status,
            calendar::connect_calendar,
            calendar::set_calendar_feed,
            calendar::clear_calendar_feed,
            commands::app_platform,
            brief::get_brief,
            brief::next_brief_event,
            brief::upcoming_calls,
            brief::open_brief,
            brief::take_pending_brief,
            watch::set_watch_mode,
            watch::watch_status,
            moment::save_moment,
            moment::delete_moment,
            moment::moment_thumbnail,
            moment::screen_capture_allowed,
            moment::request_screen_capture,
        ])
        .events(collect_events![
            brief::BriefRequested,
            capture::session::Levels,
            consent::ConsentChanged,
            live::ask::LiveHuginn,
            live::ask::LiveChat,
            entities::MapUpdated,
            live::worker::LiveLine,
            live::worker::LivePaused,
            live::worker::LiveLineExtended,
            live::worker::LivePartial,
            live::worker::LiveNotice,
            controller::RecordingChanged,
            meetings::NoteMoved,
            meetings::NoteRequested,
            models::DownloadProgress,
            moment::MomentSaved,
            notepad::NotepadChanged,
            pipeline::PipelineUpdate,
            prompt::InPersonRequested,
            prompt::PromptChanged,
            vir_hook::VirChanged,
            windows::NotepadRequested
        ])
}

pub fn run() {
    let builder = specta_builder();

    // Keep src/bindings.ts in sync while developing. Absolute path: a bundled debug build runs
    // with cwd `/`, so a relative path would fail. Never fatal.
    #[cfg(debug_assertions)]
    if let Err(e) = builder.export(specta_typescript::Typescript::default(), BINDINGS_PATH) {
        eprintln!("could not export TypeScript bindings: {e}");
    }

    tauri::Builder::default()
        // Used from Rust only: the UI never calls these plugins, so capabilities stay as they are.
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            None,
        ))
        .invoke_handler(builder.invoke_handler())
        .setup(move |app| {
            builder.mount_events(app);
            let settings = settings::Settings::load(app.handle());
            let shortcut = settings.shortcut.clone();
            let idea_shortcut = settings.idea_shortcut.clone();
            let first_run = !settings.onboarding_done;
            let show_in_dock = settings.show_in_dock;
            let pipeline = pipeline::Pipeline::start(app.handle().clone())?;
            app.manage(state::AppState::new(pipeline, settings));
            // Menu bar app: no Dock icon unless Settings turns it on.
            #[cfg(target_os = "macos")]
            app.set_activation_policy(commands::dock_policy(show_in_dock));
            tray::setup(app.handle())?;
            // After `manage`: a resumed job reads the settings from the state.
            consent::sweep_unconsented(app.handle());
            controller::resume_pending(app.handle());
            index::reindex_in_background(app.handle());
            entities::start(app.handle());
            // A shortcut that cannot be registered (taken, malformed) must not stop the app.
            if let Err(e) = shortcut::register(app.handle(), &shortcut) {
                eprintln!("global shortcut not registered: {e}");
            }
            if let Err(e) = shortcut::register_action(app.handle(), &idea_shortcut, shortcut::Action::Idea) {
                eprintln!("idea shortcut not registered: {e}");
            }
            // Without the buttons the notification still shows; the prompt window answers.
            if let Err(e) = prompt::register_notification_actions(app.handle()) {
                eprintln!("{e}");
            }
            detect::start(app.handle());
            brief::start(app.handle());
            vir_hook::start(app.handle());
            if first_run {
                if let Err(e) = windows::open(app.handle(), windows::AppWindow::Onboarding) {
                    eprintln!("first-run window: {e}");
                }
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building Muninn")
        .run(|app, event| {
            // A quit while recording stops and keeps the recording first.
            if let tauri::RunEvent::ExitRequested { ref api, .. } = event {
                controller::on_exit_requested(app, api);
            }
            // The only event an Apple-event Quit gives.
            if let tauri::RunEvent::Exit = event {
                controller::on_exit(app);
            }
            // A click on a pinned Dock icon (macOS "reopen") opens the meetings list.
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Reopen { .. } = event {
                if let Err(e) = windows::open(app, windows::AppWindow::Meetings) {
                    eprintln!("dock reopen: {e}");
                }
            }
        });
}

#[cfg(test)]
mod tests {
    /// `cargo test export_bindings` regenerates src/bindings.ts without launching the app.
    #[test]
    fn export_bindings() {
        super::specta_builder()
            .export(specta_typescript::Typescript::default(), super::BINDINGS_PATH)
            .expect("failed to export TypeScript bindings");
    }

    fn directive<'a>(csp: &'a str, name: &str) -> Option<&'a str> {
        csp.split(';')
            .map(str::trim)
            .find_map(|d| d.strip_prefix(name).filter(|r| r.starts_with(' ')))
    }

    /// B3: the webview has a real CSP (it was `null`), release and dev.
    #[test]
    fn csp_is_set_and_locked_down() {
        let conf: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).expect("tauri.conf.json parses");
        let security = &conf["app"]["security"];
        for key in ["csp", "devCsp"] {
            let csp = security[key].as_str().unwrap_or_else(|| panic!("{key} must be a string"));
            assert_eq!(directive(csp, "default-src"), Some(" 'self'"), "{key}: default-src");
            // Remote images and scripts must not load.
            let img = directive(csp, "img-src").expect("img-src");
            assert!(!img.contains("http") && !img.contains('*'), "{key}: img-src {img}");
            let connect = directive(csp, "connect-src").expect("connect-src");
            assert!(!connect.contains('*') && !connect.contains("https:"), "{key}: connect-src {connect}");
            assert!(!csp.contains("unsafe-eval"), "{key}: unsafe-eval");
            assert_eq!(directive(csp, "object-src"), Some(" 'none'"), "{key}: object-src");
        }
        // Release scripts: own bundle only.
        let csp = security["csp"].as_str().expect("csp");
        assert_eq!(directive(csp, "script-src"), Some(" 'self'"));
    }

    /// B3: both Markdown renderers pass the components that drop `img` and flatten links.
    #[test]
    fn markdown_renderers_use_safe_components() {
        let doc = include_str!("../../src/notepad/NoteDoc.tsx");
        let pane = include_str!("../../src/meetings/NoteViewPane.tsx");
        assert!(doc.contains("img: () => null"), "NoteDoc must drop img");
        assert!(doc.contains("a: ({ children }) =>"), "NoteDoc must render links as text");
        for (name, src) in [("NoteDoc.tsx", doc), ("NoteViewPane.tsx", pane)] {
            for line in src.lines().filter(|l| l.contains("<Markdown")) {
                assert!(line.contains("components={SAFE_MARKDOWN_COMPONENTS}"), "{name}: {line}");
            }
            assert!(src.contains("<Markdown"), "{name}: no Markdown found");
        }
    }
}
