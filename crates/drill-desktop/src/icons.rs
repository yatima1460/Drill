//! Asynchronous artwork for rows displayed by the native desktop views.
use drill_icons::EmbeddedIcon;
use std::cell::OnceCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc};

const QUEUE_SIZE: usize = 16;
// Each worker has its own cache, with at most 1 MiB of embedded pixels or
// 9 MiB of thumbnail pixels. Negative entries share the same entry limit.
const CACHE_SIZE: usize = 256;

pub(crate) enum IconResult<'a> {
    Pending,
    Ready(&'a [u8]),
    Fallback,
}

enum ArtworkKind {
    Embedded(EmbeddedIcon),
    Thumbnail,
}

impl ArtworkKind {
    fn decode(&self, path: &Path, current: impl Fn() -> bool) -> Option<Vec<u8>> {
        let (pixels, expected_size) = match self {
            Self::Embedded(icon) => (icon.decode(path, current), drill_icons::RGBA_BYTES),
            Self::Thumbnail => (
                drill_icons::decode_thumbnail(path, current),
                drill_icons::THUMBNAIL_BYTES,
            ),
        };
        pixels.filter(|pixels| pixels.len() == expected_size)
    }
}

struct Request {
    kind: ArtworkKind,
    generation: u64,
    path: PathBuf,
}

struct Response {
    request: Request,
    pixels: Option<Vec<u8>>,
}

struct Worker {
    requests: mpsc::SyncSender<Request>,
    responses: mpsc::Receiver<Response>,
}

impl Worker {
    fn start(name: &str, generation: Arc<AtomicU64>) -> Option<Self> {
        let (requests, jobs) = mpsc::sync_channel::<Request>(QUEUE_SIZE);
        let (completed, responses) = mpsc::sync_channel(QUEUE_SIZE);
        std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                for request in jobs {
                    let current = || generation.load(Ordering::Relaxed) == request.generation;
                    let pixels = request.kind.decode(&request.path, current);
                    // A completion also wakes a view that encountered a full queue,
                    // even when clear() cancelled every job in that queue.
                    if completed.send(Response { request, pixels }).is_err() {
                        break;
                    }
                }
            })
            .ok()?;
        Some(Self {
            requests,
            responses,
        })
    }
}

struct ArtworkCache {
    worker_name: &'static str,
    worker: OnceCell<Option<Worker>>,
    generation: Arc<AtomicU64>,
    pending: HashSet<PathBuf>,
    // Cache failed decodes as well, so repainting cannot repeatedly open a bad file.
    cache: HashMap<PathBuf, Option<Vec<u8>>>,
    insertion_order: VecDeque<PathBuf>,
}

impl ArtworkCache {
    fn new(worker_name: &'static str) -> Self {
        Self {
            worker_name,
            worker: OnceCell::new(),
            generation: Arc::new(AtomicU64::new(0)),
            pending: HashSet::new(),
            cache: HashMap::new(),
            insertion_order: VecDeque::new(),
        }
    }

    fn clear(&mut self) {
        self.generation.fetch_add(1, Ordering::Relaxed);
        self.pending.clear();
        self.cache.clear();
        self.insertion_order.clear();
    }

    fn request(&mut self, path: &Path, kind: ArtworkKind) -> IconResult<'_> {
        if let Some(cached) = self.cache.get(path) {
            return match cached {
                Some(pixels) => IconResult::Ready(pixels),
                None => IconResult::Fallback,
            };
        }
        if self.pending.contains(path) {
            return IconResult::Pending;
        }
        let Some(worker) = self
            .worker
            .get_or_init(|| Worker::start(self.worker_name, Arc::clone(&self.generation)))
        else {
            return IconResult::Fallback;
        };
        let request = Request {
            kind,
            generation: self.generation.load(Ordering::Relaxed),
            path: path.to_owned(),
        };
        match worker.requests.try_send(request) {
            Ok(()) => {
                self.pending.insert(path.to_owned());
                IconResult::Pending
            }
            Err(mpsc::TrySendError::Full(_)) => IconResult::Pending,
            Err(mpsc::TrySendError::Disconnected(_)) => IconResult::Fallback,
        }
    }

    /// Called by the UI timer. Completions for a previous search never remove
    /// a current request, even if both searches found the same path.
    fn poll(&mut self) -> bool {
        let Some(Some(worker)) = self.worker.get() else {
            return false;
        };
        let mut changed = false;
        loop {
            match worker.responses.try_recv() {
                Ok(Response { request, pixels }) => {
                    changed = true;
                    if request.generation != self.generation.load(Ordering::Relaxed) {
                        continue;
                    }
                    self.pending.remove(&request.path);
                    if self.cache.len() == CACHE_SIZE {
                        let oldest = self.insertion_order.pop_front().expect("cached artwork");
                        self.cache.remove(&oldest);
                    }
                    self.insertion_order.push_back(request.path.clone());
                    self.cache.insert(request.path, pixels);
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    changed |= !self.pending.is_empty();
                    self.pending.clear();
                    self.worker = OnceCell::from(None);
                    break;
                }
            }
        }
        changed
    }
}

