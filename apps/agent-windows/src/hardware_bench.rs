//! Synthetic-only hardware H.264 diagnostic, not a desktop encoder.
//! No capture, network, file output or fallback to a software transform.
use std::{
    error::Error,
    mem::ManuallyDrop,
    ptr,
    time::{Duration, Instant},
};
use windows::{Win32::Media::MediaFoundation::*, core::Interface};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const W: u32 = 1280;
const H: u32 = 720;
const FRAMES: u32 = 30;
const LIMIT: Duration = Duration::from_secs(8);
const MAX_SAMPLE: u32 = 16 * 1024 * 1024;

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

fn pattern(frame: u32, data: &mut [u8]) {
    let plane = (W * H) as usize;
    let x = ((frame * 27) % (W - 96)) as usize;
    data[..plane].fill(33);
    data[plane..].fill(128);
    for row in data[..plane].as_chunks_mut::<{ W as usize }>().0 {
        row[x..x + 96].fill(205);
    }
}

fn input_sample(frame: u32, data: &mut [u8]) -> Result<IMFSample> {
    pattern(frame, data);
    // SAFETY: exact bounded NV12 buffer, valid lock pointers, paired Unlock.
    unsafe {
        let buffer = MFCreateMemoryBuffer(data.len() as u32)?;
        let mut dst = ptr::null_mut();
        let mut cap = 0;
        buffer.Lock(&mut dst, Some(&mut cap), None)?;
        if dst.is_null() || cap < data.len() as u32 {
            buffer.Unlock()?;
            return Err("invalid hardware input buffer".into());
        }
        ptr::copy_nonoverlapping(data.as_ptr(), dst, data.len());
        buffer.Unlock()?;
        buffer.SetCurrentLength(data.len() as u32)?;
        let sample = MFCreateSample()?;
        sample.AddBuffer(&buffer)?;
        sample.SetSampleTime(i64::from(frame) * super::h264::FRAME_DURATION)?;
        sample.SetSampleDuration(super::h264::FRAME_DURATION)?;
        Ok(sample)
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

fn output_size(transform: &IMFTransform, id: u32) -> Result<(u32, bool)> {
    // SAFETY: all output references are released exactly once. Output stays in memory.
    unsafe {
        let info = transform.GetOutputStreamInfo(id)?;
        let flags =
            (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0) as u32;
        let sample = if info.dwFlags & flags != 0 {
            None
        } else {
            let size = info.cbSize.max(1024 * 1024);
            if size > MAX_SAMPLE {
                return Err("hardware output exceeds limit".into());
            }
            let sample = MFCreateSample()?;
            sample.AddBuffer(&MFCreateMemoryBuffer(size)?)?;
            Some(sample)
        };
        let mut out = [MFT_OUTPUT_DATA_BUFFER {
            dwStreamID: id,
            pSample: ManuallyDrop::new(sample),
            dwStatus: 0,
            pEvents: ManuallyDrop::new(None),
        }];
        let mut status = 0;
        let result = transform.ProcessOutput(0, &mut out, &mut status);
        let sample = ManuallyDrop::take(&mut out[0].pSample);
        let _events = ManuallyDrop::take(&mut out[0].pEvents);
        result?;
        let sample = sample.ok_or("missing hardware output")?;
        let size = sample.GetTotalLength()?;
        if size == 0 || size > MAX_SAMPLE {
            return Err("invalid hardware output length".into());
        }
        let buffer = sample.ConvertToContiguousBuffer()?;
        let mut data = ptr::null_mut();
        let (mut cap, mut len) = (0, 0);
        buffer.Lock(&mut data, Some(&mut cap), Some(&mut len))?;
        let flags = if !data.is_null() && len == size && len <= cap {
            nal_flags(std::slice::from_raw_parts(data, len as usize))
        } else {
            None
        };
        buffer.Unlock()?;
        let (vcl, idr) = flags.ok_or("invalid Annex B hardware sample")?;
        if !vcl {
            return Err("hardware sample contains no VCL NAL".into());
        }
        Ok((size, idr))
    }
}

fn benchmark(activation: IMFActivate) -> Result<(u32, u64, f64)> {
    // SAFETY: the activation is enumerated by MF; all interfaces are owned,
    // used on this thread, and dropped before shutdown of MF and COM.
    unsafe {
        let activation = Activated(activation);
        let transform: IMFTransform = activation.0.ActivateObject()?;
        let attrs = transform.GetAttributes()?;
        if attrs.GetUINT32(&MF_TRANSFORM_ASYNC).unwrap_or(0) != 1 {
            return Err("hardware diagnostic requires an asynchronous MFT".into());
        }
        attrs.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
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
        let output_type = super::h264::media_type(MFVideoFormat_H264, W, H)?;
        output_type.SetUINT32(&MF_MT_AVG_BITRATE, 4_000_000)?;
        output_type.SetUINT32(&MF_MT_MPEG2_PROFILE, 66)?;
        transform.SetOutputType(output[0], &output_type, 0)?;
        transform.SetInputType(
            input[0],
            &super::h264::media_type(MFVideoFormat_NV12, W, H)?,
            0,
        )?;
        let streaming = Streaming(transform);
        let transform = &streaming.0;
        transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
        transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
        let mut data = vec![
            0;
            super::pixels::nv12_size(W as usize, H as usize)
                .ok_or("invalid synthetic dimensions")?
        ];
        let mut submitted = 0;
        let mut produced = 0;
        let mut bytes = 0u64;
        let mut draining = false;
        let mut saw_idr = false;
        let start = Instant::now();
        for _ in 0..=4096 {
            if start.elapsed() >= LIMIT {
                return Err("hardware event deadline exceeded".into());
            }
            let event = match events.GetEvent(MF_EVENT_FLAG_NO_WAIT) {
                Ok(event) => event,
                Err(e) if e.code() == MF_E_NO_EVENTS_AVAILABLE => {
                    std::thread::sleep(Duration::from_millis(2));
                    continue;
                }
                Err(e) => return Err(e.into()),
            };
            event.GetStatus()?.ok()?;
            let kind = event.GetType()?;
            if kind == METransformNeedInput.0 as u32 && !draining {
                let sample = input_sample(submitted, &mut data)?;
                transform.ProcessInput(input[0], &sample, 0)?;
                submitted += 1;
                if submitted == FRAMES {
                    transform
                        .ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, input[0] as usize)?;
                    transform.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0)?;
                    draining = true;
                }
            } else if kind == METransformHaveOutput.0 as u32 {
                let (size, idr) = output_size(transform, output[0])?;
                bytes += u64::from(size);
                saw_idr |= idr;
                produced += 1;
                if produced > FRAMES {
                    return Err("unexpected hardware output count".into());
                }
            } else if kind == METransformDrainComplete.0 as u32 {
                if !draining || submitted != FRAMES || produced != FRAMES || bytes == 0 || !saw_idr
                {
                    return Err("incomplete hardware output".into());
                }
                return Ok((produced, bytes, start.elapsed().as_secs_f64()));
            } else if kind == MEError.0 as u32 {
                return Err("hardware transform reported an error".into());
            }
        }
        Err("hardware event budget exhausted".into())
    }
}

