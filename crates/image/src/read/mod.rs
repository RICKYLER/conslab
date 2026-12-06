//! Image files read from their specifications: BMP, GIF (with its
//! animation), JPEG (baseline and progressive, ITU-T T.81), TIFF 6.0, TGA,
//! DPX (SMPTE 268M), OpenEXR, Photoshop (the merged image) and SVG (drawn,
//! see [`read_svg`]).
//!
//! Pictures come upright (a JPEG or TIFF's orientation applied), as RGBA
//! rows from the top.

mod bmp;
mod dpx;
mod exr;
mod gif;
mod jpeg;
mod psd;
mod svg;
mod tga;
mod tiff;

pub use gif::{Gif, GifFrame, GifPlayer};
pub use psd::{psd_layer, psd_layer_blends, psd_layer_names};
pub use svg::data_uri;

/// A picture read from a file.
#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub data: PictureData,
    /// Linear light (OpenEXR, floating-point TIFF); otherwise values encoded
    /// for display (sRGB).
    pub linear: bool,
    /// Color multiplied by alpha already (OpenEXR, TIFF's associated alpha).
    pub premultiplied: bool,
}

/// RGBA samples, four per pixel.
#[derive(Clone, Debug, PartialEq)]
pub enum PictureData {
    Rgba8(Vec<u8>),
    Rgba16(Vec<u16>),
    RgbaF32(Vec<f32>),
}

impl Picture {
    fn rgba8(width: u32, height: u32, data: Vec<u8>) -> Picture {
        Picture {
            width,
            height,
            data: PictureData::Rgba8(data),
            linear: false,
            premultiplied: false,
        }
    }

    /// Turns the picture as an EXIF/TIFF orientation (1–8) says: the
    /// stored rows become upright.
    pub fn orient(self, orientation: u16) -> Picture {
        if !(2..=8).contains(&orientation) {
            return self;
        }
        let (w, h) = (self.width as usize, self.height as usize);
        // 5–8 swap width and height.
        let swap = orientation >= 5;
        let (ow, oh) = if swap { (h, w) } else { (w, h) };
        // Where the output pixel (x, y) comes from.
        let src = move |x: usize, y: usize| -> usize {
            let (sx, sy) = match orientation {
                2 => (w - 1 - x, y),
                3 => (w - 1 - x, h - 1 - y),
                4 => (x, h - 1 - y),
                5 => (y, x),
                6 => (y, h - 1 - x),
                7 => (w - 1 - y, h - 1 - x),
                _ => (w - 1 - y, x),
            };
            sy * w + sx
        };
        fn remap<T: Copy + Default>(
            d: &[T],
            ow: usize,
            oh: usize,
            src: impl Fn(usize, usize) -> usize,
        ) -> Vec<T> {
            let mut out = vec![T::default(); ow * oh * 4];
            for y in 0..oh {
                for x in 0..ow {
                    let s = src(x, y) * 4;
                    let o = (y * ow + x) * 4;
                    out[o..o + 4].copy_from_slice(&d[s..s + 4]);
                }
            }
            out
        }
        let data = match &self.data {
            PictureData::Rgba8(d) => PictureData::Rgba8(remap(d, ow, oh, src)),
            PictureData::Rgba16(d) => PictureData::Rgba16(remap(d, ow, oh, src)),
            PictureData::RgbaF32(d) => PictureData::RgbaF32(remap(d, ow, oh, src)),
        };
        Picture {
            width: ow as u32,
            height: oh as u32,
            data,
            ..self
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReadError {
    /// A variant of the format not read yet (named in the message).
    Unsupported(String),
    /// Not a file of the format, or damaged.
    Corrupt(String),
}

impl std::fmt::Display for ReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ReadError::Unsupported(s) => write!(f, "unsupported: {s}"),
            ReadError::Corrupt(s) => write!(f, "damaged file: {s}"),
        }
    }
}

impl std::error::Error for ReadError {}

pub type Result<T> = std::result::Result<T, ReadError>;

fn corrupt<T>(what: &str) -> Result<T> {
    Err(ReadError::Corrupt(what.to_string()))
}

fn unsupported<T>(what: impl Into<String>) -> Result<T> {
    Err(ReadError::Unsupported(what.into()))
}

/// The most pixels a picture may have: 2^29, so that a 32768 × 16384
/// panorama still opens.
const MAX_PIXELS: usize = 1 << 29;

/// The pixels of a `width` × `height` picture, refused past [`MAX_PIXELS`].
/// Every reader sizes its buffers from the file's header, before any of
/// its data is looked at: unchecked, a file of a few bytes that claims
/// 65535 × 65535 pixels asks for tens of gigabytes and takes the program
/// down. Readers call this before their first allocation (for a tile's or
/// a layer's pixels too) and work every other size out from its answer
/// with [`checked_size`].
fn pixel_count(width: usize, height: usize) -> Result<usize> {
    match width.checked_mul(height) {
        Some(n) if n <= MAX_PIXELS => Ok(n),
        _ => unsupported(format!("a picture of {width} × {height} pixels")),
    }
}

