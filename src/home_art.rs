//! Home's backdrop: one of the game's own illustrations, read from the
//! installed game. The launcher ships none of the game's art, so Home keeps
//! its plain background until DRH is installed, and again if a release moves
//! the file.

use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::thread;
use std::time::SystemTime;

use image::imageops::FilterType;
use image::{ImageReader, Limits, Rgb, RgbImage};
use slint::{ComponentHandle, Image, Rgb8Pixel, SharedPixelBuffer};

use crate::config::LauncherConfig;
use crate::diagnostics::{self, LogLevel};
use crate::{AppWindow, paths};

/// The scene the game frames its own window with, in two halves, each as
/// tall as the screen: a battle in silhouettes under a red sky, over dark
/// ground. Either is shown alone when the other is missing.
const ART_DIR: &str = "Resources/Art2D/background";
const ART_FILES: [&str; 2] = ["left.jpg", "right.jpg"];

/// The halves are 0.3 MiB each on disk: more than this is not those files.
const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_SIDE: u32 = 8192;

/// How tall the scene is made before Home's part is cut out of it, which is
/// then 900 pixels high. A scrim darkens it and Home's panel covers its
/// middle: at the files' 2160 pixels it would hold six times the memory for
/// what a taller window could barely tell apart.
const SCENE_HEIGHT: u32 = 1350;

/// The share of the left half the right one fades in over. The game puts
/// its window between the two, so their inner edges do not continue each
/// other: side by side they would meet on a line down the sky.
const OVERLAP_PERCENT: u32 = 14;

/// The files shown or being read, for a refresh to do nothing when they have
/// not changed: Home is refreshed far more often than the game is installed.
static SHOWN: Mutex<Option<Sources>> = Mutex::new(None);

#[derive(Clone, Debug, Eq, PartialEq)]
struct Source {
    path: PathBuf,
    len: u64,
    modified: Option<SystemTime>,
}

impl Source {
    fn of(path: PathBuf) -> Option<Self> {
        let metadata = fs::metadata(&path).ok()?;
        metadata.is_file().then(|| Self {
            path,
            len: metadata.len(),
            modified: metadata.modified().ok(),
        })
    }
}

/// The left half and the right one, as found.
type Sources = [Option<Source>; 2];

fn sources(game_dir: &Path) -> Option<Sources> {
    let found = ART_FILES.map(|file| Source::of(game_dir.join(ART_DIR).join(file)));
    found.iter().any(Option::is_some).then_some(found)
}

fn shown() -> std::sync::MutexGuard<'static, Option<Sources>> {
    SHOWN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Shows the installed game's illustration behind Home, or removes it when
/// the game no longer has it. The files are read and scaled on another
/// thread: Home shows its plain background meanwhile.
pub(crate) fn refresh(ui: &AppWindow, config: &LauncherConfig) {
    let install_dir = config.effective_install_dir();
    let sources = sources(&paths::game_dir(&install_dir));
    {
        let mut shown = shown();
        if *shown == sources {
            return;
        }
        *shown = sources.clone();
    }
    let Some(sources) = sources else {
        ui.set_home_art(Image::default());
        return;
    };

    let ui = ui.as_weak();
    thread::spawn(move || match load(&sources) {
        Ok(pixels) => {
            // Refused once the launcher is closing, when there is no Home
            // left to show it.
            let _ = slint::invoke_from_event_loop(move || {
                // Other files may have taken their place since.
                if shown().as_ref() == Some(&sources)
                    && let Some(ui) = ui.upgrade()
                {
                    ui.set_home_art(Image::from_rgb8(pixels));
                }
            });
        }
        Err(error) => {
            let _ = diagnostics::write(
                &install_dir,
                LogLevel::Warn,
                &format!("Home shows no illustration: {error}"),
            );
        }
    });
}

