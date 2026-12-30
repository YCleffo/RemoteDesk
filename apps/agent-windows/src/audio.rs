//! Playback from the default render endpoint only. This module has no network
//! access. The session worker owns and drops the source on mute or lease loss.
use opus1::{Application, Bitrate, Channels, OpusEncoder, SampleRate};
use std::num::NonZeroU32;
use windows::Win32::{
    Media::Audio::*,
    System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
};
use zeroize::{Zeroize, Zeroizing};

const FRAMES: usize = 960; // 20 ms at 48 kHz
const CHANNELS: usize = 2;
const SAMPLES: usize = FRAMES * CHANNELS;
const MAX_PACKET: usize = 4800; // 100 ms per WASAPI read
type AudioResult<T> = Result<T, &'static str>;

pub(crate) struct Encoder(OpusEncoder);

impl Encoder {
    pub(crate) fn new() -> AudioResult<Self> {
        let mut codec = OpusEncoder::new(SampleRate::Hz48000, Channels::Stereo, Application::Audio)
            .map_err(|_| "Opus unavailable")?;
        codec.set_bitrate(Bitrate::BitsPerSecond(NonZeroU32::new(96_000).unwrap()));
        codec
            .set_complexity(5)
            .map_err(|_| "Opus configuration unavailable")?;
        Ok(Self(codec))
    }
    pub(crate) fn encode(&mut self, samples: &[i16]) -> AudioResult<Vec<u8>> {
        if samples.len() != SAMPLES {
            return Err("invalid PCM length");
        }
        let mut packet = Zeroizing::new([0u8; 1200]);
        let bytes = self
            .0
            .encode_i16(samples, FRAMES, packet.as_mut())
            .map_err(|_| "Opus encoding failed")?;
        Ok(packet[..bytes].to_vec())
    }
}

struct Pcm(Zeroizing<Vec<i16>>);

impl Pcm {
    fn new() -> Self {
        Self(Zeroizing::new(Vec::with_capacity(
            MAX_PACKET * CHANNELS + SAMPLES,
        )))
    }
    fn append(
        &mut self,
        frames: usize,
        discontinuity: bool,
        bytes: Option<&[u8]>,
    ) -> AudioResult<()> {
        if discontinuity {
            self.0.zeroize();
        }
        if frames > MAX_PACKET || self.0.len() >= SAMPLES {
            return Err("playback queue overflow");
        }
        let samples = frames * CHANNELS;
        if let Some(raw) = bytes {
            if raw.len() != samples * 2 {
                return Err("invalid playback format");
            }
            self.0.extend(
                raw.as_chunks::<2>()
                    .0
                    .iter()
                    .map(|p| i16::from_le_bytes([p[0], p[1]])),
            );
        } else {
            let total = self.0.len() + samples;
            self.0.resize(total, 0);
        }
        Ok(())
    }
    fn take(&mut self, encoder: &mut Encoder) -> AudioResult<Option<Vec<u8>>> {
        if self.0.len() < SAMPLES {
            return Ok(None);
        }
        let packet = encoder.encode(&self.0[..SAMPLES])?;
        let len = self.0.len() - SAMPLES;
        self.0.copy_within(SAMPLES.., 0);
        self.0[len..].zeroize();
        self.0.truncate(len);
        Ok(Some(packet))
    }
}

struct Packet<'a> {
    source: &'a IAudioCaptureClient,
    frames: u32,
}
impl Drop for Packet<'_> {
    fn drop(&mut self) {
        // SAFETY: one successful GetBuffer, same thread and frame count, no
        // slices survive the guard. This also covers early error returns.
        let _ = unsafe { self.source.ReleaseBuffer(self.frames) };
    }
}

pub(crate) struct Loopback {
    source: IAudioCaptureClient,
    client: IAudioClient,
    pcm: Pcm,
    encoder: Encoder,
    // COM must outlive the interfaces above on this worker thread.
    _com: super::encoder::Com,
}

