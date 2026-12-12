//! Item images (server specification 5.8): originals in `data_dir/images/{item_id}/`,
//! WebP thumbnails on demand in `data_dir/images/cache/`. Image URLs are signed
//! so that they work in `<img src>` without the Authorization header.

use std::path::PathBuf;

use kinovna_db::items::{self, ImageRow};
use kinovna_domain::settings::{IMAGE_WIDTHS, keys};
use kinovna_domain::signing;
use kinovna_extensions::metadata::{ImageKind, ImageRef};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::error::{AppError, AppResult};
use crate::state::AppState;

/// Max. size of a downloaded original.
const MAX_IMAGE_BYTES: usize = 25 * 1024 * 1024;

pub fn kind_str(kind: ImageKind) -> &'static str {
    match kind {
        ImageKind::Poster => "poster",
        ImageKind::Backdrop => "backdrop",
        ImageKind::Logo => "logo",
        ImageKind::Still => "still",
    }
}

pub fn image_path(id: Uuid) -> String {
    format!("{}/images/{id}", crate::API_PREFIX)
}

/// Signed relative image URL. Validity ends at the end of the following day (UTC),
/// so the URL is stable during the day and the browser can cache it.
pub fn signed_url(state: &AppState, image_id: Uuid, user_id: Uuid) -> String {
    signed_path(state, &image_path(image_id), user_id)
}

/// Signed image path (stable during the day because of the browser cache).
pub fn signed_path(state: &AppState, path: &str, user_id: Uuid) -> String {
    let now = OffsetDateTime::now_utc().unix_timestamp();
    let exp = (now / 86_400 + 2) * 86_400;
    let sig = signing::sign(state.secrets().current().hmac_key(), path, user_id, exp);
    format!("{path}?{}", sig.query())
}

pub fn person_image_path(person_id: Uuid) -> String {
    format!("{}/people/{person_id}/image", crate::API_PREFIX)
}

/// Person photo: the original from the provider is downloaded on the first request and kept on disk
/// (`images/people`), a new photo address = a new file. Returns the path to the WebP thumbnail.
pub async fn person_thumbnail(
    state: &AppState,
    person_id: Uuid,
    profile_url: &str,
    width: u32,
) -> AppResult<PathBuf> {
    let hash = format!(
        "{:016x}",
        xxhash_rust::xxh3::xxh3_64(profile_url.as_bytes())
    );
    let rel = format!(
        "images/people/{person_id}_{hash}.{}",
        extension(profile_url)
    );
    let original = state.config().data_dir.join(&rel);
    if !tokio::fs::try_exists(&original).await.unwrap_or(false) {
        let res = state
            .http()
            .get(profile_url)
            .send()
            .await
            .map_err(AppError::internal)?;
        if !res.status().is_success() {
            return Err(AppError::NotFound);
        }
        let bytes = res.bytes().await.map_err(AppError::internal)?;
        if bytes.len() > MAX_IMAGE_BYTES {
            return Err(AppError::BadRequest("image is too large".into()));
        }
        tokio::fs::create_dir_all(original.parent().expect("parent"))
            .await
            .map_err(AppError::internal)?;
        let tmp = original.with_extension("tmp");
        tokio::fs::write(&tmp, &bytes)
            .await
            .map_err(AppError::internal)?;
        tokio::fs::rename(&tmp, &original)
            .await
            .map_err(AppError::internal)?;
    }
    thumbnail_file(
        state,
        &format!("person_{person_id}_{hash}"),
        &original,
        width,
    )
    .await
}

/// Image selection by preferred language (`cs` > `en` > no language > anything).
pub fn pick<'a>(
    refs: &'a [ImageRef],
    kind: ImageKind,
    lang: &str,
    prefer_no_lang: bool,
) -> Option<&'a ImageRef> {
    let of_kind: Vec<&ImageRef> = refs.iter().filter(|r| r.kind == kind).collect();
    let by = |l: Option<&str>| {
        of_kind
            .iter()
            .copied()
            .find(|r| r.lang.as_ref().map(|x| x.as_str()) == l)
    };
    let order: Vec<Option<&str>> = if prefer_no_lang {
        vec![None, Some(lang), Some("en")]
    } else {
        vec![Some(lang), Some("en"), None]
    };
    order
        .into_iter()
        .find_map(by)
        .or_else(|| of_kind.first().copied())
}

/// Raster image extension by content (`None` = unrecognized, e.g. SVG).
fn content_extension(bytes: &[u8]) -> Option<&'static str> {
    match image::guess_format(bytes).ok()? {
        image::ImageFormat::Png => Some("png"),
        image::ImageFormat::Jpeg => Some("jpg"),
        image::ImageFormat::WebP => Some("webp"),
        image::ImageFormat::Gif => Some("gif"),
        image::ImageFormat::Avif => Some("avif"),
        _ => None,
    }
}

