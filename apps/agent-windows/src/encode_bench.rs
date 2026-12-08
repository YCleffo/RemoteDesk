use super::h264::Encoder;
use std::{error::Error, time::Instant};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const W: u32 = 1280;
const H: u32 = 720;
const FRAMES: u32 = 30;

pub fn synthetic(mut consume: impl FnMut(&[u8]) -> Result<()>) -> Result<()> {
    let mut encoder = Encoder::new(W, H, 4_000_000)?;
    let pitch = W as usize * 4;
    let mut bgra = vec![0u8; pitch * H as usize];
    for frame in 0..FRAMES {
        for pixel in bgra.as_chunks_mut::<4>().0 {
            *pixel = [20, 20, 20, 255];
        }
        let x = ((frame * 27) % (W - 96)) as usize;
        for row in bgra.chunks_exact_mut(pitch) {
            for pixel in row[x * 4..(x + 96) * 4].as_chunks_mut::<4>().0 {
                *pixel = [220, 220, 220, 255];
            }
        }
        let data = super::pixels::bgra_to_nv12(&bgra, W as usize, H as usize, pitch)?;
        encoder.push(&data, &mut consume)?;
    }
    encoder.finish(consume)
}

pub fn run() -> Result<()> {
    let start = Instant::now();
    let mut count = 0;
    let mut bytes = 0;
    synthetic(|sample| {
        count += 1;
        bytes += sample.len();
        Ok(())
    })?;
    let elapsed = start.elapsed().as_secs_f64();
    println!(
        "codec=H264 implementation=Microsoft-software synthetic=true source=BGRA width={W} height={H} input_frames={FRAMES} output_samples={count} bytes={bytes} elapsed_s={elapsed:.3} pipeline_fps={:.2}",
        f64::from(FRAMES) / elapsed
    );
    if count != FRAMES || bytes == 0 {
        return Err("encoder did not produce all expected samples".into());
    }
    Ok(())
}
