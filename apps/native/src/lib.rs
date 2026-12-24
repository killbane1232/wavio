mod app;
mod appearance;
mod audio;
mod backend;
mod catalog;
#[cfg(target_os = "android")]
mod import_android;
mod library;
mod lyrics;
mod migration;
mod offline;
mod platform;
mod player;
mod queue;
mod release;
mod resources;
mod sound;
mod storage;
mod transport;
mod ui;
mod updates;
mod waveform;
mod worker;

use std::path::PathBuf;

pub fn run(root: PathBuf, locale: String, options: eframe::NativeOptions) -> eframe::Result {
    eframe::run_native(
        "Rustio",
        options,
        Box::new(move |cc| {
            Ok(Box::new(app::Rustio::new(
                cc.egui_ctx.clone(),
                root,
                &locale,
            )))
        }),
    )
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
fn android_main(app: winit::platform::android::activity::AndroidApp) {
    audio::init(&app);
    platform::monitor();
    let Some(dir) = app.internal_data_path() else {
        return;
    };
    let locale = app.config().language().unwrap_or_default();
    let options = eframe::NativeOptions {
        android_app: Some(app),
        ..Default::default()
    };
    if let Err(e) = run(dir.join("rustio"), locale, options) {
        eprintln!("Rustio: {e}");
    }
}
