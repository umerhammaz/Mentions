const MAX_RECOMMENDED_WAV_BYTES: usize = 2 * 1024 * 1024;

fn main() {
    prepare_sound_asset();

    #[cfg(target_os = "windows")]
    {
        if let Ok(dir) = std::env::current_dir() {
            let manifest = dir.join("assets").join("app.manifest");
            if manifest.exists() {
                println!("cargo:rerun-if-changed=assets/app.manifest");
                println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
                println!(
                    "cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}",
                    manifest.display()
                );
            }

            let png_icon = dir.join("assets").join("mentions_icon.png");
            if png_icon.exists() {
                println!("cargo:rerun-if-changed=assets/mentions_icon.png");
                if let Ok(out_dir) = std::env::var("OUT_DIR") {
                    let ico_path = std::path::PathBuf::from(out_dir).join("mentions_icon.ico");
                    if write_ico_from_png(&png_icon, &ico_path).is_ok() {
                        let mut res = winresource::WindowsResource::new();
                        res.set_icon(&ico_path.to_string_lossy());
                        res.set("ProductName", "Mentions");
                        res.set("FileDescription", "Mentions Local Text Expansion Daemon");
                        res.set("CompanyName", "Mentions");
                        res.set("OriginalFilename", "mentions-daemon.exe");
                        res.set("InternalName", "mentions-daemon");
                        res.set("LegalCopyright", "MIT License");
                        if let Err(e) = res.compile() {
                            println!("cargo:warning=winresource: {}", e);
                        }
                    }
                }
            }
        }
    }
}

#[cfg(target_os = "windows")]
fn write_ico_from_png(
    png_path: &std::path::Path,
    ico_path: &std::path::Path,
) -> std::io::Result<()> {
    let png = std::fs::read(png_path)?;
    if png.len() < 24 || &png[0..8] != b"\x89PNG\r\n\x1a\n" {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "invalid png",
        ));
    }
    let w = u32::from_be_bytes([png[16], png[17], png[18], png[19]]);
    let h = u32::from_be_bytes([png[20], png[21], png[22], png[23]]);
    let w_byte = if w >= 256 { 0 } else { w as u8 };
    let h_byte = if h >= 256 { 0 } else { h as u8 };
    let size = (png.len() as u32).to_le_bytes();
    let offset = 22u32.to_le_bytes();

    let mut ico = Vec::with_capacity(22 + png.len());
    ico.extend_from_slice(&[0, 0, 1, 0, 1, 0]);
    ico.extend_from_slice(&[w_byte, h_byte, 0, 0, 1, 0, 32, 0]);
    ico.extend_from_slice(&size);
    ico.extend_from_slice(&offset);
    ico.extend_from_slice(&png);
    std::fs::write(ico_path, ico)
}

fn prepare_sound_asset() {
    let Ok(dir) = std::env::current_dir() else {
        return;
    };
    let Ok(out_dir) = std::env::var("OUT_DIR") else {
        return;
    };
    let wav_path = dir.join("assets").join("sounds").join("metal.wav");
    println!("cargo:rerun-if-changed=assets/sounds/metal.wav");
    let bytes = std::fs::read(&wav_path)
        .unwrap_or_else(|e| panic!("missing sound asset {}: {}", wav_path.display(), e));
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        panic!(
            "invalid WAV header in {} (expected RIFF/WAVE)",
            wav_path.display()
        );
    }

    let out_bytes = match normalize_wav_to_pcm16(&bytes) {
        Ok(normalized) => normalized,
        Err(reason) => {
            println!(
                "cargo:warning=could not normalize {} to 16-bit PCM ({}); embedding original WAV",
                wav_path.display(),
                reason
            );
            bytes
        }
    };

    if out_bytes.len() > MAX_RECOMMENDED_WAV_BYTES {
        println!(
            "cargo:warning=sound asset {} is {} bytes (embedded in exe)",
            wav_path.display(),
            out_bytes.len()
        );
    }

    let out_wav = std::path::PathBuf::from(out_dir).join("metal_pcm16.wav");
    std::fs::write(&out_wav, &out_bytes)
        .unwrap_or_else(|e| panic!("failed writing {}: {}", out_wav.display(), e));
}

