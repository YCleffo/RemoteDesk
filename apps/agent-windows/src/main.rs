#[cfg(windows)]
mod audio;
#[cfg(windows)]
mod capture;
mod command;
#[cfg(windows)]
mod desktop_audio;
#[cfg(windows)]
mod desktop_host;
#[cfg(windows)]
mod desktop_input;
#[cfg(windows)]
mod desktop_peer;
#[cfg(windows)]
mod desktop_video;
#[cfg(windows)]
mod encode_bench;
#[cfg(windows)]
mod encoder;
#[cfg(windows)]
mod exchange;
#[cfg(windows)]
mod h264;
#[cfg(windows)]
mod hardware;
#[cfg(windows)]
mod hardware_bench;
#[cfg(windows)]
mod identity;
#[cfg(windows)]
mod peer;
#[cfg(windows)]
mod pixels;
#[cfg(windows)]
mod power_timer;
#[cfg(windows)]
mod power_tray;
#[cfg(windows)]
mod session;
#[cfg(windows)]
mod tray;
#[cfg(windows)]
mod tray_icon;
#[cfg(windows)]
mod tray_notice;
#[cfg(all(windows, test))]
mod video_test;

use command::Command;
use std::process::ExitCode;

fn run() -> Result<(), String> {
    match command::parse(std::env::args().skip(1))? {
        Command::Help => println!("{}", command::HELP),
        Command::CheckSession => {
            #[cfg(windows)]
            {
                session::require_console()?;
                println!("Local console active and unlocked.");
            }
            #[cfg(not(windows))]
            return Err("Windows is required".into());
        }
        Command::HardwareBenchmark => {
            #[cfg(windows)]
            hardware_bench::run().map_err(|e| e.to_string())?;
            #[cfg(not(windows))]
            return Err("Windows is required".into());
        }
        Command::EncodeBenchmark => {
            #[cfg(windows)]
            encode_bench::run().map_err(|e| e.to_string())?;
            #[cfg(not(windows))]
            return Err("Windows is required".into());
        }
        Command::Tray { seconds } => {
            #[cfg(windows)]
            {
                use std::io::IsTerminal;
                if seconds.is_none() && !std::io::stdin().is_terminal() {
                    return Err("interactive terminal required for indefinite tray".into());
                }
                session::require_console()?;
                tray::run(seconds.map(std::time::Duration::from_secs), None)
                    .map_err(|e| e.to_string())?;
            }
            #[cfg(not(windows))]
            {
                let _ = seconds;
                return Err("Windows is required".into());
            }
        }
        Command::Host {
            display,
            origin,
            background,
        } => {
            #[cfg(windows)]
            {
                session::require_default_desktop()?;
                session::require_standard_token()?;
                // SAFETY: set the process DPI policy once, before creating any window or capture resource.
                unsafe {
                    windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
                        windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
                    )
                }
                .map_err(|_| "could not enable physical monitor coordinates")?;
                let api = desktop_host::HostApi::new(origin.as_deref())?;
                if background {
                    // SAFETY: this only detaches the current process from its console.
                    // Task Scheduler runs this executable directly, with no wrapper process.
                    unsafe { windows::Win32::System::Console::FreeConsole() }
                        .map_err(|_| "could not detach RemoteDesk from the console")?;
                }
                let monitors = capture::monitors(display)
                    .map_err(|_| "selected display missing, rotated or unsupported")?;
                tray::run(None, Some((desktop_host::Host::new(monitors), api)))
                    .map_err(|e| e.to_string())?;
            }
            #[cfg(not(windows))]
            {
                let _ = (display, origin, background);
                return Err("Windows is required".into());
            }
        }
        Command::Encoders => {
            #[cfg(windows)]
            encoder::probe().map_err(|e| e.to_string())?;
            #[cfg(not(windows))]
            return Err("Windows is required".into());
        }
        Command::Displays => {
            #[cfg(windows)]
            capture::list().map_err(|e| e.to_string())?;
            #[cfg(not(windows))]
            return Err("Windows is required".into());
        }
        Command::PipelineBenchmark { display, seconds } => {
            #[cfg(windows)]
            {
                use std::io::IsTerminal;
                if !std::io::stdin().is_terminal() {
                    return Err("local interactive terminal required".into());
                }
                session::require_console()?;
                eprintln!(
                    "Local encoding benchmark: display {display}, {seconds}s. No image or encoded data is saved or transmitted."
                );
                capture::pipeline_benchmark(display, seconds).map_err(|e| e.to_string())?;
            }
            #[cfg(not(windows))]
            {
                let _ = (display, seconds);
                return Err("Windows is required".into());
            }
        }
        Command::Benchmark { display, seconds } => {
            #[cfg(windows)]
            {
                use std::io::IsTerminal;
                if !std::io::stdin().is_terminal() {
                    return Err("local interactive terminal required".into());
                }
                eprintln!(
                    "Local DXGI benchmark: {seconds}s, display {display}. No frames stored or sent."
                );
                session::require_console()?;
                capture::benchmark(display, seconds).map_err(|e| e.to_string())?;
            }
            #[cfg(not(windows))]
            {
                let _ = (display, seconds);
                return Err("Windows is required".into());
            }
        }
        Command::Pair { name } => {
            #[cfg(windows)]
            identity::pair(&name)?;
            #[cfg(not(windows))]
            {
                let _ = name;
                return Err("Windows is required".into());
            }
        }
        Command::Diagnostic { grant } => {
            #[cfg(windows)]
            identity::diagnostic(&grant)?;
            #[cfg(not(windows))]
            {
                let _ = grant;
                return Err("Windows is required".into());
            }
        }
        Command::Identity => {
            #[cfg(windows)]
            identity::status()?;
            #[cfg(not(windows))]
            return Err("Windows is required".into());
        }
        Command::Forget => {
            #[cfg(windows)]
            identity::forget()?;
            #[cfg(not(windows))]
            return Err("Windows is required".into());
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("RemoteDesk agent: {e}");
            ExitCode::FAILURE
        }
    }
}