fn load(sources: &Sources) -> Result<SharedPixelBuffer<Rgb8Pixel>, String> {
    let [left, right] = sources;
    let left = left.as_ref().map(|source| read(&source.path)).transpose()?;
    let right = right
        .as_ref()
        .map(|source| read(&source.path))
        .transpose()?;
    let backdrop = frame(&match (left, right) {
        (Some(left), Some(right)) => join(&left, &right),
        (Some(half), None) | (None, Some(half)) => half,
        (None, None) => return Err("the game has none".to_string()),
    });
    Ok(SharedPixelBuffer::clone_from_slice(
        backdrop.as_raw(),
        backdrop.width(),
        backdrop.height(),
    ))
}

/// One half, no taller than `SCENE_HEIGHT`.
fn read(path: &Path) -> Result<RgbImage, String> {
    let failed =
        |error: &dyn std::fmt::Display| format!("could not read {}: {error}", path.display());
    let len = fs::metadata(path).map_err(|error| failed(&error))?.len();
    if len > MAX_FILE_BYTES {
        return Err(format!("{} is {len} bytes", path.display()));
    }
    let bytes = fs::read(path).map_err(|error| failed(&error))?;
    Ok(fit(decode(&bytes).map_err(|error| failed(&error))?))
}

fn decode(bytes: &[u8]) -> Result<RgbImage, image::ImageError> {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    reader.limits(limits);
    Ok(reader.decode()?.into_rgb8())
}

fn fit(image: RgbImage) -> RgbImage {
    let (width, height) = image.dimensions();
    if height <= SCENE_HEIGHT {
        return image;
    }
    let scaled = (u64::from(width) * u64::from(SCENE_HEIGHT) / u64::from(height)).max(1) as u32;
    image::imageops::resize(&image, scaled, SCENE_HEIGHT, FilterType::Triangle)
}

/// The part of the scene Home shows: two thirds of it each way, from the
/// middle of its width and from just under its top. Whole, the scene leaves
/// Home's panel over the fighters, between a strip of sky and dark ground;
/// closer, they stand under the panel and at its sides.
fn frame(scene: &RgbImage) -> RgbImage {
    let (width, height) = scene.dimensions();
    let (shown_width, shown_height) = ((width * 2 / 3).max(1), (height * 2 / 3).max(1));
    let left = (width - shown_width) / 2;
    let top = (height / 20).min(height - shown_height);
    image::imageops::crop_imm(scene, left, top, shown_width, shown_height).to_image()
}

