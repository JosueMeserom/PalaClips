#![cfg_attr(feature = "texture", allow(dead_code, unused_imports))]

mod surface;
#[cfg(feature = "texture")]
mod texture;
mod video;

use std::cell::{Cell, RefCell};
use std::io::BufRead;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use slint::{
    ComponentHandle, Image, Model, ModelNotify, ModelRc, ModelTracker, SharedPixelBuffer, VecModel,
};

use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

#[allow(
    missing_debug_implementations,
    clippy::all,
    clippy::todo,
    clippy::unwrap_used,
    clippy::too_many_lines
)]
mod ui {
    slint::include_modules!();
}
use ui::{Card, MainWindow};

thread_local! {
    static PLAYER: RefCell<Option<video::Player>> = const { RefCell::new(None) };
    static SCROLL: slint::Timer = slint::Timer::default();
}

fn handle_of(window: &MainWindow) -> Option<HWND> {
    let handle = window.window().window_handle();
    match handle.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(HWND(handle.hwnd.get() as *mut _)),
        _ => None,
    }
}

fn has_focus(window: &MainWindow) -> bool {
    // SAFETY: GetForegroundWindow has no preconditions.
    handle_of(window) == Some(unsafe { GetForegroundWindow() })
}

fn play(window: &MainWindow, file: &str) {
    stop_video();
    window.set_page(3);
    #[cfg(feature = "texture")]
    match texture::play(window, file.to_owned()) {
        Some(player) => PLAYER.set(Some(player)),
        None => println!("video: no Direct3D 12 device"),
    }
    #[cfg(not(feature = "texture"))]
    play_in_window(window, file);
}

#[cfg(not(feature = "texture"))]
fn play_in_window(window: &MainWindow, file: &str) {
    let scale = window.window().scale_factor();
    let pixels = |value: f32| (value * scale).round() as i32;
    let area = RECT {
        left: pixels(224.0),
        top: pixels(24.0),
        right: pixels(224.0 + 944.0),
        bottom: pixels(24.0 + 531.0),
    };
    let Some(parent) = handle_of(window) else {
        println!("video: no window handle");
        return;
    };
    match surface::create_child(parent, area) {
        Ok(child) => PLAYER.set(Some(video::Player::in_window(child, file.to_owned()))),
        Err(error) => println!("video: error {error}"),
    }
}

fn report(result: Result<(), slint::PlatformError>) {
    if let Err(error) = result {
        println!("window: error {error}");
    }
}

fn stop_video() {
    drop(PLAYER.take());
}

const ROW_HEIGHT: f32 = 184.0;
const SCROLL_STEP: f32 = 92.0;

fn scroll_to_end(window: &MainWindow) {
    let weak = window.as_weak();
    SCROLL.with(|timer| {
        timer.start(
            slint::TimerMode::Repeated,
            Duration::from_millis(16),
            move || {
                let Some(window) = weak.upgrade() else { return };
                let height = window.window().size().height as f32 / window.window().scale_factor();
                let end = height - window.get_rows().row_count() as f32 * ROW_HEIGHT;
                let next = (window.get_gallery_y() - SCROLL_STEP).max(end);
                window.set_gallery_y(next);
                if next <= end {
                    println!("scroll: bottom reached at {next}");
                    SCROLL.with(slint::Timer::stop);
                }
            },
        );
    });
}

const COLUMNS: usize = 4;
const THUMBNAIL: (u32, u32) = (240, 135);

struct ClipRows {
    files: Vec<PathBuf>,
    count: usize,
    decoded: Cell<usize>,
    notify: ModelNotify,
}

impl ClipRows {
    fn thumbnail(&self, index: usize) -> Image {
        let Some(file) = self.files.get(index % self.files.len().max(1)) else {
            return Image::default();
        };
        self.decoded.set(self.decoded.get() + 1);
        let Ok(picture) = image::open(file) else {
            return Image::default();
        };
        let small = picture.thumbnail(THUMBNAIL.0, THUMBNAIL.1).into_rgb8();
        Image::from_rgb8(SharedPixelBuffer::clone_from_slice(
            &small,
            small.width(),
            small.height(),
        ))
    }
}

impl Model for ClipRows {
    type Data = ModelRc<Card>;

    fn row_count(&self) -> usize {
        self.count.div_ceil(COLUMNS)
    }

    fn row_data(&self, row: usize) -> Option<Self::Data> {
        let first = row * COLUMNS;
        (first < self.count).then(|| {
            let cards: Vec<Card> = (first..self.count.min(first + COLUMNS))
                .map(|index| Card {
                    title: format!("Clip {}", index + 1).into(),
                    thumbnail: self.thumbnail(index),
                })
                .collect();
            ModelRc::new(VecModel::from(cards))
        })
    }

    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.notify
    }
}

fn listen(window: &MainWindow) {
    let weak = window.as_weak();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            let weak = weak.clone();
            let handled = slint::invoke_from_event_loop(move || {
                let Some(window) = weak.upgrade() else { return };
                let line = line.trim();
                if let Some(file) = line.strip_prefix("play ") {
                    return play(&window, file);
                }
                stop_video();
                match line {
                    "state" => window.set_page(0),
                    "gallery" => window.set_page(1),
                    "about" => window.set_page(2),
                    "scroll" => scroll_to_end(&window),
                    "stop" => window.set_page(1),
                    "close" => report(window.hide()),
                    "open" => report(window.show()),
                    "quit" => {
                        slint::quit_event_loop().ok();
                    }
                    other => eprintln!("commande inconnue : {other}"),
                }
            });
            if handled.is_err() {
                break;
            }
        }
    });
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut arguments = std::env::args().skip(1);
    let folder = arguments.next();
    let files = folder
        .map(std::fs::read_dir)
        .transpose()?
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.extension().is_some_and(|extension| extension == "jpg"))
        .collect();
    let rows = Rc::new(ClipRows {
        files,
        count: 500,
        decoded: Cell::new(0),
        notify: ModelNotify::default(),
    });

    #[cfg(feature = "texture")]
    texture::select_renderer()?;
    let window = MainWindow::new()?;
    #[cfg(feature = "texture")]
    texture::watch_device(&window)?;
    window.set_rows(ModelRc::from(
        rows.clone() as Rc<dyn Model<Data = ModelRc<Card>>>
    ));
    let tracks = ["Mix complet", "Micro", "Jeu", "Discord"].map(slint::SharedString::from);
    let levels = Rc::new(VecModel::from(vec![0.0f32; tracks.len()]));
    window.set_tracks(ModelRc::new(VecModel::from(tracks.to_vec())));
    window.set_levels(ModelRc::from(levels.clone()));

    let timer = slint::Timer::default();
    let step = Cell::new(0.0f32);
    let tick = Cell::new(0u32);
    let meters = window.as_weak();
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(50),
        move || {
            let Some(window) = meters.upgrade() else {
                return;
            };
            tick.set(tick.get() + 1);
            if !window.window().is_visible() {
                return;
            }
            let idle = !has_focus(&window) && tick.get().is_multiple_of(2);
            if window.get_page() != 0 || idle {
                return;
            }
            step.set(step.get() + 0.1);
            for index in 0..levels.row_count() {
                levels.set_row_data(index, (step.get() + index as f32).sin().abs());
            }
        },
    );

    listen(&window);
    window.show()?;
    slint::run_event_loop_until_quit()?;
    println!("miniatures décodées : {}", rows.decoded.get());
    Ok(())
}
