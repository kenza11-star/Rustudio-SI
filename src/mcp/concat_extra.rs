//! What agents need on top of Concat's API: where a song's beats are, several
//! frames in one picture, and frames as MCP images. The engine is passed in, so
//! this is tested without a phone.

use serde_json::{json, Value};

pub type Engine<'a> = dyn FnMut(&Value) -> Result<Value, String> + 'a;

fn result(engine: &mut Engine, request: Value) -> Result<Value, String> {
    let reply = engine(&request)?;
    match reply.get("error") {
        Some(e) => Err(format!("Concat: {}", e.get("message").and_then(Value::as_str).unwrap_or("request refused"))),
        None => Ok(reply),
    }
}

/// `(seconds, strength 0..1)` of the hits in a loudness outline.
fn onsets(loud: &[f32], per_second: f32) -> Vec<(f32, f32)> {
    let n = loud.len();
    let rise: Vec<f32> = (0..n)
        .map(|i| {
            let before = &loud[i.saturating_sub((per_second * 0.05).max(1.0) as usize)..i];
            if before.is_empty() { 0.0 } else { (loud[i] - before.iter().sum::<f32>() / before.len() as f32).max(0.0) }
        })
        .collect();
    let top = rise.iter().copied().fold(0.0f32, f32::max);
    if top <= 0.0 {
        return Vec::new();
    }
    let (near, around, gap) = ((per_second * 0.1).max(1.0) as usize, per_second.max(1.0) as usize, 0.25f32);
    let mut hits: Vec<(f32, f32)> = Vec::new();
    for i in 0..n {
        let window = &rise[i.saturating_sub(around)..(i + around).min(n)];
        let mean = window.iter().sum::<f32>() / window.len() as f32;
        let spread = (window.iter().map(|v| (v - mean) * (v - mean)).sum::<f32>() / window.len() as f32).sqrt();
        let peak = rise[i.saturating_sub(near)..(i + near + 1).min(n)].iter().all(|v| *v <= rise[i]);
        if !peak || rise[i] < mean + 1.5 * spread || rise[i] < top * 0.15 {
            continue;
        }
        let (at, strength) = (i as f32 / per_second, rise[i] / top);
        match hits.last_mut() {
            Some(last) if at - last.0 < gap => {
                if strength > last.1 {
                    *last = (at, strength);
                }
            }
            _ => hits.push((at, strength)),
        }
    }
    hits
}

pub fn beats(request: &Value, engine: &mut Engine) -> Result<Value, String> {
    let file = request.get("file").and_then(Value::as_str).ok_or("rustudio.beats needs \"file\", the song's path.")?;
    let reply = result(engine, json!({"method": "media.peaks", "file": file, "perSecond": 100}))?;
    let peaks = &reply["result"];
    let list = |k: &str| peaks[k].as_array().map(|a| a.iter().map(|v| v.as_f64().unwrap_or(0.0) as f32).collect::<Vec<_>>()).unwrap_or_default();
    let loud: Vec<f32> = list("max").iter().zip(list("min")).map(|(hi, lo)| hi - lo).collect();
    let per_second = peaks["perSecond"].as_f64().unwrap_or(100.0).max(1.0) as f32;
    let hits = onsets(&loud, per_second);
    let mut gaps: Vec<f32> = hits.windows(2).map(|w| w[1].0 - w[0].0).collect();
    gaps.sort_by(f32::total_cmp);
    let bpm = gaps.get(gaps.len() / 2).map(|g| {
        let mut bpm = 60.0 / g;
        while bpm < 70.0 {
            bpm *= 2.0;
        }
        while bpm > 180.0 {
            bpm /= 2.0;
        }
        bpm.round()
    });
    let round = |v: f32| (f64::from(v) * 100.0).round() / 100.0;
    Ok(json!({
        "seconds": round(loud.len() as f32 / per_second),
        "bpm_estimate": bpm,
        "count": hits.len(),
        "beats": hits.iter().take(600).map(|(t, s)| json!({"time": round(*t), "strength": round(*s)})).collect::<Vec<_>>(),
        "note": "Found from rises in loudness, not by ear: quiet or very dense songs may need times adjusted.",
    }))
}

pub fn image_content(png: &[u8]) -> Value {
    json!({"type": "image", "data": crate::drawing::b64::encode(png), "mimeType": "image/png"})
}

