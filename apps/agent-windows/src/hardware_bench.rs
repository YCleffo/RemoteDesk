//! Generated NV12 input only. Exercise the live hardware path without fallback.
use super::hardware::Hardware;
use std::{error::Error, time::Instant};
type Result<T> = std::result::Result<T, Box<dyn Error>>;
const W: u32 = 1280;
const H: u32 = 720;
const FRAMES: u32 = 30;

fn pattern(frame: u32, data: &mut [u8]) {
    let plane = (W * H) as usize;
    let x = ((frame * 27) % (W - 96)) as usize;
    data[..plane].fill(33);
    data[plane..].fill(128);
    for row in data[..plane].as_chunks_mut::<{ W as usize }>().0 {
        row[x..x + 96].fill(205);
    }
}

pub fn synthetic(mut consume: impl FnMut(&[u8]) -> Result<()>) -> Result<(f64, f64)> {
    let total = Instant::now();
    let mut encoder = Hardware::new(W, H, 4_000_000, super::h264::FPS)?;
    let mut data =
        vec![0; super::pixels::nv12_size(W as usize, H as usize).ok_or("invalid dimensions")?];
    let mut first = 0.;
    let start = Instant::now();
    for frame in 0..FRAMES {
        pattern(frame, &mut data);
        let bytes = encoder.push(&data)?;
        if frame == 0 {
            first = total.elapsed().as_secs_f64() * 1000.;
        }
        consume(&bytes)?;
    }
    Ok((first, start.elapsed().as_secs_f64()))
}

pub fn run() -> Result<()> {
    let mut bytes = 0usize;
    let (first, elapsed) = synthetic(|packet| {
        bytes += packet.len();
        Ok(())
    })?;
    println!(
        "codec=H264 implementation=hardware-MFT synthetic=true annex_b=true idr=true source=NV12 width={W} height={H} input_frames={FRAMES} output_samples={FRAMES} bytes={bytes} first_frame_ms={first:.1} elapsed_s={elapsed:.3} encode_fps={:.2}",
        f64::from(FRAMES) / elapsed
    );
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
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
