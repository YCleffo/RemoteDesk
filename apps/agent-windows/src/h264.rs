//! Bounded Media Foundation H.264 samples and synchronous software encoder.
use std::{error::Error, mem::ManuallyDrop, ptr};
use windows::Win32::{
    Media::MediaFoundation::*,
    System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
};
use zeroize::Zeroizing;

type Result<T> = std::result::Result<T, Box<dyn Error>>;
pub const FPS: u32 = 30;
const MAX_OUTPUT: u32 = 16 * 1024 * 1024;

fn packed(a: u32, b: u32) -> u64 {
    (u64::from(a) << 32) | u64::from(b)
}
pub(crate) fn media_type(
    subtype: windows::core::GUID,
    w: u32,
    h: u32,
    fps: u32,
) -> Result<IMFMediaType> {
    if !(1..=FPS).contains(&fps) {
        return Err("unsupported frame rate".into());
    }
    // SAFETY: MF initialized by caller; all COM references are owned.
    unsafe {
        let mt = MFCreateMediaType()?;
        mt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        mt.SetGUID(&MF_MT_SUBTYPE, &subtype)?;
        mt.SetUINT64(&MF_MT_FRAME_SIZE, packed(w, h))?;
        mt.SetUINT64(&MF_MT_FRAME_RATE, packed(fps, 1))?;
        mt.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, packed(1, 1))?;
        mt.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        mt.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
        mt.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
        Ok(mt)
    }
}
// Common bounded sample ownership for the asynchronous hardware transform
// and the synchronous Microsoft encoder. All calls stay on the owning thread.
pub(crate) fn input_sample(frame: u32, data: &[u8], fps: u32) -> Result<IMFSample> {
    let size = data.len();
    if size == 0 || size > 128 * 1024 * 1024 {
        return Err("unsupported input size".into());
    }
    // SAFETY: capacity is checked before copying exact-length NV12 data;
    // every successful Lock is matched with Unlock.
    unsafe {
        let buffer = MFCreateMemoryBuffer(size as u32)?;
        let mut dst = ptr::null_mut();
        let mut cap = 0;
        buffer.Lock(&mut dst, Some(&mut cap), None)?;
        if dst.is_null() || cap < (size as u32) {
            buffer.Unlock()?;
            return Err("invalid input buffer".into());
        }
        ptr::copy_nonoverlapping(data.as_ptr(), dst, size);
        buffer.Unlock()?;
        buffer.SetCurrentLength(size as u32)?;
        let sample = MFCreateSample()?;
        sample.AddBuffer(&buffer)?;
        let timestamp = |n: i64| n * 10_000_000 / i64::from(fps);
        let start = timestamp(i64::from(frame));
        sample.SetSampleTime(start)?;
        sample.SetSampleDuration(timestamp(i64::from(frame) + 1) - start)?;
        Ok(sample)
    }
}

pub(crate) fn output_packet(
    transform: &IMFTransform,
    id: u32,
) -> Result<Option<Zeroizing<Vec<u8>>>> {
    // SAFETY: ProcessOutput borrows the array. Both COM out-parameters are
    // taken once, including error exits. Copy within Lock/Unlock and never
    // pass a pointer to the consumer.
    unsafe {
        let info = transform.GetOutputStreamInfo(id)?;
        let flags =
            (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0) as u32;
        let sample = if info.dwFlags & flags != 0 {
            None
        } else {
            let capacity = info.cbSize.max(1024 * 1024);
            if capacity > MAX_OUTPUT {
                return Err("encoder output exceeds limit".into());
            }
            let sample = MFCreateSample()?;
            sample.AddBuffer(&MFCreateMemoryBuffer(capacity)?)?;
            Some(sample)
        };
        let mut output = [MFT_OUTPUT_DATA_BUFFER {
            dwStreamID: id,
            pSample: ManuallyDrop::new(sample),
            dwStatus: 0,
            pEvents: ManuallyDrop::new(None),
        }];
        let mut status = 0;
        let result = transform.ProcessOutput(0, &mut output, &mut status);
        let sample = ManuallyDrop::take(&mut output[0].pSample);
        let _events = ManuallyDrop::take(&mut output[0].pEvents);
        if result
            .as_ref()
            .is_err_and(|e| e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT)
        {
            return Ok(None);
        }
        result?;
        let sample = sample.ok_or("missing encoded sample")?;
        let buffer = sample.ConvertToContiguousBuffer()?;
        let mut data = ptr::null_mut();
        let (mut cap, mut len) = (0, 0);
        buffer.Lock(&mut data, Some(&mut cap), Some(&mut len))?;
        if len > cap || len > MAX_OUTPUT || (len > 0 && data.is_null()) {
            buffer.Unlock()?;
            return Err("invalid encoded buffer".into());
        }
        let bytes = if len == 0 {
            Zeroizing::new(Vec::new())
        } else {
            Zeroizing::new(std::slice::from_raw_parts(data, len as usize).to_vec())
        };
        buffer.Unlock()?;
        Ok(Some(bytes))
    }
}