fn shrunk(path: &str, side: u32) -> Result<image::RgbaImage, String> {
    let picture = image::open(path).map_err(|e| format!("The frame did not read: {e}"))?;
    Ok(if picture.width().max(picture.height()) > side { picture.thumbnail(side, side) } else { picture }.to_rgba8())
}

fn png(picture: &image::RgbaImage) -> Result<Vec<u8>, String> {
    crate::drawing::io::encode_png_fast(picture.as_raw(), picture.width() as usize, picture.height() as usize)
}

/// A rendered frame, shrunk to at most 768 pixels a side, as MCP image content.
pub fn frame_picture(path: &str) -> Result<Value, String> {
    Ok(image_content(&png(&shrunk(path, 768)?)?))
}

/// Frames at several times, four to a row.
pub fn sheet(request: &Value, engine: &mut Engine) -> Result<(Value, Vec<u8>), String> {
    let path = request.get("path").and_then(Value::as_str).ok_or("rustudio.sheet needs \"path\", the project folder.")?;
    let times: Vec<f64> = request.get("times").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_f64).collect()).unwrap_or_default();
    if times.is_empty() || times.len() > 12 {
        return Err("rustudio.sheet needs \"times\": 1 to 12 times in seconds.".into());
    }
    let mut cells = Vec::new();
    for time in &times {
        let reply = result(engine, json!({"method": "preview.frame", "path": path, "time": time}))?;
        let file = reply["frame"].as_str().ok_or("Concat wrote no frame.")?;
        cells.push(shrunk(file, 320)?);
    }
    let (cw, ch) = (cells[0].width(), cells[0].height());
    let columns = cells.len().min(4) as u32;
    let rows = (cells.len() as u32).div_ceil(columns);
    const GAP: u32 = 6;
    let mut out = image::RgbaImage::from_pixel(columns * cw + (columns - 1) * GAP, rows * ch + (rows - 1) * GAP, image::Rgba([255, 0, 255, 255]));
    for (i, cell) in cells.iter().enumerate() {
        let (x, y) = (i as u32 % columns * (cw + GAP), i as u32 / columns * (ch + GAP));
        image::imageops::replace(&mut out, cell, i64::from(x), i64::from(y));
    }
    Ok((json!({"times_left_to_right_then_down": times}), png(&out)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_click_track_gives_its_beats_and_tempo() {
        // 4 seconds at 100 slices a second, a hit every half second.
        let max: Vec<f64> = (0..400).map(|i| if i >= 50 && i % 50 < 5 { 0.9 } else { 0.05 }).collect();
        let min: Vec<f64> = max.iter().map(|v| -v).collect();
        let mut engine = |r: &Value| -> Result<Value, String> {
            assert_eq!(r["method"], "media.peaks");
            Ok(json!({"result": {"min": min.clone(), "max": max.clone(), "perSecond": 100}}))
        };
        let out = beats(&json!({"file": "song.mp3"}), &mut engine).unwrap();
        assert_eq!(out["count"], 7, "{out}");
        assert_eq!(out["bpm_estimate"], 120.0);
        assert!((out["beats"][0]["time"].as_f64().unwrap() - 0.5).abs() < 0.03, "{out}");
        let mut refused = |_: &Value| -> Result<Value, String> { Ok(json!({"error": {"message": "no such file"}})) };
        assert!(beats(&json!({"file": "x"}), &mut refused).unwrap_err().contains("no such file"));
    }

    #[test]
    fn a_sheet_lays_frames_out_in_rows() {
        let file = std::env::temp_dir().join(format!("rustudio-sheet-{}.png", std::process::id()));
        image::RgbaImage::from_pixel(20, 40, image::Rgba([1, 2, 3, 255])).save(&file).unwrap();
        let mut engine = |_: &Value| -> Result<Value, String> { Ok(json!({"frame": file.to_str()})) };
        let (_, bytes) = sheet(&json!({"path": "p", "times": [0, 1, 2, 3, 4]}), &mut engine).unwrap();
        let picture = image::load_from_memory(&bytes).unwrap();
        assert_eq!((picture.width(), picture.height()), (4 * 20 + 18, 2 * 40 + 6));
        assert!(sheet(&json!({"path": "p", "times": []}), &mut engine).is_err());
        let _ = std::fs::remove_file(&file);
    }
}
