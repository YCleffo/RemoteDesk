use std::{
    error::Error,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{HMODULE, RECT},
        Graphics::{
            Direct3D::D3D_DRIVER_TYPE_UNKNOWN, Direct3D11::*,
            Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM, Dxgi::*,
        },
    },
    core::Interface,
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
// The approval covers a fixed set of attached outputs. Never silently
// substitute a different monitor at the same index after a topology change.
#[derive(Clone, Copy, PartialEq, Default)]
pub struct Monitor {
    pub index: usize,
    name: [u16; 32],
    handle: usize,
    rect: RECT,
}

struct Display {
    monitor: Monitor,
    adapter: IDXGIAdapter1,
    output: IDXGIOutput,
    width: i32,
    height: i32,
    rect: RECT,
    rotation: i32,
}

fn displays() -> Result<Vec<Display>> {
    // SAFETY: COM outputs are owned by windows-rs; indices are bounded and
    // DXGI_ERROR_NOT_FOUND is the normal enumeration terminator.
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
        let mut result = Vec::new();
        for ai in 0..64 {
            let adapter = match factory.EnumAdapters1(ai) {
                Ok(a) => a,
                Err(e) if e.code() == DXGI_ERROR_NOT_FOUND => break,
                Err(e) => return Err(e.into()),
            };
            for oi in 0..64 {
                let output = match adapter.EnumOutputs(oi) {
                    Ok(o) => o,
                    Err(e) if e.code() == DXGI_ERROR_NOT_FOUND => break,
                    Err(e) => return Err(e.into()),
                };
                let desc = output.GetDesc()?;
                if desc.AttachedToDesktop.as_bool() {
                    let r = desc.DesktopCoordinates;
                    result.push(Display {
                        monitor: Monitor {
                            index: result.len(),
                            name: desc.DeviceName,
                            handle: desc.Monitor.0 as usize,
                            rect: r,
                        },
                        adapter: adapter.clone(),
                        output,
                        width: r.right - r.left,
                        height: r.bottom - r.top,
                        rect: r,
                        rotation: desc.Rotation.0,
                    });
                }
            }
        }
        Ok(result)
    }
}

pub fn monitors(first: usize) -> Result<Vec<Monitor>> {
    let screens = displays()?;
    let supported = |d: &Display| {
        d.rotation == 1
            && d.width > 0
            && d.height > 0
            && super::pixels::nv12_size(d.width as usize, d.height as usize).is_some()
    };
    let primary = screens
        .get(first)
        .filter(|d| supported(d))
        .ok_or("selected display unavailable")?;
    let mut selected = vec![primary.monitor];
    selected.extend(
        screens
            .iter()
            .filter(|d| d.monitor.index != first && supported(d))
            .take(7)
            .map(|d| d.monitor),
    );
    Ok(selected)
}

pub fn list() -> Result<()> {
    for (i, d) in displays()?.iter().enumerate() {
        println!(
            "display={i} width={} height={} rotation={}",
            d.width, d.height, d.rotation
        );
    }
    Ok(())
}

struct Frame<'a>(&'a IDXGIOutputDuplication);
impl Drop for Frame<'_> {
    fn drop(&mut self) {
        // SAFETY: constructed only after successful AcquireNextFrame.
        unsafe {
            let _ = self.0.ReleaseFrame();
        }
    }
}

pub struct DesktopCapture {
    output: IDXGIOutput,
    rect: RECT,
    rotation: i32,
    dup: IDXGIOutputDuplication,
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    staging: Option<ID3D11Texture2D>,
    dimensions: (u32, u32),
}

impl DesktopCapture {
    pub fn open(index: usize) -> Result<Self> {
        let display = displays()?
            .into_iter()
            .nth(index)
            .ok_or("display does not exist")?;
        Self::open_display(display)
    }

    pub fn open_approved(approved: Monitor) -> Result<Self> {
        let display = displays()?
            .into_iter()
            .nth(approved.index)
            .filter(|d| d.monitor == approved && d.rotation == 1)
            .ok_or("approved display changed")?;
        Self::open_display(display)
    }