fn extension(url: &str) -> &str {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    match path.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()) {
        Some(e) if e == "png" => "png",
        Some(e) if e == "webp" => "webp",
        Some(e) if e == "svg" => "svg",
        _ => "jpg",
    }
}

/// Downloads the original and replaces the main image of the given kind.
pub async fn download(state: &AppState, item_id: Uuid, kind: &str, url: &str) -> AppResult<()> {
    let res = state
        .http()
        .get(url)
        .send()
        .await
        .map_err(AppError::internal)?;
    if !res.status().is_success() {
        return Err(AppError::Unavailable(format!(
            "cannot download image (HTTP {})",
            res.status().as_u16()
        )));
    }
    let bytes = res.bytes().await.map_err(AppError::internal)?;
    let hash = format!("{:016x}", xxhash_rust::xxh3::xxh3_64(url.as_bytes()));
    store(
        state,
        item_id,
        kind,
        &bytes,
        &hash,
        extension(url),
        Some(url),
    )
    .await
}

/// Image uploaded by an administrator (poster, background...). The format is detected from the content.
pub async fn upload(state: &AppState, item_id: Uuid, kind: &str, bytes: &[u8]) -> AppResult<()> {
    let format = image::guess_format(bytes)
        .map_err(|_| AppError::field("image", "unsupported image format"))?;
    let ext = match format {
        image::ImageFormat::Png => "png",
        image::ImageFormat::WebP => "webp",
        image::ImageFormat::Jpeg => "jpg",
        _ => return Err(AppError::field("image", "use JPEG, PNG or WebP")),
    };
    let hash = format!("{:016x}", xxhash_rust::xxh3::xxh3_64(bytes));
    store(state, item_id, kind, bytes, &hash, ext, None).await
}

/// `source_url` prefix of a still taken from the video (`frame:{file_id}`): a still from the
/// metadata source replaces it once the source has one.
pub const FRAME_SOURCE: &str = "frame:";

/// At most this many frame grabs at a time (each decodes a piece of the video).
static FRAME_GRABS: std::sync::LazyLock<tokio::sync::Semaphore> =
    std::sync::LazyLock::new(|| tokio::sync::Semaphore::new(2));

/// Whether the image was taken from the video, not downloaded or uploaded.
pub fn is_frame(image: &ImageRow) -> bool {
    image
        .source_url
        .as_deref()
        .is_some_and(|u| u.starts_with(FRAME_SOURCE))
}

/// Episode still from its video (a frame at 15 %) when the item has no still at all. A file that is
/// not available (missing, unreachable) is skipped. Returns whether a still was stored.
pub async fn frame_still(state: &AppState, item_id: Uuid) -> AppResult<bool> {
    if items::images(state.db(), item_id)
        .await?
        .iter()
        .any(|i| i.kind == "still")
    {
        return Ok(false);
    }
    // SDR before HDR (no tone mapping), the smallest version is the cheapest to decode
    let files = kinovna_db::files::files_of_items(state.db(), &[item_id]).await?;
    let Some(file) = files
        .iter()
        .rev()
        .filter(|f| f.status == "ok")
        .min_by_key(|f| {
            f.summary
                .hdr_formats
                .as_deref()
                .is_some_and(|h| !h.is_empty())
        })
    else {
        return Ok(false);
    };
    let _permit = FRAME_GRABS.acquire().await.map_err(AppError::internal)?;
    let (input, _registration) = crate::services::playback::ffmpeg_input(state, file, None).await?;
    let at = kinovna_media::frame::position_ms(file.duration_ms);
    let bytes = kinovna_media::frame::grab_still(&state.tools().ffmpeg, &input, at)
        .await
        .map_err(|e| AppError::Unavailable(format!("cannot take a frame from the video: {e}")))?;
    let source = format!("{FRAME_SOURCE}{}", file.id);
    let hash = format!("{:016x}", xxhash_rust::xxh3::xxh3_64(source.as_bytes()));
    store(state, item_id, "still", &bytes, &hash, "jpg", Some(&source)).await?;
    Ok(true)
}