/// The two halves side by side, the right one fading in over the left one's
/// inner edge. They are as tall as the shorter one.
fn join(left: &RgbImage, right: &RgbImage) -> RgbImage {
    let height = left.height().min(right.height());
    let overlap = (left.width() * OVERLAP_PERCENT / 100)
        .min(right.width())
        .max(1);
    let seam = left.width() - overlap;
    RgbImage::from_fn(seam + right.width(), height, |x, y| {
        if x < seam {
            return *left.get_pixel(x, y);
        }
        let from_right = right.get_pixel(x - seam, y);
        if x >= left.width() {
            return *from_right;
        }
        let from_left = left.get_pixel(x, y);
        // How much of the right half shows, out of `overlap * 2`: half a
        // step in at its first column, half a step short at its last.
        let weight = u64::from((x - seam) * 2 + 1);
        let whole = u64::from(overlap * 2);
        Rgb(std::array::from_fn(|channel| {
            let mixed = u64::from(from_left[channel]) * (whole - weight)
                + u64::from(from_right[channel]) * weight;
            ((mixed + whole / 2) / whole) as u8
        }))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(width: u32, height: u32, color: [u8; 3]) -> RgbImage {
        RgbImage::from_pixel(width, height, Rgb(color))
    }

    #[test]
    fn a_tall_half_is_scaled_and_a_short_one_kept() {
        assert_eq!(fit(plain(1800, 2700, [9, 9, 9])).dimensions(), (900, 1350));
        assert_eq!(fit(plain(300, 900, [9, 9, 9])).dimensions(), (300, 900));
        assert_eq!(fit(plain(1, 1, [9, 9, 9])).dimensions(), (1, 1));
    }

    #[test]
    fn the_right_half_fades_in_over_the_edge_of_the_left_one() {
        let joined = join(&plain(100, 10, [200, 0, 0]), &plain(50, 8, [0, 0, 100]));

        // 14 of the left half's 100 columns are shared.
        assert_eq!(joined.dimensions(), (136, 8));
        assert_eq!(joined.get_pixel(85, 0), &Rgb([200, 0, 0]));
        assert_eq!(joined.get_pixel(100, 7), &Rgb([0, 0, 100]));
        // From nearly all left to nearly all right, through an even mix.
        assert_eq!(joined.get_pixel(86, 0), &Rgb([193, 0, 4]));
        assert_eq!(joined.get_pixel(99, 0), &Rgb([7, 0, 96]));
        let [red, _, blue] = joined.get_pixel(93, 0).0;
        assert!((90..=110).contains(&red) && (45..=55).contains(&blue));
    }

    #[test]
    fn halves_narrower_than_the_overlap_still_join() {
        assert_eq!(
            join(&plain(1, 1, [1, 1, 1]), &plain(1, 1, [3, 3, 3])).dimensions(),
            (1, 1)
        );
        assert_eq!(
            join(&plain(100, 4, [1, 1, 1]), &plain(2, 4, [3, 3, 3])).dimensions(),
            (100, 4)
        );
    }

    #[test]
    fn home_shows_the_middle_of_the_scene_from_under_its_top() {
        // One color a column and a row, to tell where the part was cut.
        let scene = RgbImage::from_fn(300, 120, |x, y| Rgb([x as u8, y as u8, 0]));
        let shown = frame(&scene);

        assert_eq!(shown.dimensions(), (200, 80));
        assert_eq!(shown.get_pixel(0, 0), &Rgb([50, 6, 0]));
        assert_eq!(shown.get_pixel(199, 79), &Rgb([249, 85, 0]));
        assert_eq!(frame(&plain(1, 1, [9, 9, 9])).dimensions(), (1, 1));
    }

    #[test]
    fn refuses_what_is_not_a_picture() {
        assert!(decode(b"not a picture").is_err());
        assert!(decode(&[]).is_err());
    }

    #[test]
    fn shows_both_halves_or_the_one_there_is() {
        let dir = tempfile::tempdir().unwrap();
        let art = dir.path().join(ART_DIR);
        fs::create_dir_all(&art).unwrap();
        assert_eq!(sources(dir.path()), None);

        // A PNG under the game's name: the format is read from the file.
        plain(50, 30, [200, 0, 0])
            .save_with_format(art.join("right.jpg"), image::ImageFormat::Png)
            .unwrap();
        let found = sources(dir.path()).unwrap();
        assert!(found[0].is_none());
        let pixels = load(&found).unwrap();
        assert_eq!((pixels.width(), pixels.height()), (33, 20));

        plain(100, 30, [0, 0, 100])
            .save_with_format(art.join("left.jpg"), image::ImageFormat::Png)
            .unwrap();
        let pixels = load(&sources(dir.path()).unwrap()).unwrap();
        assert_eq!((pixels.width(), pixels.height()), (90, 20));
    }

    #[test]
    fn an_unreadable_half_shows_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let art = dir.path().join(ART_DIR);
        fs::create_dir_all(&art).unwrap();
        fs::write(art.join("left.jpg"), b"not a picture").unwrap();

        assert!(load(&sources(dir.path()).unwrap()).is_err());
    }

    #[test]
    fn a_source_is_a_file_and_changes_with_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("right.jpg");
        assert_eq!(Source::of(path.clone()), None);
        assert_eq!(Source::of(dir.path().to_path_buf()), None);

        fs::write(&path, b"one").unwrap();
        let first = Source::of(path.clone()).unwrap();
        fs::write(&path, b"longer").unwrap();
        assert_ne!(Source::of(path), Some(first));
    }
}
