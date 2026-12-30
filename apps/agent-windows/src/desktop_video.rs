//! The real-time encoder owns all Media Foundation objects on one thread.
//! A driver that cannot emit low-latency frames is retired for this session.
use crate::{
    desktop_host::{Quality, VideoOptions},
    h264,
    hardware::Hardware,
};
use std::{
    error::Error,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

type Result<T> = std::result::Result<T, Box<dyn Error>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Settings {
    pub(crate) epoch: u64,
    pub(crate) monitor: u8,
    pub(crate) video: VideoOptions,
    pub(crate) size: (usize, usize),
}

impl Settings {
    fn bitrate(self) -> u32 {
        let profile = match self.video.quality {
            Quality::Economy => 900_000,
            Quality::Balanced => 2_500_000,
            Quality::Detail => 4_500_000,
        };
        if self.video.max_kbps == 0 {
            profile
        } else {
            profile.min(u32::from(self.video.max_kbps) * 1000)
        }
    }

    fn fps(self) -> u32 {
        if self.video.fps == 0 {
            h264::FPS
        } else {
            u32::from(self.video.fps)
        }
    }

    pub(crate) fn duration(self) -> Duration {
        Duration::from_nanos(1_000_000_000 / u64::from(self.fps()))
    }
}

enum Codec {
    Hardware(Hardware),
    Software(h264::Encoder),
}

pub(crate) struct Video {
    current: Option<(Settings, Codec)>,
    software_only: bool,
    last_start: Option<Instant>,
}

impl Video {
    pub(crate) fn new() -> Self {
        Self {
            current: None,
            software_only: false,
            last_start: None,
        }
    }
    pub(crate) fn reset(&mut self) {
        self.current = None;
        self.last_start = None;
    }
    pub(crate) fn hardware(&self) -> bool {
        matches!(self.current, Some((_, Codec::Hardware(_))))
    }
    pub(crate) fn can_refresh(&self) -> bool {
        self.last_start
            .is_none_or(|s| s.elapsed() >= Duration::from_secs(1))
    }
    fn prepare(&mut self, settings: Settings) -> Result<()> {
        if self
            .current
            .as_ref()
            .is_some_and(|(old, _)| *old == settings)
        {
            return Ok(());
        }
        self.reset();
        let (w, h) = (settings.size.0 as u32, settings.size.1 as u32);
        let bitrate = settings.bitrate();
        let codec = if !settings.video.software
            && !self.software_only
            && let Ok(hw) = Hardware::new(w, h, bitrate, settings.fps())
        {
            Codec::Hardware(hw)
        } else {
            // A user preference is reversible. Only actual driver errors
            // disable hardware for the rest of this desktop session.
            self.software_only |= !settings.video.software;
            Codec::Software(h264::Encoder::new_at(w, h, bitrate, settings.fps())?)
        };
        self.current = Some((settings, codec));
        self.last_start = Some(Instant::now());
        Ok(())
    }

    pub(crate) fn encode(
        &mut self,
        settings: Settings,
        frame: &[u8],
        current: impl Fn() -> bool,
    ) -> Result<Option<Zeroizing<Vec<u8>>>> {
        self.prepare(settings)?;
        if !current() {
            return Ok(None);
        }
        if let Some((_, Codec::Hardware(hw))) = &mut self.current {
            match hw.push(frame) {
                Ok(output) => return Ok(Some(output)),
                Err(_) => {
                    // A new software encoder begins with headers and an IDR.
                    self.reset();
                    self.software_only = true;
                    self.prepare(settings)?;
                }
            }
        }
        if !current() {
            return Ok(None);
        }
        let Some((_, Codec::Software(sw))) = &mut self.current else {
            return Err("video encoder missing".into());
        };
        let mut packet = None;
        sw.push(frame, |bytes| {
            if packet.is_some() || bytes.len() > 2 * 1024 * 1024 {
                return Err("desktop packet bounds".into());
            }
            packet = Some(Zeroizing::new(bytes.to_vec()));
            Ok(())
        })?;
        Ok(packet)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selected_bitrates_and_recovery_reset() {
        let mut settings = Settings {
            epoch: 0,
            monitor: 0,
            video: VideoOptions::default(),
            size: (1280, 720),
        };
        assert_eq!(settings.bitrate(), 2_500_000);
        settings.video.quality = Quality::Detail;
        assert_eq!(settings.bitrate(), 4_500_000);
        settings.video.quality = Quality::Economy;
        assert_eq!(settings.bitrate(), 900_000);
        assert_eq!(settings.fps(), 30);
        settings.video.max_kbps = 1500;
        assert_eq!(settings.bitrate(), 900_000);
        settings.video.quality = Quality::Detail;
        assert_eq!(settings.bitrate(), 1_500_000);
        settings.video.fps = 20;
        assert_eq!(settings.duration(), Duration::from_millis(50));
        let mut video = Video::new();
        video.software_only = true;
        video.last_start = Some(Instant::now());
        assert!(!video.can_refresh());
        video.reset();
        assert!(video.can_refresh() && video.software_only);
    }
}
