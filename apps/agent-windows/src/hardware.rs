//! A low-latency asynchronous H.264 MFT. One input must produce a
//! corresponding sample within a bounded wait, without driver lookahead.
use super::{encoder, h264, pixels};
use std::{
    error::Error,
    time::{Duration, Instant},
};
use windows::{Win32::Media::MediaFoundation::*, core::Interface};
use zeroize::Zeroizing;

type Result<T> = std::result::Result<T, Box<dyn Error>>;

struct Activated(IMFActivate);
impl Drop for Activated {
    fn drop(&mut self) {
        // SAFETY: activated transform is no longer in use; release vendor resources.
        unsafe {
            let _ = self.0.ShutdownObject();
        }
    }
}
struct Streaming(IMFTransform);
impl Drop for Streaming {
    fn drop(&mut self) {
        // SAFETY: best-effort cleanup of this transform, while COM/MF are initialized.
        unsafe {
            let _ = self.0.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
            let _ = self.0.ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
        }
    }
}

// A structural Annex B check, not a full H.264 decoder.
fn nal_flags(data: &[u8]) -> Option<(bool, bool)> {
    if !data.starts_with(&[0, 0, 1]) && !data.starts_with(&[0, 0, 0, 1]) {
        return None;
    }
    let mut vcl = false;
    let mut idr = false;
    for (i, prefix) in data.windows(3).enumerate() {
        if prefix == [0, 0, 1] {
            let header = *data.get(i + 3)?;
            let kind = header & 31;
            if header & 128 != 0 || kind == 0 {
                return None;
            }
            vcl |= matches!(kind, 1..=5);
            idr |= kind == 5;
        }
    }
    Some((vcl, idr))
}

fn decodable_start(data: &[u8]) -> bool {
    let mut parameters = false;
    let mut picture = false;
    for header in data
        .windows(4)
        .filter(|v| v[..3] == [0, 0, 1])
        .map(|v| v[3] & 31)
    {
        match header {
            7 => parameters = true,
            8 => picture = true,
            5 => return parameters && picture,
            _ => {}
        }
    }
    false
}

pub struct Hardware {
    streaming: Streaming,
    events: IMFMediaEventGenerator,
    _activation: Activated,
    input: u32,
    output: u32,
    size: usize,
    next: u32,
    fps: u32,
    credits: u8,
    _mf: encoder::MediaFoundation,
    _com: encoder::Com,
}

impl Hardware {
    pub fn new(width: u32, height: u32, bitrate: u32, fps: u32) -> Result<Self> {
        let size =
            pixels::nv12_size(width as usize, height as usize).ok_or("invalid dimensions")?;
        if !(250_000..=20_000_000).contains(&bitrate) {
            return Err("unsupported bitrate".into());
        }
        let (com, mf) = encoder::initialize()?;
        let activation = encoder::hardware_h264_candidates()?
            .into_iter()
            .next()
            .ok_or("no hardware H.264 encoder")?;
        // SAFETY: the enumerated activation, transform and event generator
        // stay on the owning COM thread. Guards shut down before MF and COM.
        unsafe {
            let activation = Activated(activation);
            let transform: IMFTransform = activation.0.ActivateObject()?;
            let attrs = transform.GetAttributes()?;
            if attrs.GetUINT32(&MF_TRANSFORM_ASYNC).unwrap_or(0) != 1 {
                return Err("hardware encoding requires an asynchronous MFT".into());
            }
            attrs.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
            let _ = attrs.SetUINT32(&MF_LOW_LATENCY, 1);
            let events: IMFMediaEventGenerator = transform.cast()?;
            let (mut ins, mut outs) = (0, 0);
            transform.GetStreamCount(&mut ins, &mut outs)?;
            if ins != 1 || outs != 1 {
                return Err("unsupported hardware stream count".into());
            }
            let (mut input, mut output) = ([0], [0]);
            if let Err(e) = transform.GetStreamIDs(&mut input, &mut output)
                && e.code() != windows::Win32::Foundation::E_NOTIMPL
            {
                return Err(e.into());
            }
            let output_type = super::h264::media_type(MFVideoFormat_H264, width, height, fps)?;
            output_type.SetUINT32(&MF_MT_AVG_BITRATE, bitrate)?;
            output_type.SetUINT32(&MF_MT_MPEG2_PROFILE, 66)?;
            transform.SetOutputType(output[0], &output_type, 0)?;
            transform.SetInputType(
                input[0],
                &super::h264::media_type(MFVideoFormat_NV12, width, height, fps)?,
                0,
            )?;
            let streaming = Streaming(transform);
            let transform = &streaming.0;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;

            Ok(Self {
                streaming,
                events,
                _activation: activation,
                input: input[0],
                output: output[0],
                size,
                next: 0,
                fps,
                credits: 0,
                _mf: mf,
                _com: com,
            })
        }
    }

