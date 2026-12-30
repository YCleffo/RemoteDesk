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
    let Some(entry) = navigation::entry() else {
        eprintln!("RemoteDesk requires a trusted HTTPS origin or a loopback development port");
        std::process::exit(1);
    };
    if let Err(message) = preflight::check(&entry) {
        eprintln!("RemoteDesk: {message}. Check the selected web/API origin.");
        std::process::exit(1);
    }
    let result = tauri::Builder::default()
        .setup(move |app| {
            WebviewWindowBuilder::new(app, "viewer", WebviewUrl::External(entry.clone()))
                .title(format!(
                    "RemoteDesk — {}",
                    entry.origin().ascii_serialization()
                ))
                .inner_size(1200.0, 800.0)
                .min_inner_size(360.0, 520.0)
                .incognito(true)
                .general_autofill_enabled(false)
                .on_permission_request(|_, _| PermissionResponse::Deny)
                .devtools(false)
                .on_navigation(move |url| navigation::allowed(&entry, url))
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
