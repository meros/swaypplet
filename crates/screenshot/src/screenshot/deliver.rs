//! What happens to a capture once it exists: saved, copied, and shown.
//!
//! The old button spawned `grim` and forgot it. Nothing said the shot had been
//! taken, nothing showed what was in it, and getting it into both a file and
//! the clipboard meant taking it twice. All three are the same omission — the
//! capture had no follow-up — so the follow-up is one card.
//!
//! The card is a notification, not a bespoke surface. `NotificationStore`
//! already draws a picture, already lays out action buttons, already handles
//! dismissal and history, and the popup already treats a wide image as a
//! screenshot rather than an avatar (`swaypplet_notifications::card`). A second
//! surface doing the same job would be the notification stack with fewer
//! years on it.

use std::path::{Path, PathBuf};

use gtk4::prelude::*;
use gtk4::{gdk, gdk_pixbuf};

use swaypplet_notifyd::store::{StoreRef, store_add};
use swaypplet_notifyd::{ImageData, ImageSource, Notification, Urgency};

use super::capture::Image;

/// Where shots land: the Alerts tab's Capture folder, or
/// `~/Pictures/Screenshots`, which matches what the panel button wrote
/// before, so an existing folder keeps growing rather than being orphaned.
fn directory() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
    let folder = swaypplet_model::store::current().capture().folder;
    if folder.is_empty() {
        return Path::new(&home).join("Pictures/Screenshots");
    }
    match folder.strip_prefix("~/") {
        Some(rest) => Path::new(&home).join(rest),
        None => PathBuf::from(folder),
    }
}

/// `screenshot-20260811-140632.png` — sortable, and readable as a time,
/// created empty so the name is taken.
///
/// Seconds resolution is enough for a person taking screenshots and wrong for
/// a script taking them in a loop, so a collision gets a counter rather than
/// silently overwriting. The name is claimed with `create_new`, which is
/// atomic: shots are written on worker threads, and two in the same second
/// would otherwise both see the first name free and both write to it.
fn reserve(dir: &Path, stamp: &str) -> Result<(PathBuf, std::fs::File), String> {
    let names = std::iter::once(format!("screenshot-{stamp}.png"))
        .chain((2..1000).map(|n| format!("screenshot-{stamp}-{n}.png")));
    for name in names {
        let path = dir.join(name);
        match std::fs::File::create_new(&path) {
            Ok(file) => return Ok((path, file)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("{}: {e}", path.display())),
        }
    }
    Err(format!("{}: no free name for {stamp}", dir.display()))
}

fn stamp() -> String {
    // glib rather than a date crate: it is already linked, and the bar clock
    // formats its time the same way.
    glib::DateTime::now_local()
        .and_then(|t| t.format("%Y%m%d-%H%M%S"))
        .map(|s| s.to_string())
        .unwrap_or_else(|_| "unknown".into())
}

/// A capture as a GDK texture, which is both what the clipboard takes and
/// what encodes to PNG.
pub fn texture(image: &Image) -> gdk::MemoryTexture {
    gdk::MemoryTexture::new(
        image.width as i32,
        image.height as i32,
        gdk::MemoryFormat::R8g8b8a8,
        &glib::Bytes::from(&image.pixels),
        (image.width * 4) as usize,
    )
}

/// zlib level for the saved PNG.
///
/// GDK's own encoder (`Texture::save_to_png`) has no knob and spent 0.9 s on
/// a 2880×1440 crop of a photo wallpaper in a test, and 1.9 s inside the
/// running shell, all of it on the main thread. Level 1 writes the same
/// crop in 0.3 s for a file 6 % larger; screen content (flat fills, text)
/// compresses well at any level, so the size cost is smaller still there.
const PNG_COMPRESSION: &str = "1";

/// The longest side of the card's picture, in pixels.
///
/// The card shows a shot at most a few hundred logical pixels wide (and
/// 140 tall); 720 covers that at scale 2. Handing the card the file instead
/// made it decode the whole PNG on the main thread to draw a thumbnail.
const THUMBNAIL_PX: i32 = 720;

/// A capture as a pixbuf, sharing nothing with the main thread.
fn pixbuf(image: Image) -> gdk_pixbuf::Pixbuf {
    let stride = (image.width * 4) as i32;
    gdk_pixbuf::Pixbuf::from_bytes(
        &glib::Bytes::from_owned(image.pixels),
        gdk_pixbuf::Colorspace::Rgb,
        true,
        8,
        image.width as i32,
        image.height as i32,
        stride,
    )
}

/// A shot written to disk: where it went, and a small copy for the card.
struct Saved {
    path: PathBuf,
    thumbnail: ImageData,
}

