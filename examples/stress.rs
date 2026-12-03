//! Stress test — `InstancedText` vs Bevy's own `Text`, side by side.
//!
//! Two panes fill the window:
//!
//! * left: the library's own Rust sources (repeated up to `STRESS_LINES`
//!   lines), syntax highlighted by a small hand-written tokenizer and scrolled
//!   continuously;
//! * right: a fake game-engine log stream that appends a few hundred lines per
//!   frame and follows the bottom, with a capped history.
//!
//! `Space` switches both panes between two implementations of the same
//! content:
//!
//! 1. `InstancedText<String>` (a `TextContent` with O(1) line access, see below) with per-line colored runs (`LineStyles`). Only
//!    the rows near the viewport are styled; the layout and draw cost is
//!    proportional to what is on screen.
//! 2. Bevy's `Text` with one `TextSpan` child entity per colored run, inside a
//!    scrollable `Node`. This is Bevy's normal way to color text: the whole
//!    block is shaped and laid out as one piece of text.
//!
//! `+` / `-` change the log append rate.
//!
//! Environment variables:
//!
//! * `STRESS_LINES` — code pane lines (default 10000)
//! * `STRESS_BEVY_LINES` — cap on lines in either pane in Bevy `Text` mode
//!   (default: no cap, same content as the instanced mode)
//! * `STRESS_LOG_RATE` — log lines appended per frame (default 300)
//! * `STRESS_LOG_CAP` — log history in lines (default 200000); the oldest 12.5 percent
//!   is dropped in one chunk whenever the history overshoots the cap
//! * `STRESS_START_BEVY=1` — start in the Bevy `Text` mode
//! * `STRESS_BENCH=1` — headless-ish benchmark: print a markdown table and exit.
//!   `STRESS_BENCH_SIZES` (comma separated, default `1000,10000,100000,1000000`),
//!   `STRESS_BENCH_BEVY_MAX` (largest size run in Bevy mode, default 10000)
//! * `STRESS_RECORD=dir` — capture one screenshot (Bevy screenshot API) per frame
//!   for 4 s of each mode into `dir`, then exit. The app clock advances exactly
//!   1/60 s per captured frame; the status bar shows the frame time measured in an
//!   uncaptured 2 s run, labelled `(measured)`
//!
//! Run with:
//!   cargo run --release -p examples --example stress

#![expect(
    clippy::type_complexity,
    reason = "ECS query tuples with disjoint filters"
)]

use std::collections::VecDeque;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use bevy::diagnostic::{DiagnosticsStore, FrameTimeDiagnosticsPlugin};
use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use bevy::render::view::screenshot::{Screenshot, ScreenshotCaptured};
use bevy::tasks::AsyncComputeTaskPool;
use bevy::text::LineHeight;
use bevy::time::TimeUpdateStrategy;
use bevy::window::{PresentMode, WindowResolution};
use bevy_instanced_text::prelude::*;

const FONT_SIZE: f32 = 13.0;
const LINE_HEIGHT: f32 = 17.0;
const SCROLL_SPEED: f32 = 520.0;
const RATE_STEPS: &[usize] = &[0, 10, 30, 100, 300, 1000, 3000];

// ---------------------------------------------------------------------------
// Configuration
// ---------------------------------------------------------------------------

#[derive(Resource, Clone)]
struct Config {
    code_lines: usize,
    bevy_lines: usize,
    log_cap: usize,
    log_rate: usize,
    bench: bool,
    record: Option<PathBuf>,
}

fn env_usize(name: &str) -> Option<usize> {
    std::env::var(name).ok()?.trim().parse().ok()
}

fn env_flag(name: &str) -> bool {
    std::env::var(name).is_ok_and(|v| !v.is_empty() && v != "0")
}

impl Config {
    fn from_env() -> Self {
        let code_lines = env_usize("STRESS_LINES").unwrap_or(100_000);
        Self {
            code_lines,
            bevy_lines: env_usize("STRESS_BEVY_LINES").unwrap_or(usize::MAX),
            log_cap: env_usize("STRESS_LOG_CAP").unwrap_or(200_000),
            log_rate: env_usize("STRESS_LOG_RATE").unwrap_or(300),
            bench: env_flag("STRESS_BENCH"),
            record: std::env::var_os("STRESS_RECORD")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from),
        }
    }

    fn code_lines_for(&self, mode: Mode) -> usize {
        match mode {
            Mode::Instanced => self.code_lines,
            Mode::BevyText => self.code_lines.min(self.bevy_lines),
        }
    }

    fn log_cap_for(&self, mode: Mode) -> usize {
        match mode {
            Mode::Instanced => self.log_cap,
            Mode::BevyText => self.log_cap.min(self.bevy_lines),
        }
    }
}

#[derive(Resource, Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    Instanced,
    BevyText,
}

impl Mode {
    fn label(self) -> &'static str {
        match self {
            Mode::Instanced => "InstancedText",
            Mode::BevyText => "Bevy Text",
        }
    }

    fn toggled(self) -> Self {
        match self {
            Mode::Instanced => Mode::BevyText,
            Mode::BevyText => Mode::Instanced,
        }
    }
}

// ---------------------------------------------------------------------------
// Palette (One Dark-like)
// ---------------------------------------------------------------------------