/// Saves the item's image as the main image of the given kind (the previous one is deleted).
async fn store(
    state: &AppState,
    item_id: Uuid,
    kind: &str,
    bytes: &[u8],
    hash: &str,
    ext: &str,
    source_url: Option<&str>,
) -> AppResult<()> {
    if bytes.len() > MAX_IMAGE_BYTES {
        return Err(AppError::BadRequest("image is too large".into()));
    }
    // extension by content: sources also send PNGs at an address ending in .jpg
    let ext = content_extension(bytes).unwrap_or(ext);
    let rel = format!("images/{item_id}/{kind}_{hash}.{ext}");
    let path = state.config().data_dir.join(&rel);
    tokio::fs::create_dir_all(path.parent().expect("parent"))
        .await
        .map_err(AppError::internal)?;
    tokio::fs::write(&path, bytes)
        .await
        .map_err(AppError::internal)?;
    let dims = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()
        .and_then(|r| r.into_dimensions().ok());

    let mut tx = state.db().begin().await?;
    for old in items::images(&mut *tx, item_id)
        .await?
        .into_iter()
        .filter(|i| i.kind == kind)
    {
        sqlx::query("DELETE FROM images WHERE id = ?")
            .bind(old.id)
            .execute(&mut *tx)
            .await?;
        if old.local_path != rel {
            let _ = tokio::fs::remove_file(state.config().data_dir.join(&old.local_path)).await;
        }
    }
    items::insert_image(
        &mut *tx,
        &ImageRow {
            id: Uuid::now_v7(),
            media_item_id: item_id,
            kind: kind.to_owned(),
            source_url: source_url.map(str::to_owned),
            local_path: rel,
            width: dims.map(|d| d.0 as i32),
            height: dims.map(|d| d.1 as i32),
            is_primary: true,
        },
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Thumbnail widths the server serves (setting `images.widths`), ascending.
pub fn widths(state: &AppState) -> Vec<u32> {
    let configured = state.settings().snapshot().value(keys::IMAGES_WIDTHS);
    let mut widths: Vec<u32> = configured
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_u64())
                .map(|v| v as u32)
                .collect()
        })
        .unwrap_or_else(|| IMAGE_WIDTHS.iter().map(|w| *w as u32).collect());
    widths.sort_unstable();
    widths
}

/// Allowed thumbnail width (from the setting `images.widths`).
pub fn allowed_width(state: &AppState, requested: u32) -> Option<u32> {
    widths(state).contains(&requested).then_some(requested)
}

/// Path to the WebP thumbnail (created on the first request).
pub async fn thumbnail(state: &AppState, image: &ImageRow, width: u32) -> AppResult<PathBuf> {
    let source = state.config().data_dir.join(&image.local_path);
    thumbnail_file(state, &image.id.to_string(), &source, width).await
}

/// WebP thumbnail of the file `source` in the cache (`key` = name in the cache, unique per content).
async fn thumbnail_file(
    state: &AppState,
    key: &str,
    source: &std::path::Path,
    width: u32,
) -> AppResult<PathBuf> {
    let cache = state.config().data_dir.join("images").join("cache");
    let target = cache.join(format!("{key}_{width}.webp"));
    if tokio::fs::try_exists(&target).await.unwrap_or(false) {
        return Ok(target);
    }
    tokio::fs::create_dir_all(&cache)
        .await
        .map_err(AppError::internal)?;
    let source = source.to_path_buf();
    let out = target.clone();
    tokio::task::spawn_blocking(move || -> Result<(), String> {
        // format by content, not by extension (previously saved PNGs have the .jpg extension)
        let img = image::ImageReader::open(&source)
            .and_then(|reader| reader.with_guessed_format())
            .map_err(|e| e.to_string())?
            .decode()
            .map_err(|e| e.to_string())?;
        let img = if img.width() > width {
            img.resize(width, u32::MAX, image::imageops::FilterType::Triangle)
        } else {
            img
        };
        let rgba = img.to_rgba8();
        let encoded = webp::Encoder::from_rgba(&rgba, rgba.width(), rgba.height()).encode(80.0);
        let tmp = out.with_extension("webp.tmp");
        std::fs::write(&tmp, &*encoded).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &out).map_err(|e| e.to_string())
    })
    .await
    .map_err(AppError::internal)?
    .map_err(|e| AppError::Unavailable(format!("cannot create thumbnail: {e}")))?;
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::content_extension;

    fn encoded(format: image::ImageFormat) -> Vec<u8> {
        let mut out = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(4, 4)
            .write_to(&mut out, format)
            .unwrap();
        out.into_inner()
    }

    #[test]
    fn extension_follows_content_not_url() {
        assert_eq!(
            content_extension(&encoded(image::ImageFormat::Png)),
            Some("png")
        );
        assert_eq!(
            content_extension(&encoded(image::ImageFormat::Jpeg)),
            Some("jpg")
        );
        assert_eq!(
            content_extension(b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>"),
            None
        );
    }
}