pub struct Encoder {
    transform: IMFTransform,
    width: u32,
    height: u32,
    next: u32,
    fps: u32,
    ended: bool,
    // MF shuts down before COM; transform is dropped before either guard.
    _mf: super::encoder::MediaFoundation,
    _com: super::encoder::Com,
}
impl Encoder {
    pub fn new(width: u32, height: u32, bitrate: u32) -> Result<Self> {
        Self::new_at(width, height, bitrate, FPS)
    }

    pub fn new_at(width: u32, height: u32, bitrate: u32, fps: u32) -> Result<Self> {
        super::pixels::nv12_size(width as usize, height as usize)
            .ok_or("unsupported encoder dimensions")?;
        if !(250_000..=20_000_000).contains(&bitrate) {
            return Err("unsupported bitrate".into());
        }
        let (com, mf) = super::encoder::initialize()?;
        // SAFETY: documented Microsoft software encoder with one input/output stream.
        unsafe {
            let transform: IMFTransform =
                CoCreateInstance(&CMSH264EncoderMFT, None, CLSCTX_INPROC_SERVER)?;
            // Some Windows builds expose this hint through MFT attributes.
            if let Ok(attributes) = transform.GetAttributes() {
                let _ = attributes.SetUINT32(&MF_LOW_LATENCY, 1);
            }
            let output = media_type(MFVideoFormat_H264, width, height, fps)?;
            output.SetUINT32(&MF_MT_AVG_BITRATE, bitrate)?;
            output.SetUINT32(&MF_MT_MPEG2_PROFILE, 66)?;
            transform.SetOutputType(0, &output, 0)?;
            transform.SetInputType(0, &media_type(MFVideoFormat_NV12, width, height, fps)?, 0)?;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            Ok(Self {
                transform,
                width,
                height,
                next: 0,
                fps,
                ended: false,
                _mf: mf,
                _com: com,
            })
        }
    }
    pub fn push(
        &mut self,
        data: &[u8],
        mut consume: impl FnMut(&[u8]) -> Result<()>,
    ) -> Result<()> {
        if self.ended || self.next >= self.fps * 60 * 31 {
            return Err("encoder frame limit or ended".into());
        }
        let size = super::pixels::nv12_size(self.width as usize, self.height as usize)
            .ok_or("invalid dimensions")?;
        if data.len() != size {
            return Err("invalid NV12 buffer size".into());
        }
        let sample = input_sample(self.next, data, self.fps)?;
        // SAFETY: the transform is initialized for the validated NV12 layout.
        unsafe {
            self.transform.ProcessInput(0, &sample, 0)?;
        }
        self.next += 1;
        self.drain(&mut consume)
    }
    fn drain(&self, consume: &mut impl FnMut(&[u8]) -> Result<()>) -> Result<()> {
        for _ in 0..=304 {
            let Some(bytes) = output_packet(&self.transform, 0)? else {
                return Ok(());
            };
            if !bytes.is_empty() {
                consume(&bytes)?;
            }
        }
        Err("encoder output loop exceeded limit".into())
    }
    pub fn finish(&mut self, mut consume: impl FnMut(&[u8]) -> Result<()>) -> Result<()> {
        if self.ended {
            return Err("encoder already finished".into());
        }
        // SAFETY: stream has been initialized and is owned by this thread.
        unsafe {
            self.transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0)?;
            self.transform
                .ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0)?;
        }
        self.drain(&mut consume)?;
        unsafe {
            self.transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0)?;
        }
        self.ended = true;
        Ok(())
    }
}
impl Drop for Encoder {
    fn drop(&mut self) {
        if !self.ended {
            // SAFETY: best-effort flush on early exit, while MF/COM are alive.
            unsafe {
                let _ = self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
                let _ = self
                    .transform
                    .ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
            }
        }
    }
}