fn hex(rgb: u32) -> Color {
    Color::srgb_u8((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

mod pal {
    pub const BG: u32 = 0x14161b;
    pub const PANE: u32 = 0x1b1e25;
    pub const HEADER: u32 = 0x21252d;
    pub const BORDER: u32 = 0x2c313c;
    pub const BAR: u32 = 0x101216;
    pub const TEXT: u32 = 0xabb2bf;
    pub const BRIGHT: u32 = 0xdfe3ea;
    pub const DIM: u32 = 0x5c6370;
    pub const GUTTER: u32 = 0x4b5263;
    pub const KEYWORD: u32 = 0xc678dd;
    pub const TYPE: u32 = 0xe5c07b;
    pub const FUNC: u32 = 0x61afef;
    pub const STRING: u32 = 0x98c379;
    pub const NUMBER: u32 = 0xd19a66;
    pub const COMMENT: u32 = 0x5c6370;
    pub const DOC: u32 = 0x7d8798;
    pub const MACRO: u32 = 0x56b6c2;
    pub const ATTR: u32 = 0xe06c75;
    pub const LIFETIME: u32 = 0xe5836b;
    pub const INFO: u32 = 0x98c379;
    pub const WARN: u32 = 0xe5c07b;
    pub const ERROR: u32 = 0xe06c75;
    pub const DEBUG: u32 = 0x61afef;
    pub const MODULE: u32 = 0x56b6c2;
    pub const QUOTE: u32 = 0x98c379;
    pub const CODE: u32 = 0xc678dd;
}

// ---------------------------------------------------------------------------
// Rust tokenizer
// ---------------------------------------------------------------------------

/// One colored segment of a line: `(end byte offset, color)`.
type Run = (u32, Color);

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Carry {
    #[default]
    None,
    Block(u32),
    Str,
    Raw(u8),
}

const KEYWORDS: &[&str] = &[
    "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern",
    "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub",
    "ref", "return", "self", "Self", "static", "struct", "super", "trait", "true", "type",
    "unsafe", "use", "where", "while",
];

const PRIMITIVES: &[&str] = &[
    "u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16", "i32", "i64", "i128", "isize", "f32",
    "f64", "bool", "char", "str",
];

struct RunBuilder {
    runs: Vec<Run>,
}

impl RunBuilder {
    fn push(&mut self, end: usize, color: u32) {
        let color = hex(color);
        if let Some(last) = self.runs.last_mut() {
            if last.1 == color {
                last.0 = end as u32;
                return;
            }
            if last.0 as usize >= end {
                return;
            }
        }
        self.runs.push((end as u32, color));
    }
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

fn is_ident(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Scan the body of a string literal starting at `i`; returns the index after
/// the closing quote, or `None` if the line ends first.
fn scan_string(b: &[u8], mut i: usize) -> Option<usize> {
    while i < b.len() {
        match b[i] {
            b'\\' => i += 2,
            b'"' => return Some(i + 1),
            _ => i += 1,
        }
    }
    None
}

fn scan_raw(b: &[u8], mut i: usize, hashes: u8) -> Option<usize> {
    while i < b.len() {
        if b[i] == b'"' && (0..hashes as usize).all(|k| b.get(i + 1 + k) == Some(&b'#')) {
            return Some(i + 1 + hashes as usize);
        }
        i += 1;
    }
    None
}

/// Tokenize one line of Rust into colored runs that exactly cover it.
fn highlight_rust(line: &str, carry: &mut Carry) -> Vec<Run> {
    let b = line.as_bytes();
    let mut out = RunBuilder { runs: Vec::new() };
    let mut i = 0;

    // Continue a construct that started on an earlier line.
    match *carry {
        Carry::None => {}
        Carry::Block(mut depth) => {
            while i < b.len() && depth > 0 {
                if b[i..].starts_with(b"*/") {
                    depth -= 1;
                    i += 2;
                } else if b[i..].starts_with(b"/*") {
                    depth += 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            *carry = if depth > 0 {
                Carry::Block(depth)
            } else {
                Carry::None
            };
            out.push(i, pal::COMMENT);
        }
        Carry::Str => match scan_string(b, 0) {
            Some(end) => {
                i = end;
                *carry = Carry::None;
                out.push(i, pal::STRING);
            }
            None => {
                out.push(b.len(), pal::STRING);
                return out.runs;
            }
        },
        Carry::Raw(h) => match scan_raw(b, 0, h) {
            Some(end) => {
                i = end;
                *carry = Carry::None;
                out.push(i, pal::STRING);
            }
            None => {
                out.push(b.len(), pal::STRING);
                return out.runs;
            }
        },
    }

    while i < b.len() {
        let c = b[i];
        let start = i;
        // Comments.
        if b[i..].starts_with(b"//") {
            let doc = b[i..].starts_with(b"///") || b[i..].starts_with(b"//!");
            out.push(b.len(), if doc { pal::DOC } else { pal::COMMENT });
            return out.runs;
        }
        if b[i..].starts_with(b"/*") {
            let mut depth = 0u32;
            while i < b.len() {
                if b[i..].starts_with(b"/*") {
                    depth += 1;
                    i += 2;
                } else if b[i..].starts_with(b"*/") {
                    depth -= 1;
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            if depth > 0 {
                *carry = Carry::Block(depth);
            }
            out.push(i, pal::COMMENT);
            continue;
        }
        // Raw / byte strings and plain strings.
        let mut raw_prefix = None;
        if c == b'r' || (c == b'b' && b.get(i + 1) == Some(&b'r')) {
            let mut j = i + if c == b'b' { 2 } else { 1 };
            let mut hashes = 0u8;
            while b.get(j) == Some(&b'#') {
                hashes += 1;
                j += 1;
            }
            if b.get(j) == Some(&b'"') && (i == 0 || !is_ident(b[i - 1])) {
                raw_prefix = Some((j + 1, hashes));
            }
        }
        if let Some((body, hashes)) = raw_prefix {
            match scan_raw(b, body, hashes) {
                Some(end) => i = end,
                None => {
                    i = b.len();
                    *carry = Carry::Raw(hashes);
                }
            }
            out.push(i, pal::STRING);
            continue;
        }
        if c == b'"'
            || (c == b'b' && b.get(i + 1) == Some(&b'"') && (i == 0 || !is_ident(b[i - 1])))
        {
            let body = if c == b'b' { i + 2 } else { i + 1 };
            match scan_string(b, body) {
                Some(end) => i = end,
                None => {
                    i = b.len();
                    *carry = Carry::Str;
                }
            }
            out.push(i, pal::STRING);
            continue;
        }
        // Lifetimes vs char literals.
        if c == b'\'' {
            if b.get(i + 1).is_some_and(|&n| is_ident_start(n)) && b.get(i + 2) != Some(&b'\'') {
                let mut j = i + 1;
                while j < b.len() && is_ident(b[j]) {
                    j += 1;
                }
                if b.get(j) != Some(&b'\'') {
                    out.push(j, pal::LIFETIME);
                    i = j;
                    continue;
                }
            }
            let mut j = i + 1;
            if b.get(j) == Some(&b'\\') {
                j += 2;
            } else {
                j += 1;
                while j < b.len() && b[j] & 0xC0 == 0x80 {
                    j += 1;
                }
            }
            while j < b.len() && b[j] != b'\'' && j < i + 12 {
                j += 1;
            }
            if b.get(j) == Some(&b'\'') {
                i = j + 1;
                out.push(i, pal::STRING);
            } else {
                i += 1;
                out.push(i, pal::TEXT);
            }
            continue;
        }
        // Attributes.
        if c == b'#' && (b.get(i + 1) == Some(&b'[') || b[i + 1..].starts_with(b"![")) {
            let mut depth = 0i32;
            while i < b.len() {
                match b[i] {
                    b'[' => depth += 1,
                    b']' => {
                        depth -= 1;
                        if depth == 0 {
                            i += 1;
                            break;
                        }
                    }
                    _ => {}
                }
                i += 1;
            }
            out.push(i, pal::ATTR);
            continue;
        }
        // Numbers.
        if c.is_ascii_digit() {
            while i < b.len()
                && (is_ident(b[i])
                    || (b[i] == b'.' && b.get(i + 1).is_some_and(u8::is_ascii_digit)))
            {
                i += 1;
            }
            out.push(i, pal::NUMBER);
            continue;
        }
        // Identifiers, keywords, types, macros, calls.
        if is_ident_start(c) {
            while i < b.len() && is_ident(b[i]) {
                i += 1;
            }
            let word = &line[start..i];
            let next = b.get(i).copied();
            let color = if next == Some(b'!') && b.get(i + 1) != Some(&b'=') {
                i += 1;
                pal::MACRO
            } else if KEYWORDS.contains(&word) {
                pal::KEYWORD
            } else if PRIMITIVES.contains(&word) {
                pal::TYPE
            } else if word.len() > 1
                && word
                    .bytes()
                    .all(|ch| ch.is_ascii_uppercase() || ch.is_ascii_digit() || ch == b'_')
            {
                pal::NUMBER
            } else if c.is_ascii_uppercase() {
                pal::TYPE
            } else if next == Some(b'(') || b[i..].starts_with(b"::<") {
                pal::FUNC
            } else {
                pal::TEXT
            };
            out.push(i, color);
            continue;
        }
        // Everything else (whitespace, punctuation, non-ASCII bytes).
        i += 1;
        out.push(i, pal::TEXT);
    }
    out.runs
}

// ---------------------------------------------------------------------------
// Log tokenizer and generator
// ---------------------------------------------------------------------------

/// `HH:MM:SS.mmm LEVEL module::path  message` -> colored runs.
fn highlight_log(line: &str) -> Vec<Run> {
    let b = line.as_bytes();
    let mut out = RunBuilder { runs: Vec::new() };
    if b.len() < 20 {
        out.push(b.len(), pal::TEXT);
        return out.runs;
    }
    out.push(12, pal::DIM);
    out.push(13, pal::TEXT);
    let level = match line[13..18].trim() {
        "INFO" => pal::INFO,
        "WARN" => pal::WARN,
        "ERROR" => pal::ERROR,
        _ => pal::DEBUG,
    };
    out.push(18, level);
    out.push(19, pal::TEXT);
    let module_end = line[19..].find("  ").map_or(b.len(), |p| p + 19);
    out.push(module_end, pal::MODULE);
    let mut i = (module_end + 2).min(b.len());
    out.push(i, pal::TEXT);
    let base = if level == pal::ERROR {
        0xf0b4b8
    } else {
        pal::BRIGHT
    };
    while i < b.len() {
        let c = b[i];
        let prev_word = i > 0 && (b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_');
        if c.is_ascii_digit() && !prev_word {
            while i < b.len()
                && (b[i].is_ascii_alphanumeric()
                    || b[i] == b'%'
                    || (matches!(b[i], b'.' | b':')
                        && b.get(i + 1).is_some_and(u8::is_ascii_digit)))
            {
                i += 1;
            }
            out.push(i, pal::NUMBER);
        } else if c == b'\'' || c == b'`' {
            let close = line[i + 1..].find(c as char).map_or(b.len(), |p| i + 2 + p);
            i = close;
            out.push(i, if c == b'`' { pal::CODE } else { pal::QUOTE });
        } else {
            i += 1;
            out.push(i, base);
        }
    }
    out.runs
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn range(&mut self, lo: u32, hi: u32) -> u32 {
        lo + (self.next() % u64::from(hi - lo + 1)) as u32
    }

    fn unit(&mut self) -> f32 {
        (self.next() % 1_000_000) as f32 / 1_000_000.0
    }

    fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
        items[self.below(items.len())]
    }
}

const MODULES: &[&str] = &[
    "bevy_render::renderer",
    "bevy_ecs::schedule",
    "bevy_asset::server",
    "bevy_audio::output",
    "wgpu_hal::vulkan",
    "naga::front::wgsl",
    "game::physics::solver",
    "game::net::replication",
    "game::ai::navmesh",
    "game::world::streaming",
    "game::economy::market",
    "game::matchmaking",
    "game::save",
    "game::scripting",
];

const NAMES: &[&str] = &[
    "Ayla", "Brannoc", "Cirrus", "Dovahn", "Eshe", "Fenwick", "Galdr", "Hestia", "Ilex", "Jorund",
    "Kestrel", "Lyra", "Mordai", "Nyx", "Orrin", "Pike",
];

const ASSETS: &[&str] = &[
    "textures/terrain/granite_albedo.ktx2",
    "meshes/props/crate_large.glb",
    "audio/ambience/cave_loop.ogg",
    "shaders/water_caustics.wgsl",
    "textures/ui/inventory_atlas.ktx2",
    "meshes/characters/knight.glb",
    "scenes/dungeon_03.scn.ron",
    "audio/sfx/footstep_stone_04.ogg",
];

const SYSTEMS: &[&str] = &[
    "apply_damage",
    "update_navmesh",
    "sync_transforms",
    "stream_chunks",
    "mix_audio",
    "resolve_collisions",
];

struct LogGen {
    rng: Rng,
    millis: u64,
    frame: u64,
    tick: u64,
}

impl LogGen {
    fn new() -> Self {
        Self {
            rng: Rng(0x9e37_79b9_7f4a_7c15),
            // 12:03:44.512
            millis: ((12 * 60 + 3) * 60 + 44) * 1000 + 512,
            frame: 18_233,
            tick: 902_114,
        }
    }

    fn line(&mut self) -> String {
        self.millis += self.rng.range(0, 3) as u64;
        let day_ms = self.millis % 86_400_000;
        let (h, m, s, ms) = (
            day_ms / 3_600_000,
            day_ms / 60_000 % 60,
            day_ms / 1000 % 60,
            day_ms % 1000,
        );
        let roll = self.rng.below(100);
        let (level, module, msg) = if roll < 58 {
            ("INFO", self.rng.pick(MODULES), self.info())
        } else if roll < 84 {
            ("DEBUG", self.rng.pick(MODULES), self.debug())
        } else if roll < 96 {
            ("WARN", self.rng.pick(MODULES), self.warn())
        } else {
            ("ERROR", self.rng.pick(MODULES), self.error())
        };
        format!("{h:02}:{m:02}:{s:02}.{ms:03} {level:>5} {module}  {msg}")
    }

    fn info(&mut self) -> String {
        let r = &mut self.rng;
        match r.below(8) {
            0 => {
                self.frame += 1;
                format!(
                    "frame {} submitted in {:.2}ms",
                    self.frame,
                    0.9 + r.unit() * 2.4
                )
            }
            1 => format!(
                "asset '{}' loaded in {}ms ({} KiB)",
                r.pick(ASSETS),
                r.range(1, 90),
                r.range(12, 8200)
            ),
            2 => format!(
                "player {} joined session #{} from 203.0.113.{}:{}",
                r.pick(NAMES),
                r.range(1000, 9999),
                r.range(2, 250),
                r.range(20000, 60000)
            ),
            3 => {
                self.tick += 1;
                format!(
                    "tick {} simulated {} bodies in {:.3}ms",
                    self.tick,
                    r.range(200, 9000),
                    0.2 + r.unit() * 1.6
                )
            }
            4 => format!(
                "pathfinding request {} resolved: {} waypoints, cost {:.1}",
                r.range(10_000, 99_999),
                r.range(3, 120),
                r.unit() * 400.0
            ),
            5 => format!(
                "shader pipeline `{}` compiled in {}ms",
                r.pick(&["pbr_forward", "water_caustics", "shadow_cascade", "ui_text"]),
                r.range(2, 140)
            ),
            6 => format!(
                "chunk ({}, {}) streamed in, {} entities spawned",
                r.range(0, 63) as i32 - 32,
                r.range(0, 63) as i32 - 32,
                r.range(40, 2400)
            ),
            _ => format!(
                "autosave slot {} written ({:.1} MiB) in {}ms",
                r.range(1, 8),
                r.unit() * 12.0,
                r.range(8, 220)
            ),
        }
    }

    fn debug(&mut self) -> String {
        let r = &mut self.rng;
        match r.below(5) {
            0 => format!(
                "GPU memory: {} MiB used / {} MiB budget",
                r.range(3000, 9000),
                12_288
            ),
            1 => format!(
                "spawned entity {} ({}) at ({:.1}, {:.1}, {:.1})",
                r.range(100_000, 999_999),
                r.pick(&["Projectile", "Goblin", "Crate", "Torch", "Particle"]),
                r.unit() * 200.0 - 100.0,
                r.unit() * 30.0,
                r.unit() * 200.0 - 100.0
            ),
            2 => format!(
                "gc: reclaimed {} KiB across {} archetypes",
                r.range(64, 4096),
                r.range(4, 90)
            ),
            3 => format!(
                "audio mixer: {} voices active, cpu {:.1}%",
                r.range(8, 64),
                r.unit() * 6.0
            ),
            _ => format!(
                "system `{}` ran in {}us",
                r.pick(SYSTEMS),
                r.range(20, 1800)
            ),
        }
    }

    fn warn(&mut self) -> String {
        let r = &mut self.rng;
        match r.below(4) {
            0 => format!(
                "frame time {:.2}ms exceeds budget of 16.67ms",
                16.8 + r.unit() * 14.0
            ),
            1 => format!(
                "texture cache at {}% capacity, evicting {} entries",
                r.range(88, 99),
                r.range(20, 400)
            ),
            2 => format!(
                "packet loss {:.2}% over last {} packets (rtt {}ms)",
                r.unit() * 4.0,
                r.range(200, 2000),
                r.range(30, 220)
            ),
            _ => format!(
                "retrying request {} (attempt {}/5)",
                r.range(10_000, 99_999),
                r.range(2, 4)
            ),
        }
    }

    fn error(&mut self) -> String {
        let r = &mut self.rng;
        match r.below(3) {
            0 => format!(
                "failed to open 'saves/slot{}.bin': permission denied",
                r.range(1, 8)
            ),
            1 => format!("connection to shard-{} reset by peer", r.range(1, 32)),
            _ => format!(
                "system `{}` panicked: index {} out of range for length {}",
                r.pick(SYSTEMS),
                r.range(100, 999),
                r.range(10, 99)
            ),
        }
    }
}

// ---------------------------------------------------------------------------
// Content
// ---------------------------------------------------------------------------

/// The library's own sources, tokenized once. Line `i` of a pane of any size
/// is `base[i % base.len()]`, so a 1M-line view needs no 1M-line tokenization.
#[derive(Resource)]
struct CodeSource {
    lines: Vec<String>,
    runs: Vec<Vec<Run>>,
}

impl CodeSource {
    fn load() -> Self {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../crates");
        let mut files = Vec::new();
        collect_rs(&root, &mut files);
        files.sort();
        let mut lines = Vec::new();
        for file in files {
            let Ok(src) = std::fs::read_to_string(&file) else {
                continue;
            };
            for l in src.lines() {
                lines.push(sanitize(l));
            }
        }
        if lines.is_empty() {
            lines.push("// no sources found next to this example".to_string());
        }
        let mut carry = Carry::None;
        let runs = lines
            .iter()
            .map(|l| highlight_rust(l, &mut carry))
            .collect();
        Self { lines, runs }
    }

    fn base_line(&self, i: usize) -> usize {
        i % self.lines.len()
    }

    fn text(&self, count: usize) -> String {
        let mut s = String::with_capacity(count * 48);
        for i in 0..count {
            if i > 0 {
                s.push('\n');
            }
            let _ = write!(s, "{:>7}  {}", i + 1, self.lines[self.base_line(i)]);
        }
        s
    }

    /// Colored `(text, color)` runs of line `i`, gutter included.
    fn styled(&self, i: usize) -> Vec<(String, Color)> {
        let b = self.base_line(i);
        let line = &self.lines[b];
        let mut out = vec![(format!("{:>7}  ", i + 1), hex(pal::GUTTER))];
        let mut start = 0usize;
        for &(end, color) in &self.runs[b] {
            out.push((line[start..end as usize].to_string(), color));
            start = end as usize;
        }
        out
    }
}

fn collect_rs(dir: &std::path::Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in rd.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if path.file_name().is_some_and(|n| n == "target") {
                continue;
            }
            collect_rs(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

fn sanitize(line: &str) -> String {
    let mut s = String::with_capacity(line.len());
    for ch in line.trim_end().chars() {
        match ch {
            '\t' => s.push_str("    "),
            c if c.is_ascii() && !c.is_ascii_control() => s.push(c),
            '\u{2014}' | '\u{2013}' => s.push('-'),
            '\u{2018}' | '\u{2019}' => s.push('\''),
            '\u{201c}' | '\u{201d}' => s.push('"'),
            '\u{2192}' => s.push('>'),
            _ => s.push('?'),
        }
    }
    s
}

/// The log history, shared by both modes. Instanced mode's buffer mirrors it
/// exactly; Bevy mode renders its tail.
#[derive(Resource)]
struct LogStream {
    gen_: LogGen,
    ring: VecDeque<String>,
    /// Lines produced this frame, not yet moved into `ring`.
    pending: Vec<String>,
    /// Bumped when `ring` is trimmed from the front, invalidating line indices.
    trim_epoch: u32,
    appended_total: u64,
    appended_window: u64,
    per_second: f32,
    window_start: f32,
}

impl LogStream {
    fn new() -> Self {
        Self {
            gen_: LogGen::new(),
            ring: VecDeque::new(),
            pending: Vec::new(),
            trim_epoch: 0,
            appended_total: 0,
            appended_window: 0,
            per_second: 0.0,
            window_start: 0.0,
        }
    }

    fn fill_to(&mut self, count: usize) {
        while self.ring.len() < count {
            let line = self.gen_.line();
            self.ring.push_back(line);
        }
    }

    /// Trim the history once it overshoots its cap by 12.5 percent so the
    /// instanced buffer can drop its head in one go instead of every frame.
    fn needs_trim(&self, cap: usize) -> bool {
        self.ring.len() > cap + cap / 8
    }
}

// ---------------------------------------------------------------------------
// View entities
// ---------------------------------------------------------------------------

#[derive(Component, Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Pane {
    Code,
    Log,
}

/// The `InstancedText` view of a pane.
#[derive(Component)]
struct InstancedView;

/// The scrollable `Node` that hosts a pane's Bevy `Text`.
#[derive(Component)]
struct BevyView;

/// The root `Text` entity inside a [`BevyView`]; its children are the spans.
#[derive(Component)]
struct BevyTextRoot;

/// Buffer-line window that currently has `LineStyles` on an instanced view.
#[derive(Component, Default)]
struct StyledWindow {
    range: std::ops::Range<usize>,
    epoch: u32,
}

#[derive(Resource)]
struct Fonts(Handle<Font>);

#[derive(Resource, Default)]
struct ViewState {
    synced_mode: Option<Mode>,
    code_lines: usize,
    log_cap: usize,
    /// Span count per line currently in the Bevy log text, oldest first.
    bevy_log_spans: VecDeque<u32>,
    code_scroll: f32,
    /// Lines currently shown in the log pane (for the status bar).
    log_lines: usize,
    code_lines_shown: usize,
}

fn main() {
    let mut config = Config::from_env();
    if config.bench {
        // Boot at the first benchmark size instead of the interactive default.
        let first = Bench::sizes().first().copied().unwrap_or(config.code_lines);
        config.code_lines = first;
        config.log_cap = config.log_cap.min(first);
    }
    let measuring = config.bench || config.record.is_some();
    let mode = if env_flag("STRESS_START_BEVY") {
        Mode::BevyText
    } else {
        Mode::Instanced
    };

    let mut window = Window {
        title: "bevy_instanced_text stress test".into(),
        resolution: (1600_u32, 900_u32).into(),
        present_mode: if measuring {
            PresentMode::AutoNoVsync
        } else {
            PresentMode::AutoVsync
        },
        ..default()
    };
    if measuring {
        window.resolution = WindowResolution::new(1600, 900);
        window.resizable = false;
    }

    let mut app = App::new();
    app.add_plugins(
        DefaultPlugins
            .set(WindowPlugin {
                primary_window: Some(window),
                ..default()
            })
            .set(bevy::asset::AssetPlugin {
                file_path: "assets".into(),
                ..default()
            }),
    )
    .add_plugins(FrameTimeDiagnosticsPlugin::default())
    .add_plugins(InstancedTextPlugins)
    .insert_resource(ClearColor(hex(pal::BG)))
    .insert_resource(config.clone())
    .insert_resource(mode)
    .insert_resource(CodeSource::load())
    .insert_resource(LogStream::new())
    .init_resource::<ViewState>()
    .init_resource::<Measured>()
    .add_systems(Startup, setup)
    .add_systems(
        Update,
        (
            handle_input,
            sync_views,
            generate_logs,
            append_log,
            scroll_panes,
            style_instanced.before(TextLayoutSystems),
            update_status,
        )
            .chain(),
    );

    if config.bench {
        app.insert_resource(Bench::new())
            .add_systems(Update, bench_driver.before(handle_input));
    }
    if let Some(dir) = config.record.clone() {
        app.insert_resource(Recorder::new(dir))
            .add_systems(Update, record_driver.before(handle_input));
    }
    app.run();
}

// ---------------------------------------------------------------------------
// UI setup
// ---------------------------------------------------------------------------

#[derive(Component, Clone, Copy)]
enum StatusField {
    Mode,
    Fps,
    FrameCurrent,
    FrameSmoothed,
    CodeLines,
    LogLines,
    PerSecond,
    Rate,
}

fn setup(mut commands: Commands, asset_server: Res<AssetServer>, mode: Res<Mode>) {
    let font = asset_server.load("fonts/FiraMono-Regular.ttf");
    commands.insert_resource(Fonts(font.clone()));
    commands.spawn(Camera2d);

    let label_font = TextFont::from_font_size(12.0).with_font(font.clone());

    commands
        .spawn((
            Node {
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                flex_direction: FlexDirection::Column,
                ..default()
            },
            BackgroundColor(hex(pal::BG)),
        ))
        .with_children(|root| {
            root.spawn(Node {
                flex_grow: 1.0,
                min_height: Val::Px(0.0),
                flex_direction: FlexDirection::Row,
                column_gap: Val::Px(10.0),
                padding: UiRect::new(Val::Px(10.0), Val::Px(10.0), Val::Px(10.0), Val::Px(6.0)),
                ..default()
            })
            .with_children(|row| {
                spawn_pane(
                    row,
                    Pane::Code,
                    "crates/**/*.rs",
                    "syntax highlighted",
                    pal::FUNC,
                    1.25,
                    &font,
                    *mode,
                );
                spawn_pane(
                    row,
                    Pane::Log,
                    "engine.log",
                    "live stream",
                    pal::INFO,
                    1.0,
                    &font,
                    *mode,
                );
            });

            // Status bar.
            root.spawn((
                Node {
                    height: Val::Px(44.0),
                    padding: UiRect::axes(Val::Px(12.0), Val::Px(0.0)),
                    column_gap: Val::Px(8.0),
                    align_items: AlignItems::Center,
                    border: UiRect::top(Val::Px(1.0)),
                    ..default()
                },
                BackgroundColor(hex(pal::BAR)),
                BorderColor::all(hex(pal::BORDER)),
            ))
            .with_children(|bar| {
                pill(bar, &font, "MODE", StatusField::Mode, pal::TYPE, 112.0);
                pill(bar, &font, "FPS", StatusField::Fps, pal::INFO, 56.0);
                pill(
                    bar,
                    &font,
                    "FRAME",
                    StatusField::FrameCurrent,
                    pal::FUNC,
                    70.0,
                );
                pill(
                    bar,
                    &font,
                    "AVG",
                    StatusField::FrameSmoothed,
                    pal::FUNC,
                    70.0,
                );
                pill(
                    bar,
                    &font,
                    "CODE",
                    StatusField::CodeLines,
                    pal::KEYWORD,
                    70.0,
                );
                pill(bar, &font, "LOG", StatusField::LogLines, pal::MODULE, 70.0);
                pill(
                    bar,
                    &font,
                    "APPEND",
                    StatusField::PerSecond,
                    pal::NUMBER,
                    84.0,
                );
                pill(bar, &font, "RATE", StatusField::Rate, pal::NUMBER, 56.0);
                bar.spawn(Node {
                    flex_grow: 1.0,
                    ..default()
                });
                bar.spawn((
                    Text::new("SPACE toggle mode   + / - log rate"),
                    label_font.clone(),
                    TextColor(hex(pal::DIM)),
                ));
            });
        });
}

fn pill(
    bar: &mut ChildSpawnerCommands,
    font: &Handle<Font>,
    label: &str,
    field: StatusField,
    accent: u32,
    value_width: f32,
) {
    let accent_color = hex(accent);
    bar.spawn((
        Node {
            height: Val::Px(26.0),
            padding: UiRect::axes(Val::Px(10.0), Val::Px(0.0)),
            column_gap: Val::Px(8.0),
            align_items: AlignItems::Center,
            border: UiRect::all(Val::Px(1.0)),
            border_radius: BorderRadius::all(Val::Px(13.0)),
            ..default()
        },
        BackgroundColor(accent_color.with_alpha(0.12)),
        BorderColor::all(accent_color.with_alpha(0.35)),
    ))
    .with_children(|p| {
        p.spawn((
            Text::new(label),
            TextFont::from_font_size(11.0).with_font(font.clone()),
            TextColor(accent_color.with_alpha(0.75)),
        ));
        p.spawn((
            Node {
                min_width: Val::Px(value_width),
                ..default()
            },
            Text::new("-"),
            TextFont::from_font_size(13.0).with_font(font.clone()),
            TextColor(hex(pal::BRIGHT)),
            TextLayout::default().with_no_wrap(),
            field,
        ));
    });
}

#[expect(clippy::too_many_arguments, reason = "one-off UI builder")]
fn spawn_pane(
    row: &mut ChildSpawnerCommands,
    pane: Pane,
    title: &str,
    subtitle: &str,
    accent: u32,
    grow: f32,
    font: &Handle<Font>,
    mode: Mode,
) {
    let (inst_display, bevy_display) = displays(mode);
    row.spawn((
        Node {
            flex_grow: grow,
            flex_basis: Val::Px(0.0),
            min_width: Val::Px(0.0),
            min_height: Val::Px(0.0),
            flex_direction: FlexDirection::Column,
            border: UiRect::all(Val::Px(1.0)),
            border_radius: BorderRadius::all(Val::Px(8.0)),
            overflow: Overflow::clip(),
            ..default()
        },
        BackgroundColor(hex(pal::PANE)),
        BorderColor::all(hex(pal::BORDER)),
    ))
    .with_children(|p| {
        p.spawn((
            Node {
                height: Val::Px(32.0),
                padding: UiRect::axes(Val::Px(12.0), Val::Px(0.0)),
                column_gap: Val::Px(8.0),
                align_items: AlignItems::Center,
                ..default()
            },
            BackgroundColor(hex(pal::HEADER)),
        ))
        .with_children(|h| {
            h.spawn((
                Node {
                    width: Val::Px(9.0),
                    height: Val::Px(9.0),
                    border_radius: BorderRadius::all(Val::Px(5.0)),
                    ..default()
                },
                BackgroundColor(hex(accent)),
            ));
            h.spawn((
                Text::new(title),
                TextFont::from_font_size(13.0).with_font(font.clone()),
                TextColor(hex(pal::BRIGHT)),
            ));
            h.spawn((
                Text::new(subtitle),
                TextFont::from_font_size(12.0).with_font(font.clone()),
                TextColor(hex(pal::DIM)),
            ));
        });

        // Both views are absolutely positioned inside the pane body so their
        // size comes from the pane, never from their (huge) content.
        p.spawn(Node {
            flex_grow: 1.0,
            flex_basis: Val::Px(0.0),
            min_height: Val::Px(0.0),
            overflow: Overflow::clip(),
            ..default()
        })
        .with_children(|body| {
            body.spawn((
                InstancedText::<String>::default(),
                LineStyles::default(),
                StyledWindow::default(),
                InstancedView,
                pane,
                text_font(font),
                LineHeight::Px(LINE_HEIGHT),
                MonoCellWidth::from_font_size(FONT_SIZE),
                TextColor(hex(pal::TEXT)),
                Node {
                    display: inst_display,
                    padding: UiRect::axes(Val::Px(10.0), Val::Px(6.0)),
                    overflow: Overflow::clip(),
                    ..fill()
                },
            ));
            body.spawn((
                BevyView,
                pane,
                Node {
                    display: bevy_display,
                    padding: UiRect::axes(Val::Px(10.0), Val::Px(6.0)),
                    overflow: Overflow::scroll_y(),
                    ..fill()
                },
            ));
        });
    });
}

fn fill() -> Node {
    Node {
        position_type: PositionType::Absolute,
        left: Val::Px(0.0),
        right: Val::Px(0.0),
        top: Val::Px(0.0),
        bottom: Val::Px(0.0),
        ..default()
    }
}

fn text_font(font: &Handle<Font>) -> TextFont {
    TextFont::from_font_size(FONT_SIZE).with_font(font.clone())
}

fn displays(mode: Mode) -> (Display, Display) {
    match mode {
        Mode::Instanced => (Display::Flex, Display::None),
        Mode::BevyText => (Display::None, Display::Flex),
    }
}

// ---------------------------------------------------------------------------
// Systems
// ---------------------------------------------------------------------------

fn handle_input(
    keys: Res<ButtonInput<KeyCode>>,
    mut mode: ResMut<Mode>,
    mut config: ResMut<Config>,
) {
    if keys.just_pressed(KeyCode::Space) {
        *mode = mode.toggled();
    }
    let step = |current: usize, up: bool| {
        let idx = RATE_STEPS
            .iter()
            .position(|&r| r >= current)
            .unwrap_or(RATE_STEPS.len() - 1);
        let idx = if up {
            if RATE_STEPS[idx] > current {
                idx
            } else {
                idx + 1
            }
        } else {
            idx.saturating_sub(1)
        };
        RATE_STEPS[idx.min(RATE_STEPS.len() - 1)]
    };
    if keys.just_pressed(KeyCode::Equal) || keys.just_pressed(KeyCode::NumpadAdd) {
        config.log_rate = step(config.log_rate, true);
    }
    if keys.just_pressed(KeyCode::Minus) || keys.just_pressed(KeyCode::NumpadSubtract) {
        config.log_rate = step(config.log_rate, false);
    }
}

/// Make the active mode's views match the configured content: swap which view
/// is displayed, and (re)build content when the mode, size or cap changed.
#[expect(clippy::too_many_arguments, reason = "system params")]
fn sync_views(
    mut commands: Commands,
    mode: Res<Mode>,
    config: Res<Config>,
    code: Res<CodeSource>,
    fonts: Res<Fonts>,
    mut stream: ResMut<LogStream>,
    mut state: ResMut<ViewState>,
    mut instanced: Query<
        (
            &Pane,
            &mut InstancedText<String>,
            &mut StyledWindow,
            &mut Node,
        ),
        (With<InstancedView>, Without<BevyView>),
    >,
    mut bevy_views: Query<
        (Entity, &Pane, &mut Node, Option<&Children>),
        (With<BevyView>, Without<InstancedView>),
    >,
) {
    let mode = *mode;
    let code_lines = config.code_lines_for(mode);
    let log_cap = config.log_cap_for(mode);
    if state.synced_mode == Some(mode) && state.code_lines == code_lines && state.log_cap == log_cap
    {
        return;
    }
    let mode_changed = state.synced_mode != Some(mode);
    let code_changed = mode_changed || state.code_lines != code_lines;
    let log_changed = mode_changed || state.log_cap != log_cap;
    state.synced_mode = Some(mode);
    state.code_lines = code_lines;
    state.log_cap = log_cap;
    if log_changed {
        // Ensure the history is full so measurements start from steady state.
        stream.fill_to(config.log_cap);
    }
    let (inst_display, bevy_display) = displays(mode);

    for (pane, mut buf, mut window, mut node) in &mut instanced {
        node.display = inst_display;
        if mode != Mode::Instanced {
            continue;
        }
        match pane {
            Pane::Code if code_changed => {
                *buf = InstancedText::new(code.text(code_lines));
                *window = StyledWindow::default();
            }
            Pane::Log if log_changed => {
                let mut text = String::new();
                for (i, l) in stream.ring.iter().enumerate() {
                    if i > 0 {
                        text.push('\n');
                    }
                    text.push_str(l);
                }
                *buf = InstancedText::new(text);
                *window = StyledWindow::default();
            }
            _ => {}
        }
    }

    for (view, pane, mut node, children) in &mut bevy_views {
        node.display = bevy_display;
        if mode != Mode::BevyText {
            continue;
        }
        let rebuild = match pane {
            Pane::Code => code_changed,
            Pane::Log => log_changed,
        };
        if !rebuild {
            continue;
        }
        for child in children.into_iter().flatten() {
            commands.entity(*child).despawn();
        }
        let root = commands
            .spawn((
                BevyTextRoot,
                *pane,
                Text::default(),
                text_font(&fonts.0),
                LineHeight::Px(LINE_HEIGHT),
                TextColor(hex(pal::TEXT)),
                TextLayout::no_wrap(),
                ChildOf(view),
            ))
            .id();
        match pane {
            Pane::Code => {
                commands.entity(root).with_children(|spans| {
                    for i in 0..code_lines {
                        let runs = code.styled(i);
                        let last = runs.len() - 1;
                        for (k, (mut text, color)) in runs.into_iter().enumerate() {
                            if k == last {
                                text.push('\n');
                            }
                            spans.spawn(span(text, color, &fonts.0));
                        }
                    }
                });
                state.code_lines_shown = code_lines;
            }
            Pane::Log => {
                state.bevy_log_spans.clear();
                let skip = stream.ring.len().saturating_sub(log_cap);
                commands.entity(root).with_children(|spans| {
                    for line in stream.ring.iter().skip(skip) {
                        let n = spawn_log_line(spans, line, &fonts.0);
                        state.bevy_log_spans.push_back(n);
                    }
                });
                state.log_lines = state.bevy_log_spans.len();
            }
        }
    }
    if mode == Mode::Instanced {
        state.code_lines_shown = code_lines;
        state.log_lines = stream.ring.len();
    }
}

fn span(text: String, color: Color, font: &Handle<Font>) -> impl Bundle {
    (
        TextSpan::new(text),
        text_font(font),
        LineHeight::Px(LINE_HEIGHT),
        TextColor(color),
    )
}

/// Spawn one log line as colored `TextSpan`s; returns the span count.
fn spawn_log_line(spans: &mut ChildSpawnerCommands, line: &str, font: &Handle<Font>) -> u32 {
    let mut start = 0usize;
    let mut n = 0;
    let runs = highlight_log(line);
    let last = runs.len().saturating_sub(1);
    for (k, (end, color)) in runs.into_iter().enumerate() {
        let mut text = line[start..end as usize].to_string();
        start = end as usize;
        if k == last {
            text.push('\n');
        }
        spans.spawn(span(text, color, font));
        n += 1;
    }
    n
}

fn generate_logs(time: Res<Time<Real>>, config: Res<Config>, mut stream: ResMut<LogStream>) {
    let n = config.log_rate;
    for _ in 0..n {
        let line = stream.gen_.line();
        stream.pending.push(line);
    }
    stream.appended_total += n as u64;
    stream.appended_window += n as u64;
    let now = time.elapsed_secs();
    if now - stream.window_start >= 0.5 {
        stream.per_second = stream.appended_window as f32 / (now - stream.window_start);
        stream.appended_window = 0;
        stream.window_start = now;
    }
}

#[expect(clippy::too_many_arguments, reason = "system params")]
fn append_log(
    mut commands: Commands,
    mode: Res<Mode>,
    config: Res<Config>,
    fonts: Res<Fonts>,
    mut stream: ResMut<LogStream>,
    mut state: ResMut<ViewState>,
    mut instanced: Query<
        (&Pane, &mut InstancedText<String>, &mut StyledWindow),
        With<InstancedView>,
    >,
    roots: Query<(Entity, &Pane, Option<&Children>), With<BevyTextRoot>>,
) {
    let new_lines = std::mem::take(&mut stream.pending);
    if new_lines.is_empty() && !stream.needs_trim(config.log_cap) {
        return;
    }
    match *mode {
        Mode::Instanced => {
            let Some((_, mut buf, mut window)) =
                instanced.iter_mut().find(|(p, ..)| **p == Pane::Log)
            else {
                return;
            };
            if !new_lines.is_empty() {
                let mut chunk = String::new();
                for (i, l) in new_lines.iter().enumerate() {
                    if i > 0 || !stream.ring.is_empty() {
                        chunk.push('\n');
                    }
                    chunk.push_str(l);
                }
                buf.push_str(&chunk);
            }
            stream.ring.extend(new_lines);
            if stream.needs_trim(config.log_cap) {
                let drop = stream.ring.len() - config.log_cap;
                // Remove the dropped lines and their newlines; the index is patched.
                let chars: usize = stream
                    .ring
                    .iter()
                    .take(drop)
                    .map(|l| l.chars().count() + 1)
                    .sum();
                stream.ring.drain(..drop);
                stream.trim_epoch += 1;
                buf.replace_chars(0..chars, "");
                window.range = 0..0;
            }
            state.log_lines = stream.ring.len();
        }
        Mode::BevyText => {
            let cap = config.log_cap_for(Mode::BevyText);
            let Some((root, _, children)) = roots.iter().find(|(_, p, _)| **p == Pane::Log) else {
                stream.ring.extend(new_lines);
                return;
            };
            if !new_lines.is_empty() {
                let font = &fonts.0;
                let counts = &mut state.bevy_log_spans;
                commands.entity(root).with_children(|spans| {
                    for l in &new_lines {
                        counts.push_back(spawn_log_line(spans, l, font));
                    }
                });
            }
            // Drop the oldest lines beyond the Bevy cap.
            let mut despawn = 0usize;
            while state.bevy_log_spans.len() > cap {
                despawn += state.bevy_log_spans.pop_front().unwrap_or(0) as usize;
            }
            if let Some(children) = children {
                for child in children.iter().take(despawn) {
                    commands.entity(child).despawn();
                }
            }
            stream.ring.extend(new_lines);
            if stream.needs_trim(config.log_cap) {
                let drop = stream.ring.len() - config.log_cap;
                stream.ring.drain(..drop);
                stream.trim_epoch += 1;
            }
            state.log_lines = state.bevy_log_spans.len();
        }
    }
}

/// Code pane scrolls continuously; log pane follows the bottom. Both modes use
/// the same pixel math so the panes are directly comparable.
fn scroll_panes(
    time: Res<Time<Real>>,
    mode: Res<Mode>,
    mut state: ResMut<ViewState>,
    mut views: Query<
        (
            &Pane,
            &ComputedNode,
            &mut ScrollPosition,
            Has<InstancedView>,
        ),
        Or<(With<InstancedView>, With<BevyView>)>,
    >,
) {
    let total_code = state.code_lines_shown as f32 * LINE_HEIGHT;
    let total_log = state.log_lines as f32 * LINE_HEIGHT;
    let mut speed_bound = 0.0f32;
    for (pane, computed, _, instanced) in &views {
        if *pane == Pane::Code && instanced == (*mode == Mode::Instanced) {
            speed_bound = (total_code - viewport_height(computed)).max(1.0);
        }
    }
    state.code_scroll =
        (state.code_scroll + SCROLL_SPEED * time.delta_secs()) % (speed_bound + 1.0);
    let code_scroll = state.code_scroll;
    for (pane, computed, mut scroll, instanced) in &mut views {
        if instanced != (*mode == Mode::Instanced) {
            continue;
        }
        let target = match pane {
            Pane::Code => code_scroll,
            Pane::Log => (total_log - viewport_height(computed)).max(0.0),
        };
        if scroll.y != target {
            scroll.y = target;
        }
    }
}

fn viewport_height(computed: &ComputedNode) -> f32 {
    let inset = computed.content_inset();
    (computed.size().y - inset.min_inset.y - inset.max_inset.y).max(0.0)
        * computed.inverse_scale_factor()
}

/// Style only the rows around the viewport of each instanced view. The window
/// is wider than what `produce_layouts` inspects, so it is rebuilt only when
/// scrolling leaves it. There is no wrapping and no hidden lines, so display
/// row == buffer line.
fn style_instanced(
    mut commands: Commands,
    mode: Res<Mode>,
    code: Res<CodeSource>,
    stream: Res<LogStream>,
    state: Res<ViewState>,
    mut views: Query<
        (
            Entity,
            &Pane,
            &ScrollPosition,
            &ComputedNode,
            &DisplayLayout,
            &mut StyledWindow,
        ),
        With<InstancedView>,
    >,
) {
    if *mode != Mode::Instanced {
        return;
    }
    const NEED: usize = 8;
    const PAD: usize = 48;
    for (entity, pane, scroll, computed, layout, mut window) in &mut views {
        let lh = layout.line_height.max(1.0);
        let total = match pane {
            Pane::Code => state.code_lines_shown,
            Pane::Log => stream.ring.len(),
        };
        let first = (scroll.y / lh) as usize;
        let rows = (viewport_height(computed) / lh).ceil() as usize + 1;
        let need = first.saturating_sub(NEED)..(first + rows + NEED).min(total);
        let covered = window.range.start <= need.start && window.range.end >= need.end;
        if total == 0 || (covered && window.epoch == stream.trim_epoch) {
            continue;
        }
        let range = first.saturating_sub(PAD)..(first + rows + PAD).min(total);
        let mut by_line = HashMap::with_capacity(range.len());
        for i in range.clone() {
            let spans: Vec<FormattedSpan> = match pane {
                Pane::Code => code
                    .styled(i)
                    .into_iter()
                    .map(|(t, c)| FormattedSpan::new(t, TextStyle::fg(c)))
                    .collect(),
                Pane::Log => {
                    let line = &stream.ring[i];
                    let mut start = 0usize;
                    highlight_log(line)
                        .into_iter()
                        .map(|(end, c)| {
                            let t = &line[start..end as usize];
                            start = end as usize;
                            FormattedSpan::new(t, TextStyle::fg(c))
                        })
                        .collect()
                }
            };
            by_line.insert(BufferLine::new(i as u32), spans);
        }
        commands.entity(entity).insert(LineStyles::new(by_line));
        window.range = range;
        window.epoch = stream.trim_epoch;
    }
}

fn update_status(
    mode: Res<Mode>,
    config: Res<Config>,
    stream: Res<LogStream>,
    state: Res<ViewState>,
    diagnostics: Res<DiagnosticsStore>,
    measured: Res<Measured>,
    mut fields: Query<(&StatusField, &mut Text, &mut TextColor)>,
) {
    let fps = diagnostics
        .get(&FrameTimeDiagnosticsPlugin::FPS)
        .map_or((0.0, 0.0), |d| {
            (d.value().unwrap_or(0.0), d.smoothed().unwrap_or(0.0))
        });
    let ms = diagnostics
        .get(&FrameTimeDiagnosticsPlugin::FRAME_TIME)
        .map_or((0.0, 0.0), |d| {
            (d.value().unwrap_or(0.0), d.smoothed().unwrap_or(0.0))
        });
    for (field, mut text, mut color) in &mut fields {
        let (value, tint) = match field {
            StatusField::Mode => (
                mode.label().to_string(),
                match *mode {
                    Mode::Instanced => hex(pal::INFO),
                    Mode::BevyText => hex(pal::NUMBER),
                },
            ),
            StatusField::Fps => match measured.0 {
                Some(m) => {
                    let fps = 1000.0 / m;
                    let digits = if fps >= 100.0 { 0 } else { 1 };
                    (format!("{fps:.digits$} measured"), fps_color(fps))
                }
                None => (format!("{:.0}", fps.1), fps_color(fps.1)),
            },
            StatusField::FrameCurrent => match measured.0 {
                Some(m) => (format!("{m:.2}ms measured"), hex(pal::BRIGHT)),
                None => (format!("{:.2}ms", ms.0), hex(pal::BRIGHT)),
            },
            StatusField::FrameSmoothed => match measured.0 {
                Some(_) => ("-".to_string(), hex(pal::DIM)),
                None => (format!("{:.2}ms", ms.1), hex(pal::BRIGHT)),
            },
            StatusField::CodeLines => (group(state.code_lines_shown as u64), hex(pal::BRIGHT)),
            StatusField::LogLines => (group(state.log_lines as u64), hex(pal::BRIGHT)),
            StatusField::PerSecond => (
                format!("{}/s", group(stream.per_second as u64)),
                hex(pal::BRIGHT),
            ),
            StatusField::Rate => (format!("{}/f", config.log_rate), hex(pal::BRIGHT)),
        };
        if text.0 != value {
            text.0 = value;
        }
        if color.0 != tint {
            color.0 = tint;
        }
    }
}

fn fps_color(fps: f64) -> Color {
    hex(if fps >= 60.0 {
        pal::INFO
    } else if fps >= 24.0 {
        pal::WARN
    } else {
        pal::ERROR
    })
}

fn group(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

// ---------------------------------------------------------------------------
// Benchmark
// ---------------------------------------------------------------------------

struct BenchRow {
    lines: usize,
    mode: Mode,
    frames: usize,
    mean_ms: f64,
    p95_ms: f64,
    worst_setup_ms: f64,
    note: &'static str,
}

#[derive(Resource)]
struct Bench {
    cases: Vec<(Mode, usize)>,
    idx: usize,
    phase: BenchPhase,
    frame: u32,
    warmup_max_ms: f64,
    samples: Vec<f64>,
    measure_start: Instant,
    rows: Vec<BenchRow>,
    skipped: Vec<usize>,
    base_log_cap: usize,
    warm_start: Instant,
}

enum BenchPhase {
    Boot,
    Warmup(u32),
    Measure,
}

const WARMUP_FRAMES: u32 = 30;
const MEASURE_FRAMES: usize = 300;
const MEASURE_BUDGET_SECS: f64 = 30.0;

impl Bench {
    fn sizes() -> Vec<usize> {
        std::env::var("STRESS_BENCH_SIZES")
            .ok()
            .map(|v| v.split(',').filter_map(|s| s.trim().parse().ok()).collect())
            .unwrap_or_else(|| vec![1_000, 10_000, 100_000, 1_000_000])
    }

    fn new() -> Self {
        let sizes = Self::sizes();
        let bevy_max = env_usize("STRESS_BENCH_BEVY_MAX").unwrap_or(10_000);
        let mut cases: Vec<(Mode, usize)> = sizes.iter().map(|&s| (Mode::Instanced, s)).collect();
        cases.extend(
            sizes
                .iter()
                .filter(|&&s| s <= bevy_max)
                .map(|&s| (Mode::BevyText, s)),
        );
        Self {
            cases,
            idx: 0,
            phase: BenchPhase::Boot,
            frame: 0,
            warmup_max_ms: 0.0,
            samples: Vec::new(),
            measure_start: Instant::now(),
            rows: Vec::new(),
            skipped: sizes.iter().copied().filter(|&s| s > bevy_max).collect(),
            base_log_cap: env_usize("STRESS_LOG_CAP").unwrap_or(200_000),
            warm_start: Instant::now(),
        }
    }
}

fn bench_driver(
    time: Res<Time<Real>>,
    mut bench: ResMut<Bench>,
    mut mode: ResMut<Mode>,
    mut config: ResMut<Config>,
    mut exit: MessageWriter<AppExit>,
) {
    let dt_ms = time.delta_secs_f64() * 1000.0;
    bench.frame += 1;
    match bench.phase {
        BenchPhase::Boot => {
            if bench.frame < 90 {
                return;
            }
            let (m, size) = bench.cases[bench.idx];
            *mode = m;
            config.code_lines = size;
            config.log_cap = size.min(bench.base_log_cap);
            bench.phase = BenchPhase::Warmup(WARMUP_FRAMES);
            bench.warm_start = Instant::now();
            bench.warmup_max_ms = 0.0;
        }
        BenchPhase::Warmup(left) => {
            bench.warmup_max_ms = bench.warmup_max_ms.max(dt_ms);
            if left <= 1
                || (bench.warm_start.elapsed().as_secs_f64() > 15.0 && left < WARMUP_FRAMES - 2)
            {
                bench.samples.clear();
                bench.measure_start = Instant::now();
                bench.phase = BenchPhase::Measure;
            } else {
                bench.phase = BenchPhase::Warmup(left - 1);
            }
        }
        BenchPhase::Measure => {
            bench.samples.push(dt_ms);
            let elapsed = bench.measure_start.elapsed().as_secs_f64();
            let done = bench.samples.len() >= MEASURE_FRAMES
                || (elapsed > MEASURE_BUDGET_SECS && bench.samples.len() >= 5);
            if !done {
                return;
            }
            let (m, size) = bench.cases[bench.idx];
            let mut sorted = bench.samples.clone();
            sorted.sort_by(f64::total_cmp);
            let mean = sorted.iter().sum::<f64>() / sorted.len() as f64;
            let p95 = sorted[((sorted.len() as f64 * 0.95) as usize).min(sorted.len() - 1)];
            let row = BenchRow {
                lines: size,
                mode: m,
                frames: sorted.len(),
                mean_ms: mean,
                p95_ms: p95,
                worst_setup_ms: bench.warmup_max_ms,
                note: if sorted.len() < MEASURE_FRAMES {
                    "time budget hit"
                } else {
                    ""
                },
            };
            eprintln!(
                "bench: {} {} lines done: mean {:.2} ms over {} frames",
                row.mode.label(),
                row.lines,
                row.mean_ms,
                row.frames
            );
            bench.rows.push(row);
            bench.idx += 1;
            if bench.idx >= bench.cases.len() {
                print_bench(&bench, &config);
                exit.write(AppExit::Success);
                bench.phase = BenchPhase::Boot;
                bench.frame = 0;
                bench.idx = 0;
                return;
            }
            let (m, size) = bench.cases[bench.idx];
            *mode = m;
            config.code_lines = size;
            config.log_cap = size.min(bench.base_log_cap);
            bench.phase = BenchPhase::Warmup(WARMUP_FRAMES);
            bench.warm_start = Instant::now();
            bench.warmup_max_ms = 0.0;
        }
    }
}

fn print_bench(bench: &Bench, config: &Config) {
    println!();
    println!(
        "Log pane: {} lines/frame appended, history capped at min(code lines, {}) lines in both modes.",
        config.log_rate, bench.base_log_cap
    );
    println!(
        "| Code lines | Mode | Frames | Mean frame | p95 frame | Mean FPS | Worst setup frame | Note |"
    );
    println!("|---:|---|---:|---:|---:|---:|---:|---|");
    for r in &bench.rows {
        println!(
            "| {} | {} | {} | {:.2} ms | {:.2} ms | {:.0} | {:.0} ms | {} |",
            group(r.lines as u64),
            r.mode.label(),
            r.frames,
            r.mean_ms,
            r.p95_ms,
            1000.0 / r.mean_ms,
            r.worst_setup_ms,
            r.note
        );
    }
    for size in &bench.skipped {
        println!(
            "| {} | {} | - | - | - | - | - | not run (above STRESS_BENCH_BEVY_MAX) |",
            group(*size as u64),
            Mode::BevyText.label()
        );
    }
}

// ---------------------------------------------------------------------------
// Recorder
// ---------------------------------------------------------------------------

#[derive(Resource)]
struct Recorder {
    dir: PathBuf,
    phase: RecPhase,
    frame: u32,
    started: Instant,
    film_frame: u32,
    measure_frames: u32,
    measure_secs: f64,
    taken: usize,
    pending: Arc<AtomicUsize>,
}

enum RecPhase {
    /// Wait for fonts and the first layout.
    Boot,
    /// Switch to Bevy `Text` once so its content is built before filming.
    PrebuildBevy(u32),
    /// Back to the instanced mode and let it settle.
    SettleInstanced(u32),
    /// Uncaptured run on real time to measure the mean frame time.
    MeasureInstanced,
    FilmInstanced,
    SettleBevy(u32),
    MeasureBevy,
    FilmBevy,
    Flush(u32),
}

/// Frame time (ms) measured uncaptured for the mode being filmed; the status
/// bar shows it, labelled as measured, instead of the live (capture-bound) one.
#[derive(Resource, Default)]
struct Measured(Option<f64>);

/// Frames per film segment; the app clock advances exactly `FILM_STEP` per frame.
const FILM_FRAMES: u32 = 240;
const FILM_STEP: Duration = Duration::from_nanos(1_000_000_000 / 60);
const MEASURE_SECS: f64 = 2.0;
/// Screenshots allowed in flight before the frame loop waits for the encoders.
const MAX_PENDING: usize = 6;

impl Recorder {
    fn new(dir: PathBuf) -> Self {
        let _ = std::fs::create_dir_all(&dir);
        Self {
            dir,
            phase: RecPhase::Boot,
            frame: 0,
            started: Instant::now(),
            film_frame: 0,
            measure_frames: 0,
            measure_secs: 0.0,
            taken: 0,
            pending: Arc::new(AtomicUsize::new(0)),
        }
    }

    fn start_measure(&mut self) {
        self.measure_frames = 0;
        self.measure_secs = 0.0;
        self.film_frame = 0;
    }
}

#[expect(clippy::too_many_arguments, reason = "system params")]
fn record_driver(
    mut commands: Commands,
    mut rec: ResMut<Recorder>,
    mut mode: ResMut<Mode>,
    mut measured: ResMut<Measured>,
    mut strategy: ResMut<TimeUpdateStrategy>,
    real: Res<Time<Real>>,
    mut exit: MessageWriter<AppExit>,
    views: Query<(&Pane, &DisplayLayout), With<InstancedView>>,
) {
    rec.frame += 1;
    // Mean uncaptured frame time over `MEASURE_SECS` of real time (first
    // frames after a mode switch are skipped by the settle phases).
    let measure = |rec: &mut Recorder| -> Option<f64> {
        rec.measure_frames += 1;
        rec.measure_secs += real.delta_secs_f64();
        (rec.measure_secs >= MEASURE_SECS)
            .then(|| rec.measure_secs * 1000.0 / f64::from(rec.measure_frames))
    };
    // One screenshot per frame; the clock steps a fixed 1/60 s per frame.
    let film = |rec: &mut Recorder, commands: &mut Commands, prefix: &str| -> bool {
        if rec.film_frame >= FILM_FRAMES {
            return true;
        }
        while rec.pending.load(Ordering::Relaxed) >= MAX_PENDING {
            std::thread::sleep(Duration::from_millis(5));
        }
        let path = rec.dir.join(format!("{prefix}_{:04}.png", rec.film_frame));
        rec.film_frame += 1;
        rec.taken += 1;
        rec.pending.fetch_add(1, Ordering::Relaxed);
        commands
            .spawn(Screenshot::primary_window())
            .observe(save_off_thread(path, rec.pending.clone()));
        false
    };
    match rec.phase {
        RecPhase::Boot => {
            let ready = views
                .iter()
                .any(|(p, l)| *p == Pane::Code && !l.lines.is_empty());
            if ready && rec.frame > 90 {
                *mode = Mode::BevyText;
                rec.phase = RecPhase::PrebuildBevy(0);
            }
        }
        RecPhase::PrebuildBevy(n) => {
            if n >= 12 {
                *mode = Mode::Instanced;
                rec.phase = RecPhase::SettleInstanced(0);
            } else {
                rec.phase = RecPhase::PrebuildBevy(n + 1);
            }
        }
        RecPhase::SettleInstanced(n) => {
            if n >= 90 {
                rec.start_measure();
                rec.phase = RecPhase::MeasureInstanced;
            } else {
                rec.phase = RecPhase::SettleInstanced(n + 1);
            }
        }
        RecPhase::MeasureInstanced => {
            if let Some(ms) = measure(&mut rec) {
                println!(
                    "measured instanced: {ms:.3} ms/frame ({:.0} FPS)",
                    1000.0 / ms
                );
                measured.0 = Some(ms);
                *strategy = TimeUpdateStrategy::ManualDuration(FILM_STEP);
                rec.film_frame = 0;
                rec.phase = RecPhase::FilmInstanced;
            }
        }
        RecPhase::FilmInstanced => {
            if film(&mut rec, &mut commands, "a") {
                *strategy = TimeUpdateStrategy::Automatic;
                measured.0 = None;
                *mode = Mode::BevyText;
                rec.phase = RecPhase::SettleBevy(0);
            }
        }
        RecPhase::SettleBevy(n) => {
            if n >= 10 {
                rec.start_measure();
                rec.phase = RecPhase::MeasureBevy;
            } else {
                rec.phase = RecPhase::SettleBevy(n + 1);
            }
        }
        RecPhase::MeasureBevy => {
            if let Some(ms) = measure(&mut rec) {
                println!("measured bevy: {ms:.3} ms/frame ({:.1} FPS)", 1000.0 / ms);
                measured.0 = Some(ms);
                *strategy = TimeUpdateStrategy::ManualDuration(FILM_STEP);
                rec.film_frame = 0;
                rec.phase = RecPhase::FilmBevy;
            }
        }
        RecPhase::FilmBevy => {
            if film(&mut rec, &mut commands, "b") {
                *strategy = TimeUpdateStrategy::Automatic;
                rec.started = Instant::now();
                rec.phase = RecPhase::Flush(0);
            }
        }
        RecPhase::Flush(n) => {
            let written = std::fs::read_dir(&rec.dir)
                .map(|d| {
                    d.flatten()
                        .filter(|e| e.path().extension().is_some_and(|x| x == "png"))
                        .count()
                })
                .unwrap_or(0);
            if (written >= rec.taken && n > 10) || rec.started.elapsed().as_secs_f64() > 60.0 {
                println!(
                    "recorded {written}/{} frames into {}",
                    rec.taken,
                    rec.dir.display()
                );
                exit.write(AppExit::Success);
            }
            rec.phase = RecPhase::Flush(n + 1);
        }
    }
}

/// Like `save_to_disk`, but encodes the PNG on a task pool thread so recording
/// does not stall the frame loop being measured.
fn save_off_thread(path: PathBuf, pending: Arc<AtomicUsize>) -> impl FnMut(On<ScreenshotCaptured>) {
    move |captured| {
        let image = captured.image.clone();
        let path = path.clone();
        let pending = pending.clone();
        AsyncComputeTaskPool::get()
            .spawn(async move {
                match image.try_into_dynamic() {
                    Ok(img) => {
                        if let Err(err) = img.save(&path) {
                            error!("cannot save screenshot {}: {err}", path.display());
                        }
                    }
                    Err(err) => error!("cannot convert screenshot: {err}"),
                }
                pending.fetch_sub(1, Ordering::Relaxed);
            })
            .detach();
    }
}
