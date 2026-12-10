pub const HELP: &str = "RemoteDesk agent\n  check-session\n  displays\n  encoders\n  encode-benchmark\n  hardware-benchmark\n  tray [--seconds 1..10]\n  host [--display INDEX] [--origin ORIGIN] [--background]\n  benchmark --display INDEX --seconds 1..10 --confirm-local-capture\n  pipeline-benchmark --display INDEX --seconds 1..10 --confirm-local-capture\n  pair --name NAME\n  identity\n  diagnostic --grant UUID --confirm-local-probe\n  forget --confirm-local-forget\nHost runs in the unlocked Windows desktop. Approval is required unless separately enabled in the tray.";

#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Host {
        display: usize,
        origin: Option<String>,
        background: bool,
    },
    Help,
    CheckSession,
    Displays,
    Encoders,
    EncodeBenchmark,
    HardwareBenchmark,
    Tray {
        seconds: Option<u64>,
    },
    Benchmark {
        display: usize,
        seconds: u64,
    },
    PipelineBenchmark {
        display: usize,
        seconds: u64,
    },
    Pair {
        name: String,
    },
    Identity,
    Diagnostic {
        grant: String,
    },
    Forget,
}

pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Command, String> {
    let mut args = args.into_iter();
    match args.next().as_deref() {
        None | Some("help" | "--help" | "-h") => {
            if args.next().is_some() {
                return Err("unexpected arguments".into());
            }
            Ok(Command::Help)
        }
        Some("check-session") => {
            if args.next().is_some() {
                return Err("unexpected arguments".into());
            }
            Ok(Command::CheckSession)
        }
        Some("host") => {
            let (mut display, mut origin, mut background) = (None, None, false);
            while let Some(flag) = args.next() {
                match flag.as_str() {
                    "--display" if display.is_none() => {
                        display = Some(
                            args.next()
                                .ok_or("missing display index")?
                                .parse()
                                .map_err(|_| "invalid display index")?,
                        );
                    }
                    "--origin" if origin.is_none() => {
                        let value = args
                            .next()
                            .filter(|value| !value.is_empty() && !value.starts_with('-'))
                            .ok_or("missing origin")?;
                        origin = Some(value);
                    }
                    "--background" if !background => background = true,
                    _ => return Err("unexpected or duplicate host argument".into()),
                }
            }
            let display = display.unwrap_or(0);
            if display >= 4096 {
                return Err("invalid display index".into());
            }
            Ok(Command::Host {
                display,
                origin,
                background,
            })
        }
        Some("hardware-benchmark") => {
            if args.next().is_some() {
                return Err("unexpected arguments".into());
            }
            Ok(Command::HardwareBenchmark)
        }
        Some("encode-benchmark") => {
            if args.next().is_some() {
                return Err("unexpected arguments".into());
            }
            Ok(Command::EncodeBenchmark)
        }
        Some("tray") => match args.next().as_deref() {
            None => Ok(Command::Tray { seconds: None }),
            Some("--seconds") => {
                let seconds = args
                    .next()
                    .ok_or("missing duration")?
                    .parse::<u64>()
                    .map_err(|_| "invalid duration")?;
                if !(1..=10).contains(&seconds) || args.next().is_some() {
                    return Err("tray diagnostic duration must be 1..10 seconds".into());
                }
                Ok(Command::Tray {
                    seconds: Some(seconds),
                })
            }
            _ => Err("unexpected tray argument".into()),
        },
        Some("encoders") => {
            if args.next().is_some() {
                return Err("unexpected arguments".into());
            }
            Ok(Command::Encoders)
        }
        Some("displays") => {
            if args.next().is_some() {
                return Err("unexpected arguments".into());
            }
            Ok(Command::Displays)
        }
        Some("diagnostic") => {
            if args.next().as_deref() != Some("--grant") {
                return Err("diagnostic requires --grant UUID".into());
            }
            let grant = args.next().ok_or("grant required")?;
            if grant.len() != 36
                || !grant.bytes().enumerate().all(|(i, b)| {
                    if matches!(i, 8 | 13 | 18 | 23) {
                        b == b'-'
                    } else {
                        b.is_ascii_hexdigit()
                    }
                })
            {
                return Err("invalid grant UUID".into());
            }
            if args.next().as_deref() != Some("--confirm-local-probe") || args.next().is_some() {
                return Err("explicit --confirm-local-probe required".into());
            }
            Ok(Command::Diagnostic { grant })
        }
        Some("identity") => {
            if args.next().is_some() {
                return Err("unexpected arguments".into());
            }
            Ok(Command::Identity)
        }
        Some("pair") => {
            if args.next().as_deref() != Some("--name") {
                return Err("pair requires --name NAME".into());
            }
            let name = args.next().ok_or("device name required")?;
            if args.next().is_some() {
                return Err("unexpected pairing arguments; code is read from the terminal".into());
            }
            Ok(Command::Pair { name })
        }
        Some("forget") => {
            if args.next().as_deref() != Some("--confirm-local-forget") || args.next().is_some() {
                return Err("explicit --confirm-local-forget is required".into());
            }
            Ok(Command::Forget)
        }
        Some("pipeline-benchmark") => {
            if args.next().as_deref() != Some("--display") {
                return Err("select --display INDEX".into());
            }
            let display = args
                .next()
                .ok_or("display required")?
                .parse()
                .map_err(|_| "invalid display")?;
            if args.next().as_deref() != Some("--seconds") {
                return Err("select --seconds 1..10".into());
            }
            let seconds = args
                .next()
                .ok_or("duration required")?
                .parse::<u64>()
                .map_err(|_| "invalid duration")?;
            if !(1..=10).contains(&seconds)
                || args.next().as_deref() != Some("--confirm-local-capture")
                || args.next().is_some()
            {
                return Err(
                    "duration 1..10 and explicit local capture confirmation required".into(),
                );
            }
            Ok(Command::PipelineBenchmark { display, seconds })
        }
        Some("benchmark") => {
            let mut display = None;
            let mut seconds = None;
            let mut confirmed = false;
            while let Some(flag) = args.next() {
                match flag.as_str() {
                    "--display" if display.is_none() => {
                        display = Some(
                            args.next()
                                .ok_or("missing display")?
                                .parse::<usize>()
                                .map_err(|_| "invalid display")?,
                        );
                    }
                    "--seconds" if seconds.is_none() => {
                        let value = args
                            .next()
                            .ok_or("missing duration")?
                            .parse::<u64>()
                            .map_err(|_| "invalid duration")?;
                        if !(1..=10).contains(&value) {
                            return Err("duration must be 1..10 seconds".into());
                        }
                        seconds = Some(value);
                    }
                    "--confirm-local-capture" if !confirmed => confirmed = true,
                    _ => return Err(format!("invalid or duplicate option: {flag}")),
                }
            }
            if !confirmed {
                return Err("explicit --confirm-local-capture is required".into());
            }
            Ok(Command::Benchmark {
                display: display.ok_or("display must be selected")?,
                seconds: seconds.ok_or("duration must be selected")?,
            })
        }
        _ => Err("unknown command; use --help".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn p(s: &str) -> Result<Command, String> {
        parse(s.split_whitespace().map(str::to_owned))
    }
    #[test]
    fn scheduled_host_takes_origin_without_implicit_approval() {
        assert_eq!(
            p("host --display 2 --origin https://192.0.2.10:8443 --background").unwrap(),
            Command::Host {
                display: 2,
                origin: Some("https://192.0.2.10:8443".into()),
                background: true
            }
        );
        assert!(p("host --background --background").is_err());
        assert!(p("host --origin --background").is_err());
        assert!(p("host --auto-approve").is_err());
    }
    #[test]
    fn no_implicit_capture() {
        assert_eq!(p("").unwrap(), Command::Help);
        assert!(p("benchmark --display 0 --seconds 1").is_err());
    }
    #[test]
    fn bounded_capture() {
        assert!(p("benchmark --display 0 --seconds 11 --confirm-local-capture").is_err());
        assert!(p("benchmark --display 0 --seconds 0 --confirm-local-capture").is_err());
        assert!(p("benchmark --seconds 1 --confirm-local-capture").is_err());
        assert_eq!(
            p("benchmark --display 0 --seconds 2 --confirm-local-capture").unwrap(),
            Command::Benchmark {
                display: 0,
                seconds: 2
            }
        );
    }
    #[test]
    fn reject_unknown_or_duplicate() {
        assert!(p("displays --other").is_err());
        assert!(
            p("benchmark --display 0 --display 1 --seconds 1 --confirm-local-capture").is_err()
        );
        assert!(p("install").is_err());
        assert_eq!(p("hardware-benchmark").unwrap(), Command::HardwareBenchmark);
        assert!(p("hardware-benchmark --display 0").is_err());
        assert_eq!(p("check-session").unwrap(), Command::CheckSession);
        assert!(p("check-session --other").is_err());
    }
    #[test]
    fn pipeline_requires_local_confirmation_and_bounded_duration() {
        assert!(p("pipeline-benchmark --display 0 --seconds 2").is_err());
        assert!(p("pipeline-benchmark --display 0 --seconds 11 --confirm-local-capture").is_err());
        assert_eq!(
            p("pipeline-benchmark --display 0 --seconds 2 --confirm-local-capture").unwrap(),
            Command::PipelineBenchmark {
                display: 0,
                seconds: 2
            }
        );
    }
    #[test]
    fn diagnostic_requires_grant_and_confirmation() {
        let id = "01234567-89ab-cdef-0123-456789abcdef";
        assert!(p("diagnostic").is_err());
        assert!(p(&format!("diagnostic --grant {id}")).is_err());
        assert!(p("diagnostic --grant not-a-uuid --confirm-local-probe").is_err());
        assert_eq!(
            p(&format!("diagnostic --grant {id} --confirm-local-probe")).unwrap(),
            Command::Diagnostic { grant: id.into() }
        );
        assert!(
            p(&format!(
                "diagnostic --grant {id} --confirm-local-probe --extra"
            ))
            .is_err()
        );
    }
    #[test]
    fn explicit_pairing_and_forget() {
        assert!(p("pair").is_err());
        assert!(p("pair --name pc --code secret").is_err());
        assert_eq!(
            p("pair --name pc").unwrap(),
            Command::Pair { name: "pc".into() }
        );
        assert!(p("forget").is_err());
        assert_eq!(p("forget --confirm-local-forget").unwrap(), Command::Forget);
    }
}
