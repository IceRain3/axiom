//! Video clips for the Video Player: Motion-JPEG (or uncompressed 24-bit)
//! `.avi` files, read frame by frame from disk, and animated `.gif` files,
//! decoded whole when opened. Other codecs (H.264, VP8/9, AV1…) need a
//! conversion first, e.g. `ffmpeg -i in.mp4 -c:v mjpeg -q:v 3 -an out.avi`.
use crate::Texture;
use axiom_core::{Error, Result};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// Largest frame side and frame count read.
pub const MAX_VIDEO_SIDE: u32 = 4096;
pub const MAX_VIDEO_FRAMES: usize = 1_000_000;
/// Largest decoded GIF (all frames together), bytes.
const MAX_GIF_BYTES: usize = 512 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VideoInfo {
    pub width: u32,
    pub height: u32,
    pub frame_count: usize,
    /// Seconds.
    pub duration: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Codec {
    Mjpeg,
    /// Uncompressed 24-bit BGR rows, bottom-up unless `top_down`.
    Bgr {
        top_down: bool,
    },
}

enum Source {
    Avi {
        path: PathBuf,
        frames: Vec<(u64, u32)>,
        codec: Codec,
        frame_time: f32,
    },
    Gif {
        frames: Vec<Texture>,
        /// Start time of each frame.
        times: Vec<f32>,
    },
}

pub struct VideoClip {
    info: VideoInfo,
    source: Source,
}

fn bad(message: impl Into<String>) -> Error {
    Error(message.into())
}

fn u32_at(bytes: &[u8], offset: usize) -> Result<u32> {
    bytes
        .get(offset..offset + 4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .ok_or_else(|| bad("truncated AVI header"))
}

fn i32_at(bytes: &[u8], offset: usize) -> Result<i32> {
    u32_at(bytes, offset).map(|value| value as i32)
}

impl VideoClip {
    /// Open a clip: an `.avi` (Motion JPEG or uncompressed 24-bit video)
    /// or an animated `.gif`.
    pub fn open(path: &Path) -> Result<Self> {
        let lower = path.to_string_lossy().to_ascii_lowercase();
        if lower.ends_with(".gif") {
            let bytes = std::fs::read(path).map_err(|e| bad(format!("{}: {e}", path.display())))?;
            Self::from_gif(&bytes)
        } else if lower.ends_with(".avi") {
            Self::open_avi(path)
        } else {
            Err(bad(
                "the Video Player reads .avi (Motion JPEG) and .gif files",
            ))
        }
    }

    pub fn info(&self) -> VideoInfo {
        self.info
    }

    /// The frame shown at `time` seconds (clamped to the clip).
    pub fn frame_at(&self, time: f32) -> usize {
        let last = self.info.frame_count.saturating_sub(1);
        match &self.source {
            Source::Avi { frame_time, .. } => {
                ((time.max(0.0) / frame_time.max(1e-6)) as usize).min(last)
            }
            Source::Gif { times, .. } => times
                .partition_point(|start| *start <= time)
                .saturating_sub(1)
                .min(last),
        }
    }

    /// Decode one frame as RGBA.
    pub fn decode(&self, index: usize) -> Result<Texture> {
        match &self.source {
            Source::Gif { frames, .. } => frames
                .get(index)
                .cloned()
                .ok_or_else(|| bad("frame out of range")),
            Source::Avi {
                path,
                frames,
                codec,
                ..
            } => {
                let &(offset, length) =
                    frames.get(index).ok_or_else(|| bad("frame out of range"))?;
                let mut file = std::fs::File::open(path).map_err(|e| bad(e.to_string()))?;
                file.seek(SeekFrom::Start(offset))
                    .map_err(|e| bad(e.to_string()))?;
                let mut bytes = vec![0; length as usize];
                file.read_exact(&mut bytes)
                    .map_err(|e| bad(e.to_string()))?;
                match codec {
                    Codec::Mjpeg => decode_mjpeg(&bytes),
                    Codec::Bgr { top_down } => {
                        decode_bgr(&bytes, self.info.width, self.info.height, *top_down)
                    }
                }
            }
        }
    }

    fn from_gif(bytes: &[u8]) -> Result<Self> {
        use image::AnimationDecoder;
        let decoder = image::codecs::gif::GifDecoder::new(std::io::Cursor::new(bytes))
            .map_err(|e| bad(e.to_string()))?;
        let mut frames = Vec::new();
        let mut times = Vec::new();
        let mut time = 0.0f32;
        let mut total = 0usize;
        for frame in decoder.into_frames() {
            let frame = frame.map_err(|e| bad(e.to_string()))?;
            let (numerator, denominator) = frame.delay().numer_denom_ms();
            // Browsers show 0–10 ms frames at 100 ms.
            let mut delay = numerator as f32 / denominator.max(1) as f32 / 1000.0;
            if delay <= 0.011 {
                delay = 0.1;
            }
            let buffer = frame.into_buffer();
            let (width, height) = buffer.dimensions();
            if width > MAX_VIDEO_SIDE || height > MAX_VIDEO_SIDE {
                return Err(bad("GIF frames exceed 4096 pixels"));
            }
            total += buffer.len();
            if total > MAX_GIF_BYTES || frames.len() >= MAX_VIDEO_FRAMES {
                return Err(bad("the GIF is too large to play"));
            }
            times.push(time);
            time += delay;
            frames.push(Texture {
                width,
                height,
                rgba: buffer.into_raw(),
            });
        }
        let first = frames.first().ok_or_else(|| bad("the GIF has no frames"))?;
        Ok(Self {
            info: VideoInfo {
                width: first.width,
                height: first.height,
                frame_count: frames.len(),
                duration: time,
            },
            source: Source::Gif { frames, times },
        })
    }

    fn open_avi(path: &Path) -> Result<Self> {
        let mut file =
            std::fs::File::open(path).map_err(|e| bad(format!("{}: {e}", path.display())))?;
        let size = file.metadata().map_err(|e| bad(e.to_string()))?.len();
        let mut header = [0u8; 12];
        file.read_exact(&mut header)
            .map_err(|_| bad("not an AVI file"))?;
        if &header[0..4] != b"RIFF" || &header[8..12] != b"AVI " {
            return Err(bad("not an AVI file"));
        }
        let mut width = 0;
        let mut height = 0;
        let mut frame_time = 0.0f32;
        let mut codec = None;
        let mut frames = Vec::new();
        // Walk the top-level chunks; descend into LIST hdrl / strl / movi.
        let mut stack: Vec<(u64, u64)> = vec![(12, size.min(u32::MAX as u64 + 8))];
        let mut video_stream = None::<u32>;
        let mut stream_index = 0u32;
        while let Some((mut position, end)) = stack.pop() {
            while position + 8 <= end {
                file.seek(SeekFrom::Start(position))
                    .map_err(|e| bad(e.to_string()))?;
                let mut chunk = [0u8; 8];
                if file.read_exact(&mut chunk).is_err() {
                    break;
                }
                let id = [chunk[0], chunk[1], chunk[2], chunk[3]];
                let length = u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]) as u64;
                let body = position + 8;
                let next = body + length + (length & 1);
                if &id == b"LIST" {
                    let mut kind = [0u8; 4];
                    file.read_exact(&mut kind)
                        .map_err(|_| bad("truncated AVI list"))?;
                    if matches!(&kind, b"hdrl" | b"strl" | b"movi" | b"rec ") {
                        // Resume after this list once its contents are read.
                        stack.push((next, end));
                        stack.push((body + 4, (body + length).min(end)));
                        break;
                    }
                } else if length <= 4096 && matches!(&id, b"avih" | b"strh" | b"strf") {
                    let mut data = vec![0u8; length as usize];
                    file.read_exact(&mut data)
                        .map_err(|_| bad("truncated AVI header"))?;
                    match &id {
                        b"avih" => {
                            frame_time = u32_at(&data, 0)? as f32 / 1_000_000.0;
                            width = u32_at(&data, 32)?;
                            height = u32_at(&data, 36)?;
                        }
                        b"strh" => {
                            if &data[0..4] == b"vids" && video_stream.is_none() {
                                video_stream = Some(stream_index);
                                let scale = u32_at(&data, 20)?;
                                let rate = u32_at(&data, 24)?;
                                if scale > 0 && rate > 0 {
                                    frame_time = scale as f32 / rate as f32;
                                }
                            }
                            stream_index += 1;
                        }
                        _ => {
                            // BITMAPINFOHEADER of the video stream.
                            if Some(stream_index.saturating_sub(1)) == video_stream
                                && codec.is_none()
                            {
                                let w = i32_at(&data, 4)?;
                                let h = i32_at(&data, 8)?;
                                let bits = u16::from_le_bytes([data[14], data[15]]);
                                let compression = &data[16..20];
                                width = w.unsigned_abs();
                                height = h.unsigned_abs();
                                codec = Some(match compression {
                                    b"MJPG" | b"mjpg" | b"AVRn" | b"dmb1" => Codec::Mjpeg,
                                    [0, 0, 0, 0] if bits == 24 => Codec::Bgr { top_down: h < 0 },
                                    other => {
                                        return Err(bad(format!(
                                            "AVI video codec {} is not supported: convert to Motion JPEG (ffmpeg -c:v mjpeg)",
                                            String::from_utf8_lossy(other)
                                        )))
                                    }
                                });
                            }
                        }
                    }
                } else if let Some(stream) = video_stream {
                    // Video frames: "00dc" / "00db" for stream 0.
                    let tag = format!("{stream:02}");
                    if id[0..2] == *tag.as_bytes()
                        && matches!(&id[2..4], b"dc" | b"db")
                        && length > 0
                    {
                        if frames.len() >= MAX_VIDEO_FRAMES {
                            return Err(bad("the video has too many frames"));
                        }
                        frames.push((body, length as u32));
                    }
                }
                position = next;
            }
        }
        let codec = codec.ok_or_else(|| bad("the AVI has no video stream"))?;
        if width == 0 || height == 0 || width > MAX_VIDEO_SIDE || height > MAX_VIDEO_SIDE {
            return Err(bad("unsupported video size"));
        }
        if frames.is_empty() {
            return Err(bad("the AVI has no frames"));
        }
        if !(frame_time > 0.0 && frame_time.is_finite()) {
            frame_time = 1.0 / 30.0;
        }
        Ok(Self {
            info: VideoInfo {
                width,
                height,
                frame_count: frames.len(),
                duration: frames.len() as f32 * frame_time,
            },
            source: Source::Avi {
                path: path.to_path_buf(),
                frames,
                codec,
                frame_time,
            },
        })
    }
}

