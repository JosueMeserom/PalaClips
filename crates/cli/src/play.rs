use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail, ensure};
use crossbeam_channel::{Receiver, RecvTimeoutError, unbounded};
use palaclips_engine::player::{Event, Player};
use serde_json::{Value, json};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyWindow, GetClientRect, IsWindow, WS_EX_NOACTIVATE, WS_EX_TOPMOST, WS_OVERLAPPEDWINDOW,
    WS_POPUP,
};

use crate::probe_av::{create_window, pump_messages};
use crate::probe_mf::private_mb;

const TICK: Duration = Duration::from_millis(10);
const MEMORY_PERIOD: Duration = Duration::from_secs(1);
const PATIENCE: Duration = Duration::from_secs(30);
const SEEK_STRIDE: f64 = 0.618_034;

#[derive(Debug, clap::Args)]
pub struct PlayArgs {
    #[arg(help = "Vidéo à lire")]
    file: PathBuf,
    #[arg(long, default_value_t = 0.0, help = "Position de départ en secondes")]
    start: f64,
    #[arg(long, help = "Arrête la lecture après ce nombre de secondes")]
    seconds: Option<f64>,
    #[arg(
        long,
        value_delimiter = ',',
        default_value = "1",
        help = "Gain de chaque piste, dans l'ordre (0 = coupée)"
    )]
    gains: Vec<f32>,
    #[arg(
        long,
        default_value_t = 0,
        help = "Mesure ce nombre de déplacements répartis dans la vidéo avant de lire"
    )]
    seeks: u32,
    #[arg(long, default_value_t = 1280)]
    width: i32,
    #[arg(long, default_value_t = 720)]
    height: i32,
    #[arg(
        long,
        help = "Couvre l'écran principal, au premier plan mais sans prendre le clavier"
    )]
    fullscreen: bool,
}

struct Session {
    window: HWND,
    size: RECT,
    player: Player,
    events: Receiver<Event>,
    opened_at: Instant,
    private_mb: Vec<f64>,
    audible: bool,
}

impl Session {
    fn next_event(&mut self, at_most: Duration) -> Result<Option<Event>> {
        pump_messages();
        let mut size = RECT::default();
        // SAFETY: the window was created on this thread and the out-pointer is valid.
        let open = unsafe {
            IsWindow(Some(self.window)).as_bool() && GetClientRect(self.window, &mut size).is_ok()
        };
        if !open {
            bail!("fenêtre fermée");
        }
        if size != self.size {
            self.size = size;
            self.player.redraw();
        }
        if self.opened_at.elapsed() >= MEMORY_PERIOD * self.private_mb.len() as u32 {
            self.private_mb.push(private_mb()?);
        }
        match self.events.recv_timeout(at_most.min(TICK)) {
            Ok(Event::Failed(error)) => Err(error.into()),
            Ok(event) => {
                if let Event::Audible(audible) = event {
                    self.audible = audible;
                }
                Ok(Some(event))
            }
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => bail!("lecteur arrêté"),
        }
    }

    fn expect<T>(&mut self, pick: impl Fn(Event) -> Option<T>) -> Result<(T, f64)> {
        let asked = Instant::now();
        while asked.elapsed() < PATIENCE {
            if let Some(found) = self.next_event(TICK)?.and_then(&pick) {
                return Ok((found, asked.elapsed().as_secs_f64() * 1_000.0));
            }
        }
        Err(anyhow!("le lecteur ne répond pas"))
    }

    fn shown(&mut self) -> Result<(f64, f64)> {
        self.expect(|event| match event {
            Event::Shown { at_secs } => Some(at_secs),
            _ => None,
        })
    }