pub fn run() -> Result<()> {
    let (_com, _mf) = super::encoder::initialize()?;
    let candidates = super::encoder::hardware_h264_candidates()?;
    println!("hardware_h264_candidates={}", candidates.len());
    // Test only the first ranked hardware candidate. No silent fallback.
    let candidate = candidates
        .into_iter()
        .next()
        .ok_or("no H.264 hardware encoder")?;
    let (frames, bytes, elapsed) = benchmark(candidate)?;
    println!(
        "codec=H264 implementation=hardware-MFT synthetic=true annex_b=true idr=true source=NV12 width={W} height={H} input_frames={FRAMES} output_samples={frames} bytes={bytes} elapsed_s={elapsed:.3} encode_fps={:.2}",
        f64::from(FRAMES) / elapsed
    );
    Ok(())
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
    fn synthetic_pattern_has_valid_nv12_planes_and_motion() {
        let mut data = vec![0; super::super::pixels::nv12_size(W as usize, H as usize).unwrap()];
        let plane = (W * H) as usize;
        pattern(0, &mut data);
        assert_eq!(data[0], 205);
        assert_eq!(data[96], 33);
        assert!(data[plane..].iter().all(|v| *v == 128));
        pattern(10, &mut data);
        assert_eq!(data[0], 33);
        assert_eq!(data[270], 205);
    }
}
