#[cfg(not(target_os = "android"))]
fn main() -> eframe::Result {
    let dir = directories::ProjectDirs::from("io", "github.killbane1232", "rustio")
        .expect("A user data directory is required");
    let previous = directories::ProjectDirs::from("com", "jmercier", "wavio.native");
    let root = data_root(
        dir.data_local_dir(),
        previous.as_ref().map(|d| d.data_local_dir()),
    );
    #[cfg(target_os = "macos")]
    let locale = objc2_foundation::NSLocale::preferredLanguages()
        .firstObject()
        .map(|language| language.to_string())
        .unwrap_or_default();
    #[cfg(not(target_os = "macos"))]
    let locale = std::env::var("LANG").unwrap_or_default();
    let icon =
        eframe::icon_data::from_png_bytes(include_bytes!("../../mobile/assets/images/icon.png"))
            .expect("Bundled Rustio icon");
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_icon(icon)
            .with_inner_size([448.0, 900.0])
            .with_min_inner_size([300.0, 430.0]),
        ..Default::default()
    };
    rustio::run(root.to_owned(), locale, options)
}

#[cfg(target_os = "android")]
fn main() {}

// A renamed installation keeps its existing directory in place. Copying an
// account would duplicate credentials and split future writes across clients.
#[cfg(not(target_os = "android"))]
fn data_root<'a>(
    current: &'a std::path::Path,
    previous: Option<&'a std::path::Path>,
) -> &'a std::path::Path {
    if !current.exists()
        && let Some(previous) = previous.filter(|d| d.is_dir())
    {
        return previous;
    }
    current
}

#[cfg(all(test, not(target_os = "android")))]
#[test]
fn returning_users_keep_their_account_and_new_installs_use_rustio() {
    let dir = tempfile::tempdir().unwrap();
    let old = dir.path().join("old");
    let new = dir.path().join("rustio");
    assert_eq!(data_root(&new, None), new);
    assert_eq!(data_root(&new, Some(&old)), new);
    std::fs::create_dir(&old).unwrap();
    assert_eq!(data_root(&new, Some(&old)), old);
    std::fs::create_dir(&new).unwrap();
    assert_eq!(data_root(&new, Some(&old)), new);
}