impl Loopback {
    pub(crate) fn open() -> AudioResult<Self> {
        let com = super::encoder::initialize_com().map_err(|_| "audio COM unavailable")?;
        let encoder = Encoder::new()?;
        let format = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM as u16,
            nChannels: 2,
            nSamplesPerSec: 48_000,
            nAvgBytesPerSec: 192_000,
            nBlockAlign: 4,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        // SAFETY: COM initialized on this thread. The format is valid PCM for
        // the whole call. Shared LOOPBACK uses the render device exclusively as
        // a source. No capture/microphone endpoint is enumerated or activated.
        let (client, source) = unsafe {
            let devices: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_INPROC_SERVER)
                    .map_err(|_| "audio endpoint enumeration failed")?;
            let device = devices
                .GetDefaultAudioEndpoint(eRender, eConsole)
                .map_err(|_| "no playback endpoint")?;
            let client: IAudioClient = device
                .Activate(CLSCTX_INPROC_SERVER, None)
                .map_err(|_| "playback device unavailable")?;
            client
                .Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    AUDCLNT_STREAMFLAGS_LOOPBACK
                        | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                        | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                    400_000,
                    0,
                    &format,
                    None,
                )
                .map_err(|_| "loopback format unavailable")?;
            let source: IAudioCaptureClient =
                client.GetService().map_err(|_| "loopback unavailable")?;
            client
                .Start()
                .map_err(|_| "cannot start playback loopback")?;
            (client, source)
        };
        Ok(Self {
            source,
            client,
            pcm: Pcm::new(),
            encoder,
            _com: com,
        })
    }

    pub(crate) fn next(&mut self) -> AudioResult<Option<Vec<u8>>> {
        if let Some(encoded) = self.pcm.take(&mut self.encoder)? {
            return Ok(Some(encoded));
        }
        let mut data = std::ptr::null_mut();
        let (mut frames, mut flags) = (0, 0);
        // SAFETY: reader belongs to this worker, no other outstanding packet.
        // WASAPI initializes each output, and empty buffers require no release.
        unsafe {
            if self
                .source
                .GetNextPacketSize()
                .map_err(|_| "playback device changed")?
                == 0
            {
                return Ok(None);
            }
            self.source
                .GetBuffer(&mut data, &mut frames, &mut flags, None, None)
                .map_err(|_| "playback unavailable")?;
        }
        if frames == 0 {
            return Ok(None);
        }
        let packet = Packet {
            source: &self.source,
            frames,
        };
        if frames as usize > MAX_PACKET {
            return Err("unexpected playback packet");
        }
        let bytes = if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 {
            None
        } else {
            if data.is_null() {
                return Err("empty playback packet");
            }
            // SAFETY: client initialized for 4 bytes/frame, bounded above.
            // Byte reads need no alignment. append copies before ReleaseBuffer.
            Some(unsafe { std::slice::from_raw_parts(data, frames as usize * 4) })
        };
        self.pcm.append(
            frames as usize,
            flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32 != 0,
            bytes,
        )?;
        drop(packet);
        self.pcm.take(&mut self.encoder)
    }
}

impl Drop for Loopback {
    fn drop(&mut self) {
        // SAFETY: started client remains on its original COM thread.
        let _ = unsafe { self.client.Stop() };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounds_discontinuities_and_decodable_opus_without_reading_a_device() {
        let mut pcm = Pcm::new();
        let mut encoder = Encoder::new().unwrap();
        assert!(encoder.encode(&[0; 100]).is_err());
        assert!(pcm.append(MAX_PACKET + 1, false, None).is_err());
        assert!(pcm.append(20, false, Some(&[0; 79])).is_err());
        pcm.append(480, false, Some(&[0x20; 1920])).unwrap();
        assert!(pcm.take(&mut encoder).unwrap().is_none());
        pcm.append(480, true, None).unwrap();
        assert!(pcm.take(&mut encoder).unwrap().is_none());
        pcm.append(480, false, None).unwrap();
        let packet = pcm.take(&mut encoder).unwrap().unwrap();
        assert!((1..=1200).contains(&packet.len()));
        let mut decoder = opus1::OpusDecoder::new(SampleRate::Hz48000, Channels::Stereo).unwrap();
        let mut decoded = [0i16; SAMPLES];
        assert_eq!(
            decoder.decode_i16(&packet, FRAMES, &mut decoded).unwrap(),
            FRAMES
        );
        assert!(decoded.iter().all(|x| x.abs() <= 2));
        assert!(pcm.0.is_empty());
    }
}