    pub fn push(&mut self, data: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
        if data.len() != self.size || self.next >= self.fps * 60 * 31 {
            return Err("invalid hardware input".into());
        }
        let budget = Duration::from_millis(if self.next == 0 { 200 } else { 64 });
        let start = Instant::now();
        let mut sent = false;
        for _ in 0..=260 {
            if start.elapsed() >= budget {
                return Err("hardware encoder exceeded frame deadline".into());
            }
            if !sent && self.credits > 0 {
                let sample = h264::input_sample(self.next, data, self.fps)?;
                // SAFETY: each ProcessInput consumes exactly one NeedInput
                // event. The buffer matches the transform's NV12 dimensions.
                unsafe {
                    self.streaming.0.ProcessInput(self.input, &sample, 0)?;
                }
                self.credits -= 1;
                sent = true;
            }
            // SAFETY: the event generator belongs to our initialized transform.
            // Read only available events. Never wait indefinitely in GetEvent.
            let kind = unsafe {
                let event = match self.events.GetEvent(MF_EVENT_FLAG_NO_WAIT) {
                    Ok(event) => event,
                    Err(e) if e.code() == MF_E_NO_EVENTS_AVAILABLE => {
                        std::thread::sleep(Duration::from_millis(1));
                        continue;
                    }
                    Err(e) => return Err(e.into()),
                };
                event.GetStatus()?.ok()?;
                event.GetType()?
            };
            if kind == METransformNeedInput.0 as u32 && self.credits < 32 {
                self.credits += 1;
            } else if kind == METransformHaveOutput.0 as u32 && sent {
                let frame = h264::output_packet(&self.streaming.0, self.output)?
                    .ok_or("missing encoder output")?;
                if frame.len() > 2 * 1024 * 1024
                    || !matches!(nal_flags(&frame), Some((true, _)))
                    || (self.next == 0 && !decodable_start(&frame))
                {
                    return Err("invalid low-latency Annex B output".into());
                }
                self.next += 1;
                return Ok(frame);
            } else if kind == MEError.0 as u32
                || kind == METransformHaveOutput.0 as u32
                || self.credits >= 32
            {
                return Err("invalid hardware event sequence".into());
            }
        }
        Err("hardware event budget exhausted".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn annex_b_requires_valid_headers() {
        assert_eq!(nal_flags(&[0, 0, 0, 1, 0x65, 0x80]), Some((true, true)));
        assert_eq!(nal_flags(&[0, 0, 1, 0x41, 0x80]), Some((true, false)));
        assert_eq!(nal_flags(&[0, 0, 1, 0x67, 0x80]), Some((false, false)));
        assert!(nal_flags(&[1, 2, 3]).is_none());
        assert!(nal_flags(&[0, 0, 1]).is_none());
        assert!(nal_flags(&[0, 0, 1, 0xe5]).is_none());
    }

    #[test]
    fn first_sample_requires_parameter_sets_and_idr() {
        let start = [
            0, 0, 0, 1, 0x67, 0x42, 0x00, 0x1f, 0, 0, 1, 0x68, 0x80, 0, 0, 1, 0x65, 0x80,
        ];
        assert!(decodable_start(&start));
        assert!(!decodable_start(&start[..13]));
        assert!(!decodable_start(&start[8..]));
        assert!(!decodable_start(&[0, 0, 1, 0x65]));
    }
}