    fn open_display(display: Display) -> Result<Self> {
        // SAFETY: resources are created, used and dropped on this thread. DXGI
        // receives references valid for each call, and returns owned interfaces.
        unsafe {
            let mut device = None;
            let mut context = None;
            D3D11CreateDevice(
                &display.adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
            let device = device.ok_or("D3D11 device missing")?;
            let context = context.ok_or("D3D11 context missing")?;
            let output: IDXGIOutput1 = display.output.cast()?;
            let dup = output.DuplicateOutput(&device)?;
            Ok(Self {
                output: display.output,
                rect: display.rect,
                rotation: display.rotation,
                dup,
                device,
                context,
                staging: None,
                dimensions: (0, 0),
            })
        }
    }

    pub fn geometry(&self) -> Result<RECT> {
        // SAFETY: the output is owned by this object and tied to the capture thread.
        let desc = unsafe { self.output.GetDesc()? };
        if self.rotation != 1
            || !desc.AttachedToDesktop.as_bool()
            || desc.Rotation.0 != 1
            || desc.DesktopCoordinates != self.rect
        {
            return Err("display changed, detached or is rotated".into());
        }
        Ok(self.rect)
    }

    fn read<T>(
        &mut self,
        wait: u32,
        encode: bool,
        use_frame: impl FnOnce(&[u8], usize, usize, usize) -> Result<T>,
    ) -> Result<Option<T>> {
        // SAFETY: the acquired frame is released on every exit. A mapped slice
        // never escapes Unmap or crosses a thread. Checked pitch includes only
        // the first width*4 bytes of the final row.
        unsafe {
            let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut resource = None;
            match self.dup.AcquireNextFrame(wait, &mut info, &mut resource) {
                Ok(()) => {}
                Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(None),
                Err(e) => return Err(e.into()),
            }
            let _frame = Frame(&self.dup);
            if encode {
                super::session::require_default_desktop()?;
            }
            let texture: ID3D11Texture2D = resource.ok_or("missing desktop resource")?.cast()?;
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            texture.GetDesc(&mut desc);
            let (w, h) = (desc.Width as usize, desc.Height as usize);
            if desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM || w == 0 || h == 0 {
                return Err("unexpected desktop texture format or dimensions".into());
            }
            if encode
                && (self.geometry()?.right - self.rect.left != w as i32
                    || self.rect.bottom - self.rect.top != h as i32
                    || super::pixels::nv12_size(w, h).is_none())
            {
                return Err("display changed or has unsupported dimensions".into());
            }
            if self.staging.is_none() || self.dimensions != (desc.Width, desc.Height) {
                self.dimensions = (desc.Width, desc.Height);
                desc.Usage = D3D11_USAGE_STAGING;
                desc.BindFlags = 0;
                desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
                desc.MiscFlags = 0;
                self.device
                    .CreateTexture2D(&desc, None, Some(&mut self.staging))?;
            }
            let target = self.staging.as_ref().ok_or("staging texture missing")?;
            self.context.CopyResource(target, &texture);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            self.context
                .Map(target, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            let pitch = mapped.RowPitch as usize;
            let value = (|| {
                let row = w.checked_mul(4).ok_or("mapped row overflow")?;
                if mapped.pData.is_null() || pitch < row {
                    return Err("invalid mapped texture".into());
                }
                if !encode {
                    return use_frame(&[], w, h, pitch);
                }
                let size = pitch
                    .checked_mul(h - 1)
                    .and_then(|v| v.checked_add(row))
                    .ok_or("mapped size overflow")?;
                if size > 128 * 1024 * 1024 {
                    return Err("invalid mapped texture bounds".into());
                }
                use_frame(
                    std::slice::from_raw_parts(mapped.pData.cast::<u8>(), size),
                    w,
                    h,
                    pitch,
                )
            })();
            self.context.Unmap(target, 0);
            value.map(Some)
        }
    }

    pub fn nv12(
        &mut self,
        wait: u32,
        size: (usize, usize),
    ) -> Result<Option<zeroize::Zeroizing<Vec<u8>>>> {
        self.read(wait, true, |frame, w, h, pitch| {
            if (w, h) == size {
                return Ok(super::pixels::bgra_to_nv12(frame, w, h, pitch)?);
            }
            let (ow, oh) = size;
            let mut reduced = zeroize::Zeroizing::new(vec![0; ow * oh * 4]);
            for y in 0..oh {
                let row = &frame[(y * h / oh) * pitch..][..w * 4];
                for (x, dest) in reduced[y * ow * 4..][..ow * 4]
                    .as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                    .enumerate()
                {
                    let src = x * w / ow * 4;
                    dest.copy_from_slice(&row[src..src + 4]);
                }
            }
            Ok(super::pixels::bgra_to_nv12(&reduced, ow, oh, ow * 4)?)
        })
    }
}

pub fn streaming_size(w: usize, h: usize) -> Result<(usize, usize)> {
    scaled_size(w, h, 1280, 720)
}
pub fn scaled_size(
    w: usize,
    h: usize,
    max_width: usize,
    max_height: usize,
) -> Result<(usize, usize)> {
    super::pixels::nv12_size(w, h).ok_or("unsupported capture dimensions")?;
    let scale = (max_width as f64 / w as f64)
        .min(max_height as f64 / h as f64)
        .min(1.0);
    let size = (
        ((w as f64 * scale) as usize) & !1,
        ((h as f64 * scale) as usize) & !1,
    );
    super::pixels::nv12_size(size.0, size.1).ok_or("unsupported streaming dimensions")?;
    Ok(size)
}

pub fn benchmark(index: usize, seconds: u64) -> Result<()> {
    measure(index, seconds, false)
}
pub fn pipeline_benchmark(index: usize, seconds: u64) -> Result<()> {
    measure(index, seconds, true)
}

fn measure(index: usize, seconds: u64, encode: bool) -> Result<()> {
    if !(1..=10).contains(&seconds) {
        return Err("invalid duration".into());
    }
    super::session::require_console()?;
    let mut cap = DesktopCapture::open(index)?;
    let mut frames = 0u64;
    let mut timeouts = 0u64;
    let mut copy_time = Duration::ZERO;
    let mut encode_time = Duration::ZERO;
    let mut encoder = None;
    let mut output_frames = 0u64;
    let mut output_bytes = 0u64;
    let mut consume = |sample: &[u8]| {
        output_frames += 1;
        output_bytes += sample.len() as u64;
        Ok(())
    };
    let start = Instant::now();
    let limit = Duration::from_secs(seconds);
    while start.elapsed() < limit && (!encode || frames < 300) {
        super::session::require_console()?;
        let before = Instant::now();
        if encode {
            let rect = cap.geometry()?;
            let size = (
                (rect.right - rect.left) as usize,
                (rect.bottom - rect.top) as usize,
            );
            let Some(nv12) = cap.nv12(50, size)? else {
                timeouts += 1;
                continue;
            };
            copy_time += before.elapsed();
            let before = Instant::now();
            if encoder.is_none() {
                encoder = Some(super::h264::Encoder::new(
                    size.0 as u32,
                    size.1 as u32,
                    4_000_000,
                )?);
            }
            encoder
                .as_mut()
                .ok_or("encoder missing")?
                .push(&nv12, &mut consume)?;
            encode_time += before.elapsed();
            frames += 1;
            let next = Duration::from_secs_f64(frames as f64 / 30.0);
            if let Some(wait) = next.checked_sub(start.elapsed()) {
                std::thread::sleep(wait);
            }
        } else {
            if cap.read(50, false, |_, _, _, _| Ok(()))?.is_none() {
                timeouts += 1;
                continue;
            }
            copy_time += before.elapsed();
            frames += 1;
        }
    }
    if let Some(mut encoder) = encoder {
        encoder.finish(consume)?;
        if output_frames != frames || output_bytes == 0 {
            return Err("incomplete local encoding".into());
        }
        println!(
            "local_pipeline=true output_samples={output_frames} encoded_bytes={output_bytes} mean_encode_ms={:.3}",
            encode_time.as_secs_f64() * 1000.0 / frames as f64
        );
    }
    if frames == 0 {
        return Err("no frames acquired; use an unlocked interactive desktop".into());
    }
    let elapsed = start.elapsed().as_secs_f64();
    let copy_ms = copy_time.as_secs_f64() * 1000.0 / frames as f64;
    let metric = if encode {
        "mean_capture_convert_ms"
    } else {
        "mean_gpu_readback_ms"
    };
    println!(
        "frames={frames} timeouts={timeouts} width={} height={} elapsed_s={elapsed:.3} observed_fps={:.2} {metric}={copy_ms:.3}",
        cap.dimensions.0,
        cap.dimensions.1,
        frames as f64 / elapsed
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn software_profile_is_bounded_and_preserves_aspect() {
        assert_eq!(super::streaming_size(1920, 1080).unwrap(), (1280, 720));
        assert_eq!(super::streaming_size(1080, 1920).unwrap(), (404, 720));
        assert!(super::streaming_size(0, 0).is_err());
    }
}