impl Drop for ArtworkCache {
    fn drop(&mut self) {
        // Releasing the channels also wakes a worker waiting to send or receive.
        self.generation.fetch_add(1, Ordering::Relaxed);
    }
}

pub(crate) struct Artwork {
    embedded: ArtworkCache,
    thumbnails: ArtworkCache,
    enabled: (bool, bool),
}

impl Artwork {
    pub(crate) fn new() -> Self {
        Self {
            embedded: ArtworkCache::new("Drill icons"),
            thumbnails: ArtworkCache::new("Drill thumbnails"),
            enabled: (true, true),
        }
    }

    pub(crate) fn clear(&mut self) {
        self.embedded.clear();
        self.thumbnails.clear();
    }

    pub(crate) fn embedded_icon(
        &mut self,
        path: &Path,
        directory: bool,
        exe: bool,
        appimage: bool,
    ) -> IconResult<'_> {
        if self.enabled != (exe, appimage) {
            self.enabled = (exe, appimage);
            self.embedded.clear();
        }
        let kind = match EmbeddedIcon::for_entry(path, directory) {
            Some(kind @ EmbeddedIcon::Exe) if exe => kind,
            Some(kind @ EmbeddedIcon::AppImage) if appimage => kind,
            Some(kind @ EmbeddedIcon::AppBundle) => kind,
            _ => return IconResult::Fallback,
        };
        self.embedded.request(path, ArtworkKind::Embedded(kind))
    }

    pub(crate) fn thumbnail(&mut self, path: &Path, directory: bool) -> IconResult<'_> {
        if !drill_icons::supports_thumbnail(path, directory) {
            return IconResult::Fallback;
        }
        self.thumbnails.request(path, ArtworkKind::Thumbnail)
    }

    pub(crate) fn poll(&mut self) -> bool {
        let icons_changed = self.embedded.poll();
        let thumbnails_changed = self.thumbnails.poll();
        icons_changed || thumbnails_changed
    }
}