    fn measure_seeks(&mut self, count: u32, duration: f64) -> Result<Value> {
        ensure!(duration > 0.0, "durée du clip inconnue");
        let mut times = Vec::new();
        let mut worst_gap = 0.0f64;
        for index in 1..=count {
            let target = (f64::from(index) * SEEK_STRIDE).fract() * duration;
            self.player.seek(target);
            let (at, took) = self.shown()?;
            worst_gap = worst_gap.max((target - at).abs());
            times.push(took);
        }
        times.sort_by(f64::total_cmp);
        let rank = |share: f64| times[((times.len() - 1) as f64 * share).round() as usize];
        Ok(json!({
            "count": times.len(),
            "median_ms": rounded(rank(0.5)),
            "p95_ms": rounded(rank(0.95)),
            "max_ms": rounded(rank(1.0)),
            "worst_gap_ms": rounded(worst_gap * 1_000.0),
        }))
    }

    fn play(&mut self, seconds: Option<f64>) -> Result<Value> {
        let from = self.player.position_secs();
        let started = Instant::now();
        self.player.play();
        let mut ended = false;
        while !ended && seconds.is_none_or(|most| started.elapsed().as_secs_f64() < most) {
            ended = matches!(self.next_event(TICK)?, Some(Event::Ended));
        }
        let played = self.player.position_secs() - from;
        let elapsed = started.elapsed().as_secs_f64();
        self.player.pause();
        Ok(json!({
            "ended": ended,
            "played_s": rounded(played),
            "elapsed_s": rounded(elapsed),
        }))
    }
}

pub fn play(args: &PlayArgs) -> Result<()> {
    // SAFETY: plain process-wide setting, done before any window exists.
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)? };
    let window = if args.fullscreen {
        create_window(WS_EX_NOACTIVATE | WS_EX_TOPMOST, WS_POPUP, None)?
    } else {
        create_window(
            WS_EX_NOACTIVATE,
            WS_OVERLAPPEDWINDOW,
            Some((80, 80, args.width, args.height)),
        )?
    };
    let report = report(args, window);
    // SAFETY: the window was created on this thread; the player that drew in it is gone.
    unsafe {
        if IsWindow(Some(window)).as_bool() {
            DestroyWindow(window)?;
        }
    }
    println!("{}", serde_json::to_string_pretty(&report?)?);
    Ok(())
}

fn report(args: &PlayArgs, window: HWND) -> Result<Value> {
    let before_mb = private_mb()?;
    let (sender, events) = unbounded();
    let opened_at = Instant::now();
    let player = Player::open(&args.file, window, &args.gains, args.start, move |event| {
        let _ = sender.send(event);
    })?;
    let mut session = Session {
        window,
        size: RECT::default(),
        player,
        events,
        opened_at,
        private_mb: Vec::new(),
        audible: true,
    };
    let ((duration, tracks), opened_ms) = session.expect(|event| match event {
        Event::Opened {
            duration_secs,
            tracks,
        } => Some((duration_secs, tracks)),
        _ => None,
    })?;
    let (_, image_ms) = session.shown()?;
    let seeks = (args.seeks > 0)
        .then(|| session.measure_seeks(args.seeks, duration))
        .transpose()?;
    if seeks.is_some() {
        session.player.seek(args.start);
        session.shown()?;
    }
    let playback = session.play(args.seconds)?;
    let memory = &session.private_mb;
    let half = memory.len() / 2;
    let highest = |part: &[f64]| part.iter().copied().max_by(f64::total_cmp).map(rounded);
    let stats = session.player.stats();
    Ok(json!({
        "duration_s": rounded(duration),
        "tracks": tracks,
        "opened_ms": rounded(opened_ms),
        "first_image_ms": rounded(opened_ms + image_ms),
        "images": {
            "shown": stats.shown,
            "skipped": stats.skipped,
            "on_graphics_card": stats.on_graphics_card,
        },
        "audible": session.audible,
        "seeks": seeks,
        "playback": playback,
        "private_mb": {
            "before": rounded(before_mb),
            "highest_first_half": highest(&memory[..half]),
            "highest_second_half": highest(&memory[half..]),
            "last": memory.last().copied().map(rounded),
        },
    }))
}

fn rounded(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}