/// The standard Huffman tables (JPEG Annex K) that Motion-JPEG frames
/// may leave out.
const STANDARD_DHT: &[u8] = &[
    0xFF, 0xC4, 0x01, 0xA2, 0x00, 0x00, 0x01, 0x05, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0A,
    0x0B, 0x01, 0x00, 0x03, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0A, 0x0B, 0x10, 0x00,
    0x02, 0x01, 0x03, 0x03, 0x02, 0x04, 0x03, 0x05, 0x05, 0x04, 0x04, 0x00, 0x00, 0x01, 0x7D, 0x01,
    0x02, 0x03, 0x00, 0x04, 0x11, 0x05, 0x12, 0x21, 0x31, 0x41, 0x06, 0x13, 0x51, 0x61, 0x07, 0x22,
    0x71, 0x14, 0x32, 0x81, 0x91, 0xA1, 0x08, 0x23, 0x42, 0xB1, 0xC1, 0x15, 0x52, 0xD1, 0xF0, 0x24,
    0x33, 0x62, 0x72, 0x82, 0x09, 0x0A, 0x16, 0x17, 0x18, 0x19, 0x1A, 0x25, 0x26, 0x27, 0x28, 0x29,
    0x2A, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3A, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49, 0x4A,
    0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5A, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69, 0x6A,
    0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7A, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89, 0x8A,
    0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9A, 0xA2, 0xA3, 0xA4, 0xA5, 0xA6, 0xA7, 0xA8,
    0xA9, 0xAA, 0xB2, 0xB3, 0xB4, 0xB5, 0xB6, 0xB7, 0xB8, 0xB9, 0xBA, 0xC2, 0xC3, 0xC4, 0xC5, 0xC6,
    0xC7, 0xC8, 0xC9, 0xCA, 0xD2, 0xD3, 0xD4, 0xD5, 0xD6, 0xD7, 0xD8, 0xD9, 0xDA, 0xE1, 0xE2, 0xE3,
    0xE4, 0xE5, 0xE6, 0xE7, 0xE8, 0xE9, 0xEA, 0xF1, 0xF2, 0xF3, 0xF4, 0xF5, 0xF6, 0xF7, 0xF8, 0xF9,
    0xFA, 0x11, 0x00, 0x02, 0x01, 0x02, 0x04, 0x04, 0x03, 0x04, 0x07, 0x05, 0x04, 0x04, 0x00, 0x01,
    0x02, 0x77, 0x00, 0x01, 0x02, 0x03, 0x11, 0x04, 0x05, 0x21, 0x31, 0x06, 0x12, 0x41, 0x51, 0x07,
    0x61, 0x71, 0x13, 0x22, 0x32, 0x81, 0x08, 0x14, 0x42, 0x91, 0xA1, 0xB1, 0xC1, 0x09, 0x23, 0x33,
    0x52, 0xF0, 0x15, 0x62, 0x72, 0xD1, 0x0A, 0x16, 0x24, 0x34, 0xE1, 0x25, 0xF1, 0x17, 0x18, 0x19,
    0x1A, 0x26, 0x27, 0x28, 0x29, 0x2A, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3A, 0x43, 0x44, 0x45, 0x46,
    0x47, 0x48, 0x49, 0x4A, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5A, 0x63, 0x64, 0x65, 0x66,
    0x67, 0x68, 0x69, 0x6A, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7A, 0x82, 0x83, 0x84, 0x85,
    0x86, 0x87, 0x88, 0x89, 0x8A, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9A, 0xA2, 0xA3,
    0xA4, 0xA5, 0xA6, 0xA7, 0xA8, 0xA9, 0xAA, 0xB2, 0xB3, 0xB4, 0xB5, 0xB6, 0xB7, 0xB8, 0xB9, 0xBA,
    0xC2, 0xC3, 0xC4, 0xC5, 0xC6, 0xC7, 0xC8, 0xC9, 0xCA, 0xD2, 0xD3, 0xD4, 0xD5, 0xD6, 0xD7, 0xD8,
    0xD9, 0xDA, 0xE2, 0xE3, 0xE4, 0xE5, 0xE6, 0xE7, 0xE8, 0xE9, 0xEA, 0xF2, 0xF3, 0xF4, 0xF5, 0xF6,
    0xF7, 0xF8, 0xF9, 0xFA,
];

