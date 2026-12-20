//! Pure pixel-format conversion for PipeWire buffers. Compiled on every OS.

/// Raw video formats offered to PipeWire.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PixelFormat {
    Rgb,
    Rgba,
    Rgbx,
    Bgrx,
    Bgra,
}

/// Convert one frame to tightly packed RGBA. Honors `stride` (row padding is
/// dropped); alpha is forced to 255 for formats without alpha.
pub fn to_rgba(
    format: PixelFormat,
    width: u32,
    height: u32,
    stride: usize,
    data: &[u8],
) -> Result<Vec<u8>, String> {
    let bpp = match format {
        PixelFormat::Rgb => 3,
        _ => 4,
    };
    let (w, h) = (width as usize, height as usize);
    if w == 0 || h == 0 {
        return Err(format!("empty frame {width}x{height}"));
    }
    let row = w
        .checked_mul(bpp)
        .ok_or_else(|| "row size overflow".to_string())?;
    if stride < row {
        return Err(format!("stride {stride} < row size {row}"));
    }
    // The last row only needs its pixel bytes, not trailing padding.
    let needed = stride
        .checked_mul(h - 1)
        .and_then(|n| n.checked_add(row))
        .ok_or_else(|| "frame size overflow".to_string())?;
    if data.len() < needed {
        return Err(format!(
            "buffer too short: {} bytes, need {needed} for {width}x{height} stride {stride}",
            data.len()
        ));
    }
    let mut out = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        let src = &data[y * stride..y * stride + row];
        for px in src.chunks_exact(bpp) {
            let rgba = match format {
                PixelFormat::Rgb => [px[0], px[1], px[2], 255],
                PixelFormat::Rgba => [px[0], px[1], px[2], px[3]],
                PixelFormat::Rgbx => [px[0], px[1], px[2], 255],
                PixelFormat::Bgrx => [px[2], px[1], px[0], 255],
                PixelFormat::Bgra => [px[2], px[1], px[0], px[3]],
            };
            out.extend_from_slice(&rgba);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgb_with_row_padding() {
        // 2x1 RGB, stride 8 = 6 pixel bytes + 2 padding bytes.
        let data = [1, 2, 3, 4, 5, 6, 0xEE, 0xEE];
        let out = to_rgba(PixelFormat::Rgb, 2, 1, 8, &data).unwrap();
        assert_eq!(out, vec![1, 2, 3, 255, 4, 5, 6, 255]);
    }

    #[test]
    fn rgb_multi_row_stride() {
        let data = [1, 2, 3, 0, 4, 5, 6, 0];
        let out = to_rgba(PixelFormat::Rgb, 1, 2, 4, &data).unwrap();
        assert_eq!(out, vec![1, 2, 3, 255, 4, 5, 6, 255]);
    }

    #[test]
    fn bgrx_swaps_and_sets_alpha() {
        let data = [10, 20, 30, 0, 40, 50, 60, 7];
        let out = to_rgba(PixelFormat::Bgrx, 2, 1, 8, &data).unwrap();
        assert_eq!(out, vec![30, 20, 10, 255, 60, 50, 40, 255]);
    }

    #[test]
    fn bgra_keeps_alpha_rgba_copies_rgbx_opaque() {
        let px = [10, 20, 30, 40];
        assert_eq!(
            to_rgba(PixelFormat::Bgra, 1, 1, 4, &px).unwrap(),
            vec![30, 20, 10, 40]
        );
        assert_eq!(
            to_rgba(PixelFormat::Rgba, 1, 1, 4, &px).unwrap(),
            vec![10, 20, 30, 40]
        );
        assert_eq!(
            to_rgba(PixelFormat::Rgbx, 1, 1, 4, &px).unwrap(),
            vec![10, 20, 30, 255]
        );
    }

    #[test]
    fn short_buffer_is_err() {
        assert!(to_rgba(PixelFormat::Rgba, 2, 2, 8, &[0; 15]).is_err());
    }

    #[test]
    fn stride_smaller_than_row_is_err() {
        assert!(to_rgba(PixelFormat::Rgba, 2, 1, 4, &[0; 8]).is_err());
    }

    #[test]
    fn last_row_needs_no_padding() {
        // Stride 8 for 1px RGBA rows, but the final row may stop after its pixels.
        let data = [1, 2, 3, 4, 0, 0, 0, 0, 5, 6, 7, 8];
        let out = to_rgba(PixelFormat::Rgba, 1, 2, 8, &data).unwrap();
        assert_eq!(out, vec![1, 2, 3, 4, 5, 6, 7, 8]);
    }
}
