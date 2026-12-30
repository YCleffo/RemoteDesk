//! Conversion between bounded single-frame PNG and the common uncompressed
//! Windows clipboard DIB formats. No image content is written to disk.
use super::Result;
use std::io::Cursor;

pub const LIMIT: usize = 4 * 1024 * 1024;
const PIXELS: usize = 4_194_304;

fn dimensions(w: usize, h: usize) -> Result<usize> {
    if w == 0 || h == 0 || w > 8192 || h > 8192 || w * h > PIXELS {
        return Err("clipboard_limit");
    }
    Ok(w * h)
}

pub fn to_dib(bytes: &[u8]) -> Result<Vec<u8>> {
    if bytes.len() > LIMIT {
        return Err("clipboard_limit");
    }
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_limits(png::Limits {
        bytes: 32 * 1024 * 1024,
    });
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(|_| "unsupported")?;
    let info = reader.info();
    if info.animation_control.is_some() {
        return Err("unsupported");
    }
    let (w, h) = (info.width as usize, info.height as usize);
    let count = dimensions(w, h)?;
    let mut frame = vec![
        0;
        reader
            .output_buffer_size()
            .filter(|n| *n <= PIXELS * 4)
            .ok_or("clipboard_limit")?
    ];
    let out = reader.next_frame(&mut frame).map_err(|_| "unsupported")?;
    if out.bit_depth != png::BitDepth::Eight {
        return Err("unsupported");
    }
    let channels = out.color_type.samples();
    if out.buffer_size() != count * channels {
        return Err("unsupported");
    }
    let mut dib = vec![0u8; 40 + count * 4];
    dib[..4].copy_from_slice(&40u32.to_le_bytes());
    dib[4..8].copy_from_slice(&(w as u32).to_le_bytes());
    dib[8..12].copy_from_slice(&(h as u32).to_le_bytes());
    dib[12] = 1;
    dib[14] = 32;
    dib[20..24].copy_from_slice(&((count * 4) as u32).to_le_bytes());
    for (i, pixel) in frame[..out.buffer_size()]
        .chunks_exact(channels)
        .enumerate()
    {
        let (r, g, b, a) = match *pixel {
            [l] => (l, l, l, 255),
            [l, a] => (l, l, l, a),
            [r, g, b] => (r, g, b, 255),
            [r, g, b, a] => (r, g, b, a),
            _ => return Err("unsupported"),
        };
        let at = 40 + ((h - 1 - i / w) * w + i % w) * 4;
        dib[at..at + 4].copy_from_slice(&[b, g, r, a]);
    }
    Ok(dib)
}

pub fn from_dib(dib: &[u8]) -> Result<Vec<u8>> {
    if dib.len() < 40 {
        return Err("unsupported");
    }
    let word = |i| i32::from_le_bytes(dib[i..i + 4].try_into().unwrap());
    let header = word(0) as usize;
    let width = word(4);
    let height = word(8);
    let depth = u16::from_le_bytes([dib[14], dib[15]]);
    if !matches!(header, 40 | 108 | 124)
        || width <= 0
        || !matches!(depth, 24 | 32)
        || dib[12..14] != [1, 0]
        || word(32) != 0
        || !matches!(word(16), 0 | 3)
    {
        return Err("unsupported");
    }
    let w = width as usize;
    let h = height.unsigned_abs() as usize;
    let pixels = dimensions(w, h)?;
    let channels = usize::from(depth / 8);
    let stride = (w * channels).next_multiple_of(4);
    let mut start = header;
    if word(16) == 3 {
        if depth != 32
            || dib.len() < 52
            || (word(40), word(44), word(48)) != (0x00ff0000, 0x0000ff00, 0x000000ff)
        {
            return Err("unsupported");
        }
        if header == 40 {
            start += 12
        }
    }
    if start + stride * h > dib.len() {
        return Err("unsupported");
    }
    let mut rgb = Vec::with_capacity(pixels * 3);
    for y in 0..h {
        let first = start + if height < 0 { y } else { h - 1 - y } * stride;
        for pixel in dib[first..first + w * channels].chunks_exact(channels) {
            rgb.extend_from_slice(&[pixel[2], pixel[1], pixel[0]]);
        }
    }
    let mut png = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut png, w as u32, h as u32);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().map_err(|_| "unsupported")?;
        writer.write_image_data(&rgb).map_err(|_| "unsupported")?;
    }
    if png.len() > LIMIT {
        return Err("clipboard_limit");
    }
    Ok(png)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dib_round_trip_checks_padding_orientation_and_size_before_allocation() {
        let mut dib = vec![0; 48];
        dib[0] = 40;
        dib[4] = 1;
        dib[8] = 2;
        dib[12] = 1;
        dib[14] = 24;
        dib[40..].copy_from_slice(&[1, 2, 3, 0, 4, 5, 6, 0]);
        let encoded = from_dib(&dib).unwrap();
        assert_eq!(
            &to_dib(&encoded).unwrap()[40..],
            &[1, 2, 3, 255, 4, 5, 6, 255]
        );
        dib[8..12].copy_from_slice(&(-2i32).to_le_bytes());
        assert_eq!(
            &to_dib(&from_dib(&dib).unwrap()).unwrap()[40..],
            &[4, 5, 6, 255, 1, 2, 3, 255]
        );
        assert!(from_dib(&dib[..47]).is_err());
        dib[4..8].copy_from_slice(&i32::MAX.to_le_bytes());
        assert!(from_dib(&dib).is_err());
        assert!(to_dib(b"invalid").is_err());
    }
}