/// Write the capture into `dir` and scale the card's thumbnail.
///
/// Blocking, and slow for a big shot (PNG encoding is most of it): run it
/// off the main thread.
fn save(dir: &Path, stamp: &str, image: Image) -> Result<Saved, String> {
    use std::io::Write;

    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let (path, mut file) = reserve(dir, stamp)?;
    let pixbuf = pixbuf(image);
    let written = pixbuf
        .save_to_bufferv("png", &[("compression", PNG_COMPRESSION)])
        .map_err(|e| e.to_string())
        .and_then(|png| file.write_all(&png).map_err(|e| e.to_string()));
    if let Err(e) = written {
        // An empty file named like a screenshot would be a lie in the folder.
        let _ = std::fs::remove_file(&path);
        return Err(format!("{}: {e}", path.display()));
    }
    Ok(Saved {
        path,
        thumbnail: thumbnail(&pixbuf),
    })
}

/// The shot scaled to fit [`THUMBNAIL_PX`], never enlarged, as notification
/// image data.
fn thumbnail(full: &gdk_pixbuf::Pixbuf) -> ImageData {
    let (w, h) = (full.width(), full.height());
    let fit = (f64::from(THUMBNAIL_PX) / f64::from(w.max(h).max(1))).min(1.0);
    let (tw, th) = (
        ((f64::from(w) * fit).round() as i32).max(1),
        ((f64::from(h) * fit).round() as i32).max(1),
    );
    let small = if (tw, th) == (w, h) {
        full.clone()
    } else {
        full.scale_simple(tw, th, gdk_pixbuf::InterpType::Bilinear)
            .unwrap_or_else(|| full.clone())
    };
    ImageData {
        width: small.width(),
        height: small.height(),
        rowstride: small.rowstride(),
        has_alpha: small.has_alpha(),
        bits_per_sample: small.bits_per_sample(),
        data: small.read_pixel_bytes().to_vec(),
    }
}

/// Put the capture on the clipboard as an image.
///
/// GDK's clipboard rather than the shell's own history ring: the ring is
/// text-only on purpose (`swaypplet_system::clipboard`), and an image offer needs a live
/// source to serve `image/png` on demand, which GTK already is. The panel
/// outliving the shot is what makes that safe.
pub fn copy(image: &Image) {
    let Some(display) = gdk::Display::default() else {
        return;
    };
    display.clipboard().set_texture(&texture(image));
}

/// Save, copy, and post the card that says so.
///
/// `then` gets the card's id and where the file went, so the caller can tie
/// the card's buttons back to it.
///
/// One gesture producing both a file and a clipboard entry is the default:
/// the two are never in tension. The Capture group can drop either half
/// for the owner who knows which they want.
///
/// The clipboard is filled at once; the file is encoded and written on a
/// worker thread, and the card follows when it is on disk. Encoding on the
/// main thread froze the shell for one to two seconds on a large shot, with
/// the dismissed selector still on screen because nothing could repaint.
pub fn finish(store: &StoreRef, image: Image, then: impl FnOnce(u32, Option<PathBuf>) + 'static) {
    let started = std::time::Instant::now();
    let after = swaypplet_model::store::current().capture().after;
    if after.copies() {
        copy(&image);
    }
    log::debug!(
        "screenshot: main thread done with the shot in {:.1} ms",
        started.elapsed().as_secs_f64() * 1e3
    );
    let (width, height) = (image.width, image.height);

    if !after.saves() {
        then(post(store, width, height, None, false), None);
        return;
    }

    let dir = directory();
    let stamp = stamp();
    let store = store.clone();
    swaypplet_base_core::spawn::spawn_work(
        move || save(&dir, &stamp, image),
        move |saved| {
            let saved = saved.inspect_err(|e| log::error!("screenshot: {e}")).ok();
            let path = saved.as_ref().map(|s| s.path.clone());
            then(post(&store, width, height, saved, true), path);
            log::debug!(
                "screenshot: saved and carded in {:.1} ms",
                started.elapsed().as_secs_f64() * 1e3
            );
        },
    );
}

