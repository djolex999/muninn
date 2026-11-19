mod actions;
mod calendar;
mod capture;
mod commands;
mod consent;
mod controller;
mod detect;
mod error;
mod index;
mod keychain;
mod mail;
mod meetings;
mod models;
mod moment;
mod notepad;
mod notes;
mod notify;
mod pipeline;
mod prompt;
mod queries;
mod settings;
mod shortcut;
mod state;
mod summarize;
mod transcribe;
mod tray;
mod vir_hook;
mod vir_store;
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
            commands::models_status,
            commands::download_models,
            commands::cancel_download,
            commands::verify_models,
            commands::pipeline_status,
            commands::cancel_pipeline,
            commands::reprocess,
            commands::set_claude_key,
            commands::has_claude_key,
            commands::clear_claude_key,
            commands::rerun_summary,
            commands::get_settings,
            commands::vocabulary_status,
            commands::update_settings,
            commands::list_input_devices,
            commands::pick_folder,
            meetings::list_notes,
            meetings::get_note,
            meetings::rename_speaker,
            meetings::draft_summary_mail,
            meetings::open_in_obsidian,
            meetings::reveal_in_finder,
            meetings::open_meetings,
            meetings::take_pending_note,
            queries::reindex_notes,
            queries::rebuild_index,
            queries::list_commitments,
            queries::tick_commitment,
            queries::search,
            queries::weekly_digest,
            vir_hook::vir_status,
            vir_hook::vir_detect,
            vir_hook::vir_retry_now,
            windows::open_window,
            windows::open_notepad,
            windows::take_pending_notepad,
            prompt::current_prompt,
            prompt::answer_prompt,
            prompt::take_pending_in_person,
            calendar::calendar_status,
            calendar::connect_calendar,
            watch::set_watch_mode,
            watch::watch_status,
            moment::save_moment,
            moment::delete_moment,
            moment::moment_thumbnail,
        ])
        .events(collect_events![
            capture::session::Levels,
            consent::ConsentChanged,
            controller::RecordingChanged,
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
            let pipeline = pipeline::Pipeline::start(app.handle().clone())?;
            app.manage(state::AppState::new(pipeline, settings));
            // Menu bar app: no Dock icon, no app menu.
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);
            tray::setup(app.handle())?;
            index::reindex_in_background(app.handle());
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
            vir_hook::start(app.handle());
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building Muninn")
        .run(|app, event| {
            // A quit while recording stops and keeps the recording first.
            if let tauri::RunEvent::ExitRequested { api, .. } = event {
                controller::on_exit_requested(app, &api);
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
}
