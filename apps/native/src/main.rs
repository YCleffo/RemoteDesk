#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(windows)]
mod navigation;
#[cfg(windows)]
mod preflight;

#[cfg(windows)]
fn main() {
    use tauri::{
        WebviewUrl, WebviewWindowBuilder,
        webview::{NewWindowResponse, PermissionResponse},
    };
    if std::env::args_os().count() != 1 {
        eprintln!("RemoteDesk native viewer accepts no command-line arguments");
        std::process::exit(1);
    }
    if let Err(message) = preflight::check() {
        eprintln!("RemoteDesk: {message}. Start the trusted local web/API stack.");
        std::process::exit(1);
    }
    let result = tauri::Builder::default()
        .setup(|app| {
            let url = navigation::START_URL.parse()?;
            WebviewWindowBuilder::new(app, "viewer", WebviewUrl::External(url))
                .title("RemoteDesk — Local development")
                .inner_size(1200.0, 800.0)
                .min_inner_size(360.0, 520.0)
                .incognito(true)
                .general_autofill_enabled(false)
                .on_permission_request(|_, _| PermissionResponse::Deny)
                .devtools(false)
                .on_navigation(navigation::allowed)
                .on_new_window(|_, _| NewWindowResponse::Deny)
                .on_download(|_, _| false)
                .build()?;
            Ok(())
        })
        .run(tauri::generate_context!());
    if result.is_err() {
        eprintln!("RemoteDesk could not initialize its viewer window");
        std::process::exit(1);
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("RemoteDesk native viewer is supported on Windows only");
    std::process::exit(1);
}