/// Post the card for a finished shot, returning its id.
fn post(
    store: &StoreRef,
    width: u32,
    height: u32,
    saved: Option<Saved>,
    tried_to_save: bool,
) -> u32 {
    let (body, actions, picture) = match saved {
        Some(Saved { path, thumbnail }) => (
            // The directory is the same every time; the file name is the part
            // worth reading, and it is the timestamp.
            path.file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default(),
            vec![
                ("annotate".to_string(), "Annotate".to_string()),
                ("open".to_string(), "Open".to_string()),
                ("delete".to_string(), "Delete".to_string()),
            ],
            Some(ImageSource::Data(thumbnail)),
        ),
        // Copied but not saved: the clipboard still has it, and offering
        // Open or Delete on a file that does not exist would be a lie.
        None if tried_to_save => (
            "Copied — could not write to disk".to_string(),
            Vec::new(),
            None,
        ),
        None => ("Copied".to_string(), Vec::new(), None),
    };

    store_add(
        store,
        Notification {
            app_name: "Screenshot".into(),
            // The default is the epoch, which the card shows as its age.
            timestamp: std::time::SystemTime::now(),
            summary: format!("{width} × {height} copied"),
            body,
            actions,
            image: picture,
            urgency: Urgency::Normal,
            // Long enough to act on, short enough not to sit there: the file
            // is on disk either way, so a missed card costs nothing.
            expire_timeout: 8000,
            // Actions leave the card up, so Annotate and Open do not make the
            // Delete button vanish underneath the pointer.
            resident: true,
            ..Default::default()
        },
    )
}

/// Read a saved shot back, for a second pass through the editor.
pub fn load_png(path: &Path) -> Result<Image, String> {
    let texture =
        gdk::Texture::from_filename(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let width = texture.width() as u32;
    let height = texture.height() as u32;

    // The downloader is what makes the format explicit; `Texture::download`
    // hands back cairo's premultiplied BGRA, which is not what the rest of
    // this module is written in.
    let mut downloader = gdk::TextureDownloader::new(&texture);
    downloader.set_format(gdk::MemoryFormat::R8g8b8a8);
    let (bytes, stride) = downloader.download_bytes();

    // A PNG's rows can be padded; the rest of the module assumes they are not.
    let row = (width * 4) as usize;
    let mut pixels = Vec::with_capacity(row * height as usize);
    for y in 0..height as usize {
        let start = y * stride;
        pixels.extend_from_slice(&bytes[start..start + row]);
    }

    Ok(Image {
        width,
        height,
        pixels,
    })
}

/// Open a saved shot in whatever handles PNGs.
pub fn open(path: &Path) {
    let file = gtk4::gio::File::for_path(path);
    if let Err(e) = gtk4::gio::AppInfo::launch_default_for_uri(
        &file.uri(),
        None::<&gtk4::gio::AppLaunchContext>,
    ) {
        log::warn!("screenshot: could not open {}: {e}", path.display());
    }
}

/// Remove a saved shot. The card offers this because the moment you know a
/// screenshot was not worth keeping is the moment you look at it, which is now.
pub fn delete(path: &Path) {
    if let Err(e) = std::fs::remove_file(path) {
        log::warn!("screenshot: could not delete {}: {e}", path.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_shot_in_the_same_second_does_not_overwrite_the_first() {
        let dir = std::env::temp_dir().join(format!("swpp-shot-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();

        let (first, _) = reserve(&dir, "20260811-140632").unwrap();
        let (second, _) = reserve(&dir, "20260811-140632").unwrap();

        assert_ne!(first, second);
        assert!(second.to_string_lossy().ends_with("140632-2.png"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn opaque(width: u32, height: u32) -> Image {
        let pixels = (0..width * height)
            .flat_map(|i| [(i * 7) as u8, (i * 13) as u8, (i * 31) as u8, 255])
            .collect();
        Image {
            width,
            height,
            pixels,
        }
    }

    #[test]
    fn a_saved_shot_reads_back_as_the_same_pixels() {
        let dir = std::env::temp_dir().join(format!("swpp-shot-save-{}", std::process::id()));
        let image = opaque(37, 11);
        let saved = save(&dir, "20260811-140632", image.clone()).unwrap();
        let back = load_png(&saved.path).unwrap();
        assert_eq!((back.width, back.height), (37, 11));
        assert_eq!(back.pixels, image.pixels);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_card_gets_a_small_copy_of_a_big_shot_in_its_shape() {
        let thumb = thumbnail(&pixbuf(opaque(1440, 720)));
        assert_eq!(
            (thumb.width, thumb.height),
            (THUMBNAIL_PX, THUMBNAIL_PX / 2)
        );
        assert!(
            thumb.data.len() >= (thumb.rowstride * (thumb.height - 1) + thumb.width * 4) as usize
        );
    }

    #[test]
    fn a_small_shot_is_not_enlarged_for_the_card() {
        let thumb = thumbnail(&pixbuf(opaque(300, 100)));
        assert_eq!((thumb.width, thumb.height), (300, 100));
    }

    #[test]
    fn the_first_shot_of_a_second_is_unsuffixed() {
        let dir = std::env::temp_dir().join(format!("swpp-shot-fresh-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (path, _) = reserve(&dir, "20260811-140632").unwrap();
        assert!(
            path.to_string_lossy()
                .ends_with("screenshot-20260811-140632.png")
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