/// `count` × `each`, for a size worked out from a file's header (samples,
/// bytes): refused when it is more than a size can be.
fn checked_size(count: usize, each: usize) -> Result<usize> {
    count
        .checked_mul(each)
        .ok_or_else(|| ReadError::Corrupt("a size too large".into()))
}

/// Image formats told apart by their first bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Bmp,
    Gif,
    Jpeg,
    Tiff,
    Dpx,
    Exr,
    Psd,
    /// An SVG document (text: told apart by its first element). Its
    /// gzipped form (`.svgz`) has no signature of its own: the caller goes
    /// by the file's extension.
    Svg,
}

/// The format of a file starting with `head` (TGA has no signature: see
/// [`read_tga`]).
pub fn sniff(head: &[u8]) -> Option<Format> {
    if head.starts_with(b"BM") && head.len() >= 18 {
        let dib = u32::from_le_bytes(head[14..18].try_into().ok()?);
        return matches!(dib, 12 | 16 | 40 | 52 | 56 | 64 | 108 | 124).then_some(Format::Bmp);
    }
    if head.starts_with(b"GIF87a") || head.starts_with(b"GIF89a") {
        return Some(Format::Gif);
    }
    if head.starts_with(&[0xff, 0xd8, 0xff]) {
        return Some(Format::Jpeg);
    }
    if head.starts_with(b"II*\0") || head.starts_with(b"MM\0*") {
        return Some(Format::Tiff);
    }
    if head.starts_with(b"SDPX") || head.starts_with(b"XPDS") {
        return Some(Format::Dpx);
    }
    if head.starts_with(&[0x76, 0x2f, 0x31, 0x01]) {
        return Some(Format::Exr);
    }
    if head.starts_with(b"8BPS") {
        return Some(Format::Psd);
    }
    if svg::is_svg(head) {
        return Some(Format::Svg);
    }
    None
}

/// The size a picture shows at (its orientation applied), from the start of
/// its file (the first 256 KB are enough for most files); `None` when the
/// header is not there.
pub fn dimensions(head: &[u8]) -> Option<(u32, u32)> {
    let be16 = |at: usize| Some(u16::from_be_bytes(head.get(at..at + 2)?.try_into().ok()?) as u32);
    let le16 = |at: usize| Some(u16::from_le_bytes(head.get(at..at + 2)?.try_into().ok()?) as u32);
    let le32 = |at: usize| Some(u32::from_le_bytes(head.get(at..at + 4)?.try_into().ok()?));
    let be32 = |at: usize| Some(u32::from_be_bytes(head.get(at..at + 4)?.try_into().ok()?));
    match sniff(head)? {
        Format::Bmp => {
            if le32(14)? == 12 {
                Some((le16(18)?, le16(20)?))
            } else {
                Some((le32(18)?, (le32(22)? as i32).unsigned_abs()))
            }
        }
        Format::Gif => Some((le16(6)?, le16(8)?)),
        Format::Jpeg => {
            let mut pos = 2usize;
            let mut orientation = 1u16;
            loop {
                while *head.get(pos)? != 0xff {
                    pos += 1;
                }
                while *head.get(pos)? == 0xff {
                    pos += 1;
                }
                let marker = *head.get(pos)?;
                pos += 1;
                if (0xd0..=0xd7).contains(&marker) || marker == 0x01 {
                    continue;
                }
                let len = be16(pos)? as usize;
                let seg = head.get(pos + 2..pos + len)?;
                match marker {
                    0xe1 if seg.starts_with(b"Exif\0\0") => {
                        orientation = tiff_orientation(&seg[6..]).unwrap_or(1);
                    }
                    0xc0..=0xcf if !matches!(marker, 0xc4 | 0xc8 | 0xcc) => {
                        // A frame header cut short has no size to give.
                        let size = seg.get(1..5)?;
                        let h = u16::from_be_bytes([size[0], size[1]]) as u32;
                        let w = u16::from_be_bytes([size[2], size[3]]) as u32;
                        return Some(if orientation >= 5 { (h, w) } else { (w, h) });
                    }
                    0xda | 0xd9 => return None,
                    _ => {}
                }
                pos += len;
            }
        }
        Format::Tiff => {
            let le = head.starts_with(b"II");
            let u16_at = |at: usize| -> Option<u32> {
                let b: [u8; 2] = head.get(at..at + 2)?.try_into().ok()?;
                Some(if le {
                    u16::from_le_bytes(b)
                } else {
                    u16::from_be_bytes(b)
                } as u32)
            };
            let u32_at = |at: usize| -> Option<u32> {
                let b: [u8; 4] = head.get(at..at + 4)?.try_into().ok()?;
                Some(if le {
                    u32::from_le_bytes(b)
                } else {
                    u32::from_be_bytes(b)
                })
            };
            let ifd = u32_at(4)? as usize;
            let (mut w, mut h, mut o) = (0, 0, 1);
            for i in 0..u16_at(ifd)? as usize {
                let e = ifd + 2 + i * 12;
                let short = u16_at(e + 2)? == 3;
                let v = if short {
                    u16_at(e + 8)?
                } else {
                    u32_at(e + 8)?
                };
                match u16_at(e)? {
                    256 => w = v,
                    257 => h = v,
                    274 => o = v,
                    _ => {}
                }
            }
            (w > 0 && h > 0).then_some(if o >= 5 { (h, w) } else { (w, h) })
        }
        Format::Dpx => {
            let get = |at: usize| {
                if head.starts_with(b"SDPX") {
                    be32(at)
                } else {
                    le32(at)
                }
            };
            Some((get(772)?, get(776)?))
        }
        Format::Psd => Some((be32(18)?, be32(14)?)),
        // OpenEXR's windows are attributes: the whole header is read.
        Format::Exr => exr::dimensions(head),
        Format::Svg => svg::dimensions(head),
    }
}