#[cfg(test)]
#[path = "../../../tests/native_ui/bundle_fixture.rs"]
mod bundle_fixture;

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn ignores_unrelated_extensions_and_disabled_formats() {
        let mut icons = Artwork::new();
        for (path, directory, exe, appimage) in [
            ("photo.ExE.txt", false, true, true),
            ("Journal.app", false, true, true),
            ("folder.exe", true, true, true),
            ("ordinary", true, true, true),
            ("folder.AppImage.txt", false, true, true),
            ("Program.eXe", false, false, true),
            ("Program.aPpImAgE", false, true, false),
        ] {
            assert!(matches!(
                icons.embedded_icon(Path::new(path), directory, exe, appimage),
                IconResult::Fallback
            ));
        }
        assert!(icons.embedded.worker.get().is_none());
    }

    #[test]
    fn worker_serves_files_and_bundle_icons_and_caches_failures() {
        let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .unwrap();
        let temp = crate::test_directory::private_temp_dir();
        let bundles = super::bundle_fixture::stage(temp.path());
        let mut icons = Artwork::new();
        for (path, directory, valid) in [
            (
                workspace.join("tools/exe-icon-wasm/tests/fixtures/icon-pe32.exe"),
                false,
                true,
            ),
            (
                workspace.join("tools/appimage-icon-wasm/tests/fixtures/linked-png.AppImage"),
                false,
                true,
            ),
            (
                workspace.join("tools/appimage-icon-wasm/tests/fixtures/cyclic.AppImage"),
                false,
                false,
            ),
            (bundles.join("Jade.app"), true, true),
            (bundles.join("Missing.app"), true, false),
        ] {
            // Bundle artwork is independent of the PE and AppImage preferences.
            let (exe, appimage) = (!directory, !directory);
            assert!(matches!(
                icons.embedded_icon(&path, directory, exe, appimage),
                IconResult::Pending
            ));
            let deadline = Instant::now() + Duration::from_secs(10);
            while !icons.poll() {
                assert!(Instant::now() < deadline, "icon worker did not respond");
                std::thread::sleep(Duration::from_millis(1));
            }
            match icons.embedded_icon(&path, directory, exe, appimage) {
                IconResult::Ready(pixels) => {
                    assert!(valid);
                    assert_eq!(pixels.len(), drill_icons::RGBA_BYTES);
                    assert_eq!(&pixels[..4], &[0, 255, 0, 255]);
                }
                IconResult::Fallback => assert!(!valid),
                IconResult::Pending => panic!("completed request was submitted again"),
            }
        }
    }

    #[test]
    fn stale_completion_cannot_overwrite_reissued_request() {
        let (requests, jobs) = mpsc::sync_channel(1);
        let (completed, responses) = mpsc::sync_channel(1);
        let mut icons = Artwork::new();
        icons.embedded.worker = OnceCell::from(Some(Worker {
            requests,
            responses,
        }));
        let path = Path::new("program.exe");
        icons.embedded_icon(path, false, true, true);
        icons.embedded_icon(Path::new("other.exe"), false, true, true);
        assert_eq!(
            icons.embedded.pending.len(),
            1,
            "full queues must allow a later retry"
        );
        let old = jobs.try_recv().unwrap();
        icons.clear();
        icons.embedded_icon(path, false, true, true);
        completed
            .send(Response {
                request: old,
                pixels: None,
            })
            .unwrap();
        assert!(icons.poll(), "queue space is now available");
        assert!(matches!(
            icons.embedded_icon(path, false, true, true),
            IconResult::Pending
        ));
        let current = jobs.try_recv().unwrap();
        assert!(jobs.try_recv().is_err(), "no duplicate work");
        completed
            .send(Response {
                request: current,
                pixels: Some(vec![42; drill_icons::RGBA_BYTES]),
            })
            .unwrap();
        assert!(icons.poll());
        assert!(
            matches!(icons.embedded_icon(path, false, true, true), IconResult::Ready(p) if p[0] == 42)
        );
        assert!(matches!(
            icons.embedded_icon(path, false, false, true),
            IconResult::Fallback
        ));
        assert!(icons.embedded.cache.is_empty());
    }

    #[test]
    fn thumbnail_work_is_independent_of_embedded_settings_and_cancels_on_clear() {
        let (requests, jobs) = mpsc::sync_channel(1);
        let (completed, responses) = mpsc::sync_channel(1);
        let mut artwork = Artwork::new();
        artwork.thumbnails.worker = OnceCell::from(Some(Worker {
            requests,
            responses,
        }));
        let path = Path::new("photo.PNG");
        assert!(matches!(
            artwork.thumbnail(path, false),
            IconResult::Pending
        ));
        let old = jobs.try_recv().unwrap();
        artwork.embedded_icon(Path::new("program.exe"), false, false, false);
        assert!(matches!(
            artwork.thumbnail(path, false),
            IconResult::Pending
        ));
        assert!(jobs.try_recv().is_err());
        assert_eq!(
            old.generation,
            artwork.thumbnails.generation.load(Ordering::Relaxed)
        );

        artwork.clear();
        assert!(matches!(
            artwork.thumbnail(path, false),
            IconResult::Pending
        ));
        completed
            .send(Response {
                request: old,
                pixels: Some(vec![22; drill_icons::THUMBNAIL_BYTES]),
            })
            .unwrap();
        assert!(artwork.poll());
        assert!(matches!(
            artwork.thumbnail(path, false),
            IconResult::Pending
        ));
        let current = jobs.try_recv().unwrap();
        assert!(jobs.try_recv().is_err());
        completed
            .send(Response {
                request: current,
                pixels: Some(vec![42; drill_icons::THUMBNAIL_BYTES]),
            })
            .unwrap();
        assert!(artwork.poll());
        artwork.embedded_icon(Path::new("program.exe"), false, false, true);
        assert!(
            matches!(artwork.thumbnail(path, false), IconResult::Ready(pixels) if pixels[0] == 42)
        );
    }

    #[test]
    fn thumbnail_cache_bounds_pixels_and_evicts_oldest_entry() {
        let (requests, jobs) = mpsc::sync_channel(1);
        let (completed, responses) = mpsc::sync_channel(1);
        let mut artwork = Artwork::new();
        artwork.thumbnails.worker = OnceCell::from(Some(Worker {
            requests,
            responses,
        }));
        for index in 0..=CACHE_SIZE {
            let path = PathBuf::from(format!("{index}.jpg"));
            assert!(matches!(
                artwork.thumbnail(&path, false),
                IconResult::Pending
            ));
            completed
                .send(Response {
                    request: jobs.try_recv().unwrap(),
                    pixels: Some(vec![42; drill_icons::THUMBNAIL_BYTES]),
                })
                .unwrap();
            assert!(artwork.poll());
        }
        assert_eq!(artwork.thumbnails.cache.len(), CACHE_SIZE);
        assert!(matches!(
            artwork.thumbnail(Path::new("0.jpg"), false),
            IconResult::Pending
        ));
        assert!(matches!(
            artwork.thumbnail(Path::new("1.jpg"), false),
            IconResult::Ready(_)
        ));
        assert!(artwork.embedded.worker.get().is_none());
    }
}
