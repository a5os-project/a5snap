//! Join vertically overlapping samples from a fixed, user-selected rectangle.
use super::*;
use std::io::BufRead;

// Look for the smallest downward movement matching the new frame. Sampling
// across both axes tolerates a blinking caret or a narrow moving scrollbar.
fn movement(old: &[u8], new: &[u8], stride: usize, height: usize) -> Option<usize> {
    (0..=height * 3 / 4).find(|&delta| {
        let overlap = height - delta;
        let mut different = 0;
        let mut count = 0;
        for y in (0..overlap).step_by((overlap / 96).max(1)) {
            for x in (0..stride / 4).step_by((stride / 384).max(1)) {
                let pos = y * stride + x * 4;
                let prev = pos + delta * stride;
                different += usize::from(old[prev..prev + 4] != new[pos..pos + 4]);
                count += 1;
            }
            if different > 180 {
                return false;
            }
        }
        different * 100 <= count
    })
}

pub fn stitch(mut input: impl BufRead) -> Result<ImageSurface> {
    let first = read_frame(&mut input)?;
    let (width, height) = (first.width(), first.height());
    let (format, stride) = (first.format(), first.stride() as usize);
    if height > 32000 || height as usize * stride > 192 * 1024 * 1024 {
        bail!("The selected region exceeds the scrolling capture limit");
    }
    let mut pixels = first.take_data()?.to_vec();
    while !input.fill_buf()?.is_empty() {
        let next = read_frame(&mut input)?;
        if next.width() != width || next.height() != height || next.stride() as usize != stride {
            bail!("The display changed during capture");
        }
        let start = pixels.len() - height as usize * stride;
        next.with_data(|bytes| {
            if let Some(delta) = movement(&pixels[start..], bytes, stride, height as usize) {
                let end = pixels.len() + delta * stride;
                // Keep the result within Cairo's dimension and memory limits.
                if end <= 192 * 1024 * 1024 && end / stride <= 32000 {
                    pixels.extend_from_slice(&bytes[bytes.len() - delta * stride..]);
                }
            }
        })?;
    }
    let rows = (pixels.len() / stride) as i32;
    Ok(ImageSurface::create_for_data(
        pixels,
        format,
        width,
        rows,
        stride as i32,
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn joins_scrolled_pixels_once_and_skips_duplicate_frames() {
        let mut frames = Vec::new();
        for top in [0, 0, 9, 21] {
            let frame = ImageSurface::create(Format::Rgb24, 48, 40).unwrap();
            let cr = Paint::new(&frame).unwrap();
            for y in 0..40 {
                cr.set_source_rgb((top + y) as f64 / 100., 0., 0.);
                cr.rectangle(0., y as f64, 48., 1.);
                cr.fill().unwrap();
            }
            frame.write_to_png(&mut frames).unwrap();
        }
        let image = stitch(frames.as_slice()).unwrap();
        assert_eq!((image.width(), image.height()), (48, 61));
    }
}
