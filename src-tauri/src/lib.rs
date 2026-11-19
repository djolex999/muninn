mod capture;
mod commands;
mod error;
mod keychain;
mod models;
mod notes;
mod pipeline;
mod settings;
mod state;
mod summarize;
mod transcribe;
mod tray;

use tauri::Manager;
use tauri_specta::{collect_commands, collect_events, Builder};

const BINDINGS_PATH: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../src/bindings.ts");

fn specta_builder() -> Builder<tauri::Wry> {
    Builder::<tauri::Wry>::new()
        .commands(collect_commands![
            commands::ping,
            commands::start_recording,
            commands::stop_recording,
            commands::discard_recording,
            commands::recording_status,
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
        ])
        .events(collect_events![
            capture::session::Levels,
            models::DownloadProgress,
            pipeline::PipelineUpdate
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
        .invoke_handler(builder.invoke_handler())
        .setup(move |app| {
            builder.mount_events(app);
            let pipeline = pipeline::Pipeline::start(app.handle().clone())?;
            app.manage(state::AppState::new(pipeline));
            // Menu bar app: no Dock icon, no app menu.
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);
            tray::setup(app.handle())?;
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running Muninn");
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
