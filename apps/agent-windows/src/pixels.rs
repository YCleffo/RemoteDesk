//! CPU reference conversion for SDR BGRA8 to limited-range BT.709 NV12.
use zeroize::Zeroizing;

pub fn nv12_size(width: usize, height: usize) -> Option<usize> {
    if width == 0
        || height == 0
        || width > 4096
        || height > 2160
        || !width.is_multiple_of(2)
        || !height.is_multiple_of(2)
    {
        return None;
    }
    let pixels = width.checked_mul(height)?;
    pixels.checked_add(pixels / 2)
}

pub fn bgra_to_nv12(
    src: &[u8],
    width: usize,
    height: usize,
    pitch: usize,
) -> Result<Zeroizing<Vec<u8>>, &'static str> {
    let size = nv12_size(width, height).ok_or("unsupported frame dimensions")?;
    let row = width.checked_mul(4).ok_or("row overflow")?;
    if pitch < row
        || pitch
            .checked_mul(height - 1)
            .and_then(|v| v.checked_add(row))
            .is_none_or(|needed| needed > src.len())
    {
        return Err("invalid BGRA stride or buffer");
    }
    let mut dst = Zeroizing::new(vec![0; size]);
    let plane = width * height;
    // Integer BT.709 limited-range coefficients, rounded before clamping.
    let rgb = |x: usize, y: usize| {
        let i = y * pitch + x * 4;
        (
            i32::from(src[i + 2]),
            i32::from(src[i + 1]),
            i32::from(src[i]),
        )
    };
    for y in 0..height {
        for x in 0..width {
            let (r, g, b) = rgb(x, y);
            dst[y * width + x] =
                (((47 * r + 157 * g + 16 * b + 128) >> 8) + 16).clamp(16, 235) as u8;
        }
    }
    for y in (0..height).step_by(2) {
        for x in (0..width).step_by(2) {
            let mut r = 0;
            let mut g = 0;
            let mut b = 0;
            for dy in 0..2 {
                for dx in 0..2 {
                    let (rr, gg, bb) = rgb(x + dx, y + dy);
                    r += rr;
                    g += gg;
                    b += bb;
                }
            }
            r = (r + 2) / 4;
            g = (g + 2) / 4;
            b = (b + 2) / 4;
            let i = plane + (y / 2) * width + x;
            dst[i] = (((-26 * r - 86 * g + 112 * b + 128) >> 8) + 128).clamp(16, 240) as u8;
            dst[i + 1] = (((112 * r - 102 * g - 10 * b + 128) >> 8) + 128).clamp(16, 240) as u8;
        }
    }
    Ok(dst)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn padded_bgra_and_neutral_chroma() {
        let mut data = vec![0; 24];
        data[12..20].fill(255);
        let result = bgra_to_nv12(&data, 2, 2, 12).unwrap();
        assert_eq!(result.as_slice(), &[16, 16, 235, 235, 128, 128]);
    }
    #[test]
    fn solid_colors_use_limited_range() {
        let white = [255u8; 16];
        assert_eq!(
            bgra_to_nv12(&white, 2, 2, 8).unwrap().as_slice(),
            &[235, 235, 235, 235, 128, 128]
        );
        let red = [0, 0, 255, 255].repeat(4);
        assert_eq!(
            bgra_to_nv12(&red, 2, 2, 8).unwrap().as_slice(),
            &[63, 63, 63, 63, 102, 240]
        );
    }
    #[test]
    fn rejects_invalid_layout() {
        assert!(bgra_to_nv12(&[0; 16], 3, 2, 12).is_err());
        assert!(bgra_to_nv12(&[0; 16], 2, 2, 7).is_err());
        assert!(bgra_to_nv12(&[0; 15], 2, 2, 8).is_err());
        assert!(nv12_size(8192, 2160).is_none());
    }
}
