//! Previews of the downloaded images, decoded in the background.
//!
//! The images can be megabytes each once decoded: only small copies are kept,
//! and only of those seen last.

use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};

use egui::{ColorImage, TextureHandle, TextureOptions};
use lru::LruCache;
use tokio::sync::Semaphore;

/// Size of a preview on screen, in points.
pub const SIZE: egui::Vec2 = egui::vec2(90.0, 130.0);
/// Images decoded at once.
const CONCURRENT: usize = 2;

/// One preview.
#[derive(Clone)]
pub enum Thumbnail {
    /// Being decoded.
    Loading,
    /// Ready to draw.
    Ready(TextureHandle),
    /// No such file, or not an image.
    Missing,
}

struct Decoded {
    generation: u64,
    path: PathBuf,
    image: Option<ColorImage>,
}

/// The previews, by path.
pub struct Thumbnails {
    cache: LruCache<PathBuf, Thumbnail>,
    /// Most pixels of a copy.
    pixels: (u32, u32),
    /// Changes when the files may have: what was being decoded is stale.
    generation: u64,
    tx: mpsc::Sender<Decoded>,
    rx: mpsc::Receiver<Decoded>,
    slots: Arc<Semaphore>,
}

impl Default for Thumbnails {
    /// Small copies, of twice the points for high density screens.
    fn default() -> Self {
        Thumbnails::new((180, 260), 200)
    }
}

impl Thumbnails {
    /// Copies that fit in `pixels`, of which the last `capacity` are kept.
    pub fn new(pixels: (u32, u32), capacity: usize) -> Thumbnails {
        let (tx, rx) = mpsc::channel();
        Thumbnails {
            cache: LruCache::new(NonZeroUsize::new(capacity).unwrap_or(NonZeroUsize::MIN)),
            pixels,
            generation: 0,
            tx,
            rx,
            slots: Arc::new(Semaphore::new(CONCURRENT)),
        }
    }

    /// Forgets everything. To call when a run may replace the files.
    pub fn clear(&mut self) {
        self.cache.clear();
        self.generation += 1;
    }

    /// Forgets the files that were not there, or not whole: they may have
    /// come since.
    pub fn forget_missing(&mut self) {
        let missing = |entry: (&PathBuf, &Thumbnail)| {
            matches!(entry.1, Thumbnail::Missing).then(|| entry.0.clone())
        };
        let missing: Vec<PathBuf> = self.cache.iter().filter_map(missing).collect();
        for path in missing {
            self.cache.pop(&path);
        }
    }

    /// Takes in the images decoded since the last frame.
    pub fn poll(&mut self, ctx: &egui::Context) {
        while let Ok(decoded) = self.rx.try_recv() {
            if decoded.generation != self.generation {
                continue;
            }
            let thumbnail = match decoded.image {
                Some(image) => Thumbnail::Ready(ctx.load_texture(
                    decoded.path.to_string_lossy(),
                    image,
                    TextureOptions::LINEAR,
                )),
                None => Thumbnail::Missing,
            };
            // Unless it was dropped from the cache in the meantime.
            if let Some(entry) = self.cache.peek_mut(&decoded.path) {
                *entry = thumbnail;
            }
        }
    }

    /// The preview of an image, which starts being decoded if needed.
    pub fn get(
        &mut self,
        ctx: &egui::Context,
        handle: &tokio::runtime::Handle,
        path: &Path,
    ) -> Thumbnail {
        if let Some(thumbnail) = self.cache.get(path) {
            return thumbnail.clone();
        }
        self.cache.put(path.to_path_buf(), Thumbnail::Loading);
        let (tx, slots, ctx) = (self.tx.clone(), self.slots.clone(), ctx.clone());
        let (generation, path, pixels) = (self.generation, path.to_path_buf(), self.pixels);
        handle.spawn(async move {
            let Ok(_slot) = slots.acquire().await else {
                return;
            };
            let _ = tokio::task::spawn_blocking(move || {
                let image = decode(&path, pixels);
                let _ = tx.send(Decoded {
                    generation,
                    path,
                    image,
                });
            })
            .await;
            ctx.request_repaint();
        });
        Thumbnail::Loading
    }
}

/// Reads an image and scales it down to fit in `pixels`.
fn decode(path: &Path, pixels: (u32, u32)) -> Option<ColorImage> {
    let image = image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?
        .decode()
        .inspect_err(|e| tracing::debug!(path = %path.display(), error = %e, "no preview"))
        .ok()?;
    // `thumbnail` would also enlarge it.
    let image = if image.width() > pixels.0 || image.height() > pixels.1 {
        image.thumbnail(pixels.0, pixels.1)
    } else {
        image
    }
    .into_rgb8();
    let size = [image.width() as usize, image.height() as usize];
    Some(ColorImage::from_rgb(size, image.as_raw()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_small_copies() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("f0001.jpg");
        image::RgbImage::new(1000, 1300).save(&path).unwrap();
        assert_eq!(decode(&path, (180, 260)).unwrap().resolution(), [180, 234]);
        assert_eq!(
            decode(&path, (4096, 4096)).unwrap().resolution(),
            [1000, 1300]
        );
        std::fs::write(&path, "not an image").unwrap();
        assert!(decode(&path, (180, 260)).is_none());
        assert!(decode(&dir.path().join("none.jpg"), (180, 260)).is_none());
    }

    #[test]
    fn loads_in_the_background() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let ctx = egui::Context::default();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("f0001.jpg");
        image::RgbImage::new(100, 130).save(&path).unwrap();
        let mut thumbs = Thumbnails::default();
        let load = |thumbs: &mut Thumbnails| {
            for _ in 0..500 {
                thumbs.poll(&ctx);
                match thumbs.get(&ctx, runtime.handle(), &path) {
                    Thumbnail::Loading => {
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                    done => return done,
                }
            }
            panic!("never decoded");
        };
        assert!(matches!(load(&mut thumbs), Thumbnail::Ready(_)));
        std::fs::remove_file(dir.path().join("f0001.jpg")).unwrap();
        assert!(matches!(load(&mut thumbs), Thumbnail::Ready(_)), "kept");
        thumbs.clear();
        assert!(matches!(load(&mut thumbs), Thumbnail::Missing));
    }
}