/// Reads a picture of one of the [`Format`]s (a GIF's first frame).
pub fn read(data: &[u8]) -> Result<Picture> {
    match sniff(data) {
        Some(Format::Bmp) => bmp::read(data),
        Some(Format::Gif) => {
            let gif = Gif::parse(data)?;
            let mut player = GifPlayer::new(&gif);
            let rgba = player.frame(&gif, 0).to_vec();
            Ok(Picture::rgba8(gif.width, gif.height, rgba))
        }
        Some(Format::Jpeg) => jpeg::read(data),
        Some(Format::Tiff) => tiff::read(data),
        Some(Format::Dpx) => dpx::read(data),
        Some(Format::Exr) => exr::read(data),
        Some(Format::Psd) => psd::read(data),
        Some(Format::Svg) => read_svg(data, &|href| read(&data_uri(href)?).ok()),
        None if data.starts_with(&[0x1f, 0x8b]) => {
            read_svg(data, &|href| read(&data_uri(href)?).ok())
        }
        None => corrupt("not an image file ConsLab reads"),
    }
}

/// Reads an SVG document — gzipped too (`.svgz`) —, drawn at the size
/// [`dimensions`] gives; `images` reads the pictures it holds by their
/// `href` (a [`data_uri`]'s bytes, a file beside it…: the caller knows
/// how).
pub fn read_svg(data: &[u8], images: &dyn Fn(&str) -> Option<Picture>) -> Result<Picture> {
    svg::read(data, images)
}

/// The size an SVG document of intrinsic size `w` × `h` is drawn at: as
/// big as fits 3840 pixels on its longer side and 8.3 million in all.
pub fn svg_drawn_size(w: f64, h: f64) -> (u32, u32) {
    svg::drawn_size(w, h)
}

/// Reads a Truevision TGA (it has no signature: the caller goes by the
/// file's extension).
pub fn read_tga(data: &[u8]) -> Result<Picture> {
    tga::read(data)
}

/// A TGA's size, from its header.
pub fn tga_dimensions(head: &[u8]) -> Option<(u32, u32)> {
    tga::dimensions(head)
}

/// The orientation (1–8) in a TIFF structure (an EXIF block's): tag 274 of
/// the first directory.
fn tiff_orientation(t: &[u8]) -> Option<u16> {
    let le = match t.get(..4)? {
        b"II*\0" => true,
        b"MM\0*" => false,
        _ => return None,
    };
    let u16_at = |at: usize| -> Option<u16> {
        let b: [u8; 2] = t.get(at..at + 2)?.try_into().ok()?;
        Some(if le {
            u16::from_le_bytes(b)
        } else {
            u16::from_be_bytes(b)
        })
    };
    let u32_at = |at: usize| -> Option<u32> {
        let b: [u8; 4] = t.get(at..at + 4)?.try_into().ok()?;
        Some(if le {
            u32::from_le_bytes(b)
        } else {
            u32::from_be_bytes(b)
        })
    };
    let ifd = u32_at(4)? as usize;
    let count = u16_at(ifd)? as usize;
    (0..count).find_map(|i| {
        let e = ifd + 2 + i * 12;
        (u16_at(e)? == 274).then(|| u16_at(e + 8)).flatten()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_jpeg_frame_header_cut_short_has_no_dimensions() {
        // A frame header of no bytes after its length.
        assert_eq!(dimensions(&[0xff, 0xd8, 0xff, 0xc0, 0x00, 0x02]), None);
        assert_eq!(
            dimensions(&[0xff, 0xd8, 0xff, 0xc0, 0x00, 0x07, 8, 0, 3, 0, 5]),
            Some((5, 3))
        );
    }

    #[test]
    fn the_pixel_budget_takes_a_panorama_and_no_more() {
        assert_eq!(pixel_count(32_768, 16_384), Ok(MAX_PIXELS));
        assert!(pixel_count(32_768, 16_385).is_err());
        assert!(pixel_count(65_535, 65_535).is_err());
        assert!(pixel_count(usize::MAX, 2).is_err());
        assert_eq!(checked_size(MAX_PIXELS, 4), Ok(1 << 31));
        assert!(checked_size(usize::MAX, 2).is_err());
    }
}
