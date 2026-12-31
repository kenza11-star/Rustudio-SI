//! MP4 export. The frames are written as PNGs and the phone's own H.264 encoder
//! joins them (`Mp4Writer.java`), so it only works in the Android app.

use super::{access, io};
use std::path::Path;

pub fn export(out: &Path, w: usize, h: usize, count: u32, fps: u32, mut frame: impl FnMut(u32) -> Vec<u8>) -> Result<(), String> {
    if !cfg!(target_os = "android") {
        return Err("MP4 export works only in the Android app. Use GIF or PNG frames here.".into());
    }
    let dir = out.with_extension("mp4frames");
    let part = out.with_extension("part.mp4");
    let result = (|| {
        for n in 0..count {
            access::write_atomic(&dir.join(format!("frame-{n:05}.png")), &io::encode_png_fast(&frame(n), w, h)?)?;
        }
        encode(&dir, &part, fps)?;
        std::fs::rename(&part, out).map_err(|e| format!("Could not save the MP4: {e}"))
    })();
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_file(&part);
    result
}

#[cfg(target_os = "android")]
fn encode(dir: &Path, out: &Path, fps: u32) -> Result<(), String> {
    rustudio_core::android_ffi::encode_mp4(&dir.to_string_lossy(), &out.to_string_lossy(), fps)
}

#[cfg(not(target_os = "android"))]
fn encode(_: &Path, _: &Path, _: u32) -> Result<(), String> {
    Err("MP4 export works only in the Android app.".into())
}
