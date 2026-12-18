//! Reads the text in a picture with the OCR engine that comes with Windows, in the languages of the user profile. It runs
//! on this PC; nothing is sent anywhere.

use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;

/// The text in an RGBA picture, lines separated by newlines. Blocks until Windows is done, so call it off the UI thread.
pub fn recognize(w: u32, h: u32, rgba: Vec<u8>) -> Result<String, String> {
    let engine = OcrEngine::TryCreateFromUserProfileLanguages().map_err(|_| "Windows has no OCR language installed".to_owned())?;
    let max = OcrEngine::MaxImageDimension().unwrap_or(10240);
    let (w, h, rgba) = fit(w, h, rgba, max)?;
    read(&engine, w, h, rgba).map_err(|e| e.message())
}

/// The picture scaled down so that neither side is above `max`, the biggest the engine takes.
fn fit(w: u32, h: u32, rgba: Vec<u8>, max: u32) -> Result<(u32, u32, Vec<u8>), String> {
    if w <= max && h <= max {
        return Ok((w, h, rgba));
    }
    let img = image::RgbaImage::from_raw(w, h, rgba).ok_or("The picture is damaged")?;
    let k = max as f32 / w.max(h) as f32;
    let (nw, nh) = (((w as f32 * k) as u32).max(1), ((h as f32 * k) as u32).max(1));
    Ok((nw, nh, image::imageops::resize(&img, nw, nh, image::imageops::FilterType::Triangle).into_raw()))
}

fn read(engine: &OcrEngine, w: u32, h: u32, mut px: Vec<u8>) -> windows::core::Result<String> {
    // the engine takes BGRA
    for p in px.as_chunks_mut::<4>().0.iter_mut() {
        p.swap(0, 2);
    }
    let writer = DataWriter::new()?;
    writer.WriteBytes(&px)?;
    let bitmap = SoftwareBitmap::CreateCopyFromBuffer(&writer.DetachBuffer()?, BitmapPixelFormat::Bgra8, w as i32, h as i32)?;
    Ok(engine.RecognizeAsync(&bitmap)?.join()?.Text()?.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_big_picture_is_scaled_down_to_the_limit_and_a_small_one_is_kept() {
        let (w, h, px) = fit(400, 200, vec![0; 400 * 200 * 4], 100).unwrap();
        assert_eq!((w, h, px.len()), (100, 50, 100 * 50 * 4));
        assert_eq!(fit(40, 20, vec![0; 40 * 20 * 4], 100).unwrap().0, 40);
        assert!(fit(400, 200, vec![0; 4], 100).is_err(), "pixels that do not fit the size");
    }
}