/// Decode a Motion-JPEG frame, adding the standard Huffman tables when
/// the frame has none.
pub fn decode_mjpeg(bytes: &[u8]) -> Result<Texture> {
    let has_tables = bytes.windows(2).any(|pair| pair == [0xFF, 0xC4]);
    let bytes = if has_tables {
        std::borrow::Cow::Borrowed(bytes)
    } else {
        // Insert before the start of scan.
        let scan = bytes
            .windows(2)
            .position(|pair| pair == [0xFF, 0xDA])
            .ok_or_else(|| bad("broken Motion-JPEG frame"))?;
        let mut fixed = Vec::with_capacity(bytes.len() + STANDARD_DHT.len());
        fixed.extend_from_slice(&bytes[..scan]);
        fixed.extend_from_slice(STANDARD_DHT);
        fixed.extend_from_slice(&bytes[scan..]);
        std::borrow::Cow::Owned(fixed)
    };
    let image = image::load_from_memory_with_format(&bytes, image::ImageFormat::Jpeg)
        .map_err(|e| bad(e.to_string()))?
        .into_rgba8();
    let (width, height) = image.dimensions();
    Ok(Texture {
        width,
        height,
        rgba: image.into_raw(),
    })
}

fn decode_bgr(bytes: &[u8], width: u32, height: u32, top_down: bool) -> Result<Texture> {
    let row = (width as usize * 3).div_ceil(4) * 4;
    if bytes.len() < row * height as usize {
        return Err(bad("short uncompressed video frame"));
    }
    let mut rgba = Vec::with_capacity(width as usize * height as usize * 4);
    for y in 0..height as usize {
        let source = if top_down { y } else { height as usize - 1 - y };
        let line = &bytes[source * row..source * row + width as usize * 3];
        for pixel in line.as_chunks::<3>().0 {
            rgba.extend_from_slice(&[pixel[2], pixel[1], pixel[0], 255]);
        }
    }
    Ok(Texture {
        width,
        height,
        rgba,
    })
}

