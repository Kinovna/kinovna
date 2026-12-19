//! Profile pictures (#63): an uploaded image is cropped to a square, scaled to [`SIZE`] px and kept as
//! WebP under a random token (`images/avatars/<token>.webp`). The token is the only thing that names the
//! file, so `/avatars/<token>` is served without sign-in (an `<img>` and a TV image loader send no token)
//! and a new picture gets a new address (cache forever).

use std::path::PathBuf;

use uuid::Uuid;

use crate::error::{AppError, AppResult};
use crate::state::AppState;

/// Side of the stored square in pixels.
const SIZE: u32 = 512;
/// Largest accepted upload (a photo straight from a phone).
const MAX_BYTES: usize = 25 * 1024 * 1024;

/// Public address of the picture.
pub fn url(token: &str) -> String {
    format!("{}/avatars/{token}", crate::API_PREFIX)
}

/// File of the picture; `None` for a token that is not one of ours (only 32 hex characters).
pub fn path(state: &AppState, token: &str) -> Option<PathBuf> {
    (token.len() == 32 && token.bytes().all(|b| b.is_ascii_hexdigit())).then(|| {
        state
            .config()
            .data_dir
            .join("images")
            .join("avatars")
            .join(format!("{token}.webp"))
    })
}

/// Stores an uploaded picture (JPEG, PNG, WebP, GIF…) and returns its new token.
pub async fn store(state: &AppState, bytes: &[u8]) -> AppResult<String> {
    if bytes.is_empty() || bytes.len() > MAX_BYTES {
        return Err(AppError::field("image", "image must be 1 byte to 25 MB"));
    }
    let token = Uuid::new_v4().simple().to_string();
    let target = path(state, &token).expect("own token");
    let bytes = bytes.to_vec();
    let out = target.clone();
    tokio::task::spawn_blocking(move || -> Result<(), String> {
        let img = image::load_from_memory(&bytes).map_err(|e| e.to_string())?;
        // center square, then the stored size (a smaller picture is not enlarged)
        let side = img.width().min(img.height());
        let img = img.crop_imm(
            (img.width() - side) / 2,
            (img.height() - side) / 2,
            side,
            side,
        );
        let img = if side > SIZE {
            img.resize_exact(SIZE, SIZE, image::imageops::FilterType::Lanczos3)
        } else {
            img
        };
        let rgba = img.to_rgba8();
        let encoded = webp::Encoder::from_rgba(&rgba, rgba.width(), rgba.height()).encode(85.0);
        std::fs::create_dir_all(out.parent().expect("parent")).map_err(|e| e.to_string())?;
        let tmp = out.with_extension("webp.tmp");
        std::fs::write(&tmp, &*encoded).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &out).map_err(|e| e.to_string())
    })
    .await
    .map_err(AppError::internal)?
    .map_err(|e| AppError::field("image", format!("not a supported image: {e}")))?;
    Ok(token)
}

/// Removes the file of a picture that is no longer used (a missing file is fine).
pub async fn remove(state: &AppState, token: Option<&str>) {
    if let Some(path) = token.and_then(|t| path(state, t)) {
        let _ = tokio::fs::remove_file(path).await;
    }
}