fn normalize_wav_to_pcm16(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let mut fmt_chunk: Option<&[u8]> = None;
    let mut data_chunk: Option<&[u8]> = None;
    let mut pos = 12usize;

    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let chunk_len = u32::from_le_bytes([
            bytes[pos + 4],
            bytes[pos + 5],
            bytes[pos + 6],
            bytes[pos + 7],
        ]) as usize;
        let data_start = pos + 8;
        let data_end = data_start.saturating_add(chunk_len).min(bytes.len());
        if id == b"fmt " {
            fmt_chunk = Some(&bytes[data_start..data_end]);
        } else if id == b"data" {
            data_chunk = Some(&bytes[data_start..data_end]);
        }
        let padded = chunk_len.saturating_add(chunk_len & 1);
        pos = match data_start.checked_add(padded) {
            Some(next) if next > pos => next,
            _ => break,
        };
    }

    let fmt = fmt_chunk.ok_or_else(|| "missing fmt chunk".to_string())?;
    let data = data_chunk.ok_or_else(|| "missing data chunk".to_string())?;
    if fmt.len() < 16 {
        return Err("truncated fmt chunk".to_string());
    }

    let raw_tag = u16::from_le_bytes([fmt[0], fmt[1]]);
    let channels = u16::from_le_bytes([fmt[2], fmt[3]]);
    let sample_rate = u32::from_le_bytes([fmt[4], fmt[5], fmt[6], fmt[7]]);
    let bits = u16::from_le_bytes([fmt[14], fmt[15]]);

    if channels == 0 || sample_rate < 1000 {
        return Err(format!("invalid channels={} rate={}", channels, sample_rate));
    }

    let effective_tag = if raw_tag == 0xFFFE {
        if fmt.len() < 40 {
            return Err("truncated WAVE_FORMAT_EXTENSIBLE header".to_string());
        }
        u16::from_le_bytes([fmt[24], fmt[25]])
    } else {
        raw_tag
    };

    let mut samples: Vec<f32> = match (effective_tag, bits) {
        (1, 8) => data
            .iter()
            .map(|&b| ((b as i32) - 128) as f32 / 128.0)
            .collect(),
        (1, 16) => data
            .chunks_exact(2)
            .map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0)
            .collect(),
        (1, 24) => data
            .chunks_exact(3)
            .map(|c| {
                let v = ((c[0] as i32) | ((c[1] as i32) << 8) | ((c[2] as i32) << 16)) << 8 >> 8;
                v as f32 / 8_388_608.0
            })
            .collect(),
        (1, 32) => data
            .chunks_exact(4)
            .map(|c| i32::from_le_bytes([c[0], c[1], c[2], c[3]]) as f32 / 2_147_483_648.0)
            .collect(),
        (3, 32) => data
            .chunks_exact(4)
            .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect(),
        (3, 64) => data
            .chunks_exact(8)
            .map(|c| f64::from_le_bytes([c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7]]) as f32)
            .collect(),
        _ => {
            return Err(format!(
                "unsupported format tag={} bits={}",
                effective_tag, bits
            ));
        }
    };

    let ch = channels as usize;
    let in_frames = samples.len() / ch;
    if in_frames == 0 {
        return Err("empty WAV audio data".to_string());
    }
    samples.truncate(in_frames * ch);

    let (out_channels, ch_samples): (u16, Vec<f32>) = if channels <= 2 {
        (channels, samples)
    } else {
        let mut stereo = Vec::with_capacity(in_frames * 2);
        for frame in samples.chunks_exact(ch) {
            let mut l = 0.0f32;
            let mut r = 0.0f32;
            let mut lc = 0.0f32;
            let mut rc = 0.0f32;
            for (i, &s) in frame.iter().enumerate() {
                if i % 2 == 0 {
                    l += s;
                    lc += 1.0;
                } else {
                    r += s;
                    rc += 1.0;
                }
            }
            stereo.push(if lc > 0.0 { l / lc } else { 0.0 });
            stereo.push(if rc > 0.0 { r / rc } else { l / lc.max(1.0) });
        }
        (2, stereo)
    };

    let (out_rate, final_samples): (u32, Vec<f32>) = if (8_000..=48_000).contains(&sample_rate) {
        (sample_rate, ch_samples)
    } else {
        const TARGET_RATE: u32 = 48_000;
        let out_ch = out_channels as usize;
        let frames = ch_samples.len() / out_ch;
        let out_frames = ((frames as u64 * TARGET_RATE as u64) / sample_rate as u64).max(1) as usize;
        let ratio = sample_rate as f64 / TARGET_RATE as f64;
        let mut resampled = Vec::with_capacity(out_frames * out_ch);
        for f in 0..out_frames {
            let src = f as f64 * ratio;
            let i0 = (src as usize).min(frames - 1);
            let i1 = (i0 + 1).min(frames - 1);
            let frac = (src - i0 as f64) as f32;
            for c in 0..out_ch {
                let s0 = ch_samples[i0 * out_ch + c];
                let s1 = ch_samples[i1 * out_ch + c];
                resampled.push(s0 + (s1 - s0) * frac);
            }
        }
        (TARGET_RATE, resampled)
    };

    let data_bytes_len = final_samples.len() * 2;
    let block_align = out_channels * 2;
    let byte_rate = out_rate * (block_align as u32);
    let riff_size = 36u32.saturating_add(data_bytes_len as u32);

    let mut out = Vec::with_capacity(44 + data_bytes_len);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&out_channels.to_le_bytes());
    out.extend_from_slice(&out_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(data_bytes_len as u32).to_le_bytes());
    for s in final_samples {
        let q = (s.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        out.extend_from_slice(&q.to_le_bytes());
    }
    Ok(out)
}