/// Write a Motion-JPEG `.avi` from RGBA frames (tests and samples).
pub fn write_mjpeg_avi(
    path: &Path,
    frames: &[Texture],
    frame_rate: u32,
    quality: u8,
) -> Result<()> {
    let first = frames.first().ok_or_else(|| bad("no frames"))?;
    let (width, height) = (first.width, first.height);
    let mut encoded = Vec::new();
    for frame in frames {
        let rgb: Vec<u8> = frame
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[1], p[2]])
            .collect();
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, quality)
            .encode(
                &rgb,
                frame.width,
                frame.height,
                image::ExtendedColorType::Rgb8,
            )
            .map_err(|e| bad(e.to_string()))?;
        encoded.push(jpeg);
    }
    let le = |value: u32| value.to_le_bytes();
    let chunk = |id: &[u8], data: &[u8]| {
        let mut out = Vec::with_capacity(data.len() + 9);
        out.extend_from_slice(id);
        out.extend_from_slice(&le(data.len() as u32));
        out.extend_from_slice(data);
        if data.len() % 2 == 1 {
            out.push(0);
        }
        out
    };
    let list = |kind: &[u8], items: &[Vec<u8>]| {
        let mut data = kind.to_vec();
        for item in items {
            data.extend_from_slice(item);
        }
        chunk(b"LIST", &data)
    };
    let mut avih = Vec::new();
    for value in [
        1_000_000 / frame_rate.max(1),
        0,
        0,
        0x10,
        frames.len() as u32,
        0,
        1,
        0,
        width,
        height,
        0,
        0,
        0,
        0,
    ] {
        avih.extend_from_slice(&le(value));
    }
    let mut strh = b"vidsMJPG".to_vec();
    for value in [
        0,
        0,
        0,
        1,
        frame_rate,
        0,
        frames.len() as u32,
        0,
        0xFFFF_FFFF,
        0,
    ] {
        strh.extend_from_slice(&le(value));
    }
    strh.extend_from_slice(&[0; 8]);
    let mut strf = Vec::new();
    strf.extend_from_slice(&le(40));
    strf.extend_from_slice(&le(width));
    strf.extend_from_slice(&le(height));
    strf.extend_from_slice(&1u16.to_le_bytes());
    strf.extend_from_slice(&24u16.to_le_bytes());
    strf.extend_from_slice(b"MJPG");
    strf.extend_from_slice(&le(width * height * 3));
    strf.extend_from_slice(&[0; 16]);
    let strl = list(b"strl", &[chunk(b"strh", &strh), chunk(b"strf", &strf)]);
    let hdrl = list(b"hdrl", &[chunk(b"avih", &avih), strl]);
    let movi = list(
        b"movi",
        &encoded
            .iter()
            .map(|jpeg| chunk(b"00dc", jpeg))
            .collect::<Vec<_>>(),
    );
    let mut body = b"AVI ".to_vec();
    body.extend_from_slice(&hdrl);
    body.extend_from_slice(&movi);
    std::fs::write(path, chunk(b"RIFF", &body)).map_err(|e| bad(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(shade: u8) -> Texture {
        Texture {
            width: 32,
            height: 16,
            rgba: (0..32 * 16)
                .flat_map(|_| [shade, 255 - shade, 64, 255])
                .collect(),
        }
    }

    #[test]
    fn motion_jpeg_avi_round_trips() {
        let dir = std::env::temp_dir().join(format!("axiom-video-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("clip.avi");
        write_mjpeg_avi(&path, &[frame(10), frame(120), frame(240)], 10, 90).unwrap();
        let clip = VideoClip::open(&path).unwrap();
        let info = clip.info();
        assert_eq!((info.width, info.height, info.frame_count), (32, 16, 3));
        assert!((info.duration - 0.3).abs() < 1e-4);
        assert_eq!(clip.frame_at(0.15), 1);
        assert_eq!(clip.frame_at(5.0), 2);
        let decoded = clip.decode(2).unwrap();
        assert_eq!((decoded.width, decoded.height), (32, 16));
        assert!(
            (decoded.rgba[0] as i32 - 240).abs() < 12,
            "{}",
            decoded.rgba[0]
        );
        assert!(clip.decode(3).is_err());
        // Frames without Huffman tables (as many cameras write them).
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut jpeg)
            .encode(&[200; 8 * 8 * 3], 8, 8, image::ExtendedColorType::Rgb8)
            .unwrap();
        let mut stripped = Vec::new();
        let mut i = 0;
        while i < jpeg.len() {
            if i + 4 <= jpeg.len() && jpeg[i] == 0xFF && jpeg[i + 1] == 0xC4 {
                let length = u16::from_be_bytes([jpeg[i + 2], jpeg[i + 3]]) as usize;
                i += 2 + length;
                continue;
            }
            stripped.push(jpeg[i]);
            i += 1;
        }
        assert!(decode_mjpeg(&stripped).is_ok());
        std::fs::write(dir.join("text.avi"), b"not a video").unwrap();
        assert!(VideoClip::open(&dir.join("text.avi")).is_err());
        assert!(VideoClip::open(&dir.join("clip.mp4")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn animated_gifs_play_with_their_delays() {
        let mut bytes = Vec::new();
        {
            let mut encoder = image::codecs::gif::GifEncoder::new(&mut bytes);
            for (shade, delay) in [(0u8, 50u32), (255, 150)] {
                let buffer = image::RgbaImage::from_pixel(4, 4, image::Rgba([shade, 0, 0, 255]));
                encoder
                    .encode_frame(image::Frame::from_parts(
                        buffer,
                        0,
                        0,
                        image::Delay::from_numer_denom_ms(delay, 1),
                    ))
                    .unwrap();
            }
        }
        let clip = VideoClip::from_gif(&bytes).unwrap();
        assert_eq!(clip.info().frame_count, 2);
        assert!((clip.info().duration - 0.2).abs() < 1e-3);
        assert_eq!(clip.frame_at(0.04), 0);
        assert_eq!(clip.frame_at(0.06), 1);
        assert_eq!(clip.decode(1).unwrap().rgba[0], 255);
    }
}
