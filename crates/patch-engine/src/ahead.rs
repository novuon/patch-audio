//! The decks' levels before they are heard.
//!
//! A screen shows what is drawn about 50 ms later (the next frame, the
//! compositor's, the panel's scan); the engine's sound leaves the device in
//! 5–20 ms. So a meter drawn from sound that was already mixed is always
//! late, by 30 ms or more. What a deck plays next is known, though: its
//! worker keeps 43 ms rendered ahead. This reads that audio (taking nothing
//! from the callback: [`crate::ring::Ring::peek_at`]) and runs it through
//! the decks' part of the mix: stems, trim, EQ, fader, the DJ Booth's sum
//! and, while nothing else is in the program, the master EQ, its fader and
//! the limiter. Each chunk is stamped with the time it plays.
//!
//! Only for meters, on the collector's thread and only while a screen asks.
//! What cannot be known ahead (Beat FX, plugins, a live input) is marked in
//! [`MeterBlock::live_only`]: those levels stay the live ones.

use crate::deck::stems::{Mix, STRIDE};
use crate::deck::transport::CHUNK;
use crate::deck::worker::{self, guard_frame};
use crate::shm::{AHEAD_BOOTH, AHEAD_PROGRAM, Ahead, BANDS};
use crate::{BOOTH_LIVE, MAX_DECKS, MeterBlock, PROGRAM_LIVE, Params, eq, limiter, master_eq, mean_abs, peak};
use patch_meter::spectrum::{Analyzer, FFT_SIZE};
use std::collections::VecDeque;
use std::sync::atomic::Ordering;

/// Frames per chunk: 2.7 ms at 48 kHz.
pub const STEP: usize = 128;
/// The VU and spectrum settle this long before they replace the live ones.
const WARM_S: f64 = 0.5;

/// One deck's rendered audio, mixed as the callback will mix it.
#[derive(Default)]
struct Deck {
    /// Where to read on (None: not following the deck).
    at: Option<worker::Ahead>,
    mix: Mix,
    guard: Option<f32>,
    /// Mixed frames not used yet; the first plays at graph sample `start`.
    frames: VecDeque<[f32; 2]>,
    start: u64,
    lanes: [eq::Lane; 2],
}

impl Deck {
    /// Read what the deck rendered since. False: not known now.
    fn follow(&mut self, sh: &worker::Shared, rate: u32, scratch: &mut [f32]) -> bool {
        let Some(front) = sh.ahead() else {
            self.at = None;
            return false;
        };
        // The same audio still plays at the same samples: read on.
        let same = |a: &worker::Ahead| {
            a.generation == front.generation
                && a.audio >= front.audio
                && a.sample.wrapping_sub(front.sample) as usize * STRIDE == a.audio - front.audio
        };
        let mut at = match self.at.filter(same) {
            Some(at) => at,
            None => {
                self.frames.clear();
                self.start = front.sample;
                front
            }
        };
        let release = (1.0 - (-1.0 / (0.080 * rate as f32)).exp()).clamp(0.0, 1.0);
        let guard = self.guard.get_or_insert(1.0);
        let stop = sh.stops_at();
        loop {
            let sample = at.sample;
            let Some((n, stems)) = sh.look_ahead(&mut at, scratch) else { break };
            let mut s = sample;
            let frames = &mut self.frames;
            self.mix.look_ahead(&sh.stems, &scratch[..n * STRIDE], stems, sample, |[l, r]| {
                let f = if s >= stop { [0.0; 4] } else { [l, r, 0.0, 0.0] };
                s += 1;
                let [l, r, ..] = guard_frame(guard, release, f);
                frames.push_back([l, r]);
            });
        }
        self.at = Some(at);
        true
    }

    fn end(&self) -> u64 {
        self.start + self.frames.len() as u64
    }

    /// The frames that play from `sample` on (dropping older ones).
    fn take(&mut self, sample: u64, l: &mut [f32], r: &mut [f32]) -> bool {
        let old = sample.saturating_sub(self.start).min(self.frames.len() as u64);
        self.frames.drain(..old as usize);
        self.start += old;
        if self.start != sample || self.frames.len() < l.len() {
            return false;
        }
        for (i, [x, y]) in self.frames.drain(..l.len()).enumerate() {
            (l[i], r[i]) = (x, y);
        }
        self.start += l.len() as u64;
        true
    }
}

/// Follows the decks of one engine (see the module docs).
pub struct Reader {
    rate: u32,
    decks: [Deck; MAX_DECKS],
    channel_eq: [master_eq::MasterEq; MAX_DECKS],
    master_eq: master_eq::MasterEq,
    limiter: limiter::Limiter,
    /// The next sample to measure.
    next: u64,
    vu: patch_meter::Vu,
    spectrum: Analyzer,
    /// The predicted program, mono, for the spectrum.
    history: VecDeque<f32>,
    /// Frames of program read ahead without a break.
    warm: u64,
    /// When the newest chunk plays.
    nsec: u64,
    turn: bool,
    bands: Vec<f32>,
    scratch: Box<[f32]>,
}

impl Default for Reader {
    fn default() -> Self {
        Self::new(48_000)
    }
}

impl Reader {
    fn new(rate: u32) -> Self {
        Reader {
            rate,
            decks: Default::default(),
            channel_eq: Default::default(),
            master_eq: Default::default(),
            limiter: limiter::Limiter::new(crate::MASTER_CEILING_DBFS, rate),
            next: 0,
            vu: patch_meter::Vu::new(rate),
            spectrum: Analyzer::reactive(),
            history: VecDeque::with_capacity(FFT_SIZE),
            warm: 0,
            nsec: 0,
            turn: false,
            bands: vec![],
            scratch: vec![0.0; CHUNK * STRIDE].into(),
        }
    }

    /// Measure all that became known, after the cycle `b`.
    pub fn read(&mut self, p: &Params, b: &MeterBlock, mut out: impl FnMut(Ahead)) {
        let rate = b.stamp.rate.max(1);
        if rate != self.rate {
            *self = Self::new(rate);
        }
        // Each deck's channel, and the decks that sound.
        let mut channel = [None; MAX_DECKS];
        for c in 0..p.channels() {
            if let Some(d) = p.deck_of[c].filter(|d| *d < MAX_DECKS) {
                channel[d] = Some(c);
            }
        }
        let plays = |d: usize| {
            channel[d].is_some()
                && p.decks.get(d).is_some_and(|sh| {
                    sh.active.load(Ordering::Acquire)
                        && sh.rendering.load(Ordering::Acquire)
                        && !sh.line.load(Ordering::Relaxed)
                })
        };
        let playing: [bool; MAX_DECKS] = std::array::from_fn(plays);
        let mut known = [false; MAX_DECKS];
        for d in 0..MAX_DECKS {
            if playing[d] {
                known[d] = self.decks[d].follow(&p.decks[d], rate, &mut self.scratch)
                    && b.live_only & 1 << d == 0;
            } else {
                self.decks[d].at = None;
            }
        }
        let Some(end) = (0..MAX_DECKS).filter(|d| known[*d]).map(|d| self.decks[d].end()).min()
        else {
            self.warm = 0;
            return;
        };
        // From what plays after this cycle: older is already heard.
        let heard = b.stamp.sample_pos + b.stamp.frames as u64;
        if self.next < heard || self.next > heard + 2 * rate as u64 {
            self.next = heard;
            self.warm = 0;
        }
        let booth = b.live_only & BOOTH_LIVE == 0 && known == playing;
        let program = booth && b.live_only & PROGRAM_LIVE == 0;
        let booth_gain = p.booth_gain();
        while self.next + STEP as u64 <= end {
            let mut chunk = Ahead {
                nsec: b.stamp.nsec
                    + (self.next - b.stamp.sample_pos) * 1_000_000_000 / rate as u64,
                rate,
                frames: STEP as u32,
                ok: if booth { AHEAD_BOOTH } else { 0 } | if program { AHEAD_PROGRAM } else { 0 },
                ..Default::default()
            };
            let mut sum = [[0.0f32; STEP]; 2];
            for d in 0..MAX_DECKS {
                let (true, Some(c)) = (known[d], channel[d]) else { continue };
                let [mut l, mut r] = [[0.0f32; STEP]; 2];
                if !self.decks[d].take(self.next, &mut l, &mut r) {
                    chunk.ok = 0;
                    continue;
                }
                let trim = p.trim_of(c);
                let own = self.channel_eq[d].prepare(&p.channel_eq[c], rate);
                for (side, x) in [&mut l, &mut r].into_iter().enumerate() {
                    if trim != 1.0 {
                        x.iter_mut().for_each(|v| *v *= trim);
                    }
                    self.decks[d].lanes[side].process(x, &b.deck_eq[d], rate as f64);
                    if own {
                        self.channel_eq[d].run_side(side, x);
                    }
                    chunk.deck_peak[d][side] = peak(x);
                    chunk.deck_abs[d][side] = mean_abs(x);
                    // The fader as the callback moves it, overlap included.
                    let g = b.ch_gain[c][side] * booth_gain;
                    sum[side].iter_mut().zip(x.iter()).for_each(|(s, v)| *s += v * g);
                }
                if own {
                    self.channel_eq[d].finish();
                }
                chunk.ok |= 1 << d;
            }
            let [l, r] = &mut sum;
            chunk.dj_peak = [peak(l), peak(r)];
            chunk.dj_abs = [mean_abs(l), mean_abs(r)];
            if chunk.ok & AHEAD_PROGRAM != 0 {
                self.master_eq.process(&p.master_eq, rate, l, r);
                let g = p.master_gain();
                l.iter_mut().chain(r.iter_mut()).for_each(|v| *v *= g);
                if p.master_limiter.load(Ordering::Relaxed) {
                    self.limiter.process_mode(l, r, true);
                }
                chunk.out_peak = [peak(l), peak(r)];
                let mut both = [0.0f32; STEP * 2];
                for i in 0..STEP {
                    (both[i * 2], both[i * 2 + 1]) = (l[i], r[i]);
                    if self.history.len() == FFT_SIZE {
                        self.history.pop_front();
                    }
                    self.history.push_back((l[i] + r[i]) * 0.5);
                }
                self.vu.process(&both);
                self.warm += STEP as u64;
            } else {
                self.warm = 0;
            }
            self.nsec = chunk.nsec;
            self.next += STEP as u64;
            out(chunk);
        }
    }

    /// The program's VU and spectrum when the newest chunk plays; returns
    /// that time, 0 while they are not known.
    pub fn program(&mut self, vu: &mut [f32; 2], spectrum: &mut [f32; BANDS]) -> u64 {
        if (self.warm as f64) < WARM_S * self.rate as f64 {
            self.bands.clear();
            return 0;
        }
        // Every other time: 100 a second, for a screen's 60.
        self.turn = !self.turn;
        if self.turn || self.bands.is_empty() {
            self.bands = self.spectrum.bands(
                self.history.make_contiguous(),
                self.rate,
                crate::analysis::BANDS,
            );
        }
        let reading = self.vu.reading();
        *vu = [reading[0] as f32, reading[1] as f32];
        let n = self.bands.len().min(BANDS);
        spectrum[..n].copy_from_slice(&self.bands[..n]);
        self.nsec
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deck::{pcm::Pcm, transport::Cmd};
    use crate::{Clock, Rt};
    use std::sync::Arc;
    use std::time::Duration;

    const N: usize = 256;

    /// A track with a loud burst every quarter second over a soft tone.
    fn bursts(rate: u32, seconds: usize) -> Arc<Pcm> {
        let x: Vec<f32> = (0..rate as usize * seconds)
            .flat_map(|i| {
                let loud = if i % (rate as usize / 4) < 2000 { 0.5 } else { 0.02 };
                let v = (i as f32 * 0.07).sin() * loud;
                [v, v * 0.5]
            })
            .collect();
        Pcm::from_samples(rate, x)
    }

    /// Play deck A for `cycles`, reading ahead after each; what was
    /// predicted, and what the callback then measured.
    fn run(p: &Arc<Params>, cycles: usize) -> (Vec<Ahead>, Vec<MeterBlock>, Reader) {
        let rate = 48_000;
        p.decks[0].spawn("ahead-test");
        p.decks[0].send(Cmd::Load(bursts(rate, 6)));
        p.decks[0].send(Cmd::Play);
        p.decks[0].active.store(true, Ordering::Release);
        std::thread::sleep(Duration::from_millis(60));
        let mut rt = Rt::new(p.clone());
        let mut reader = Reader::default();
        let (mut said, mut live) = (vec![], vec![]);
        let ins: Vec<Option<&[f32]>> = vec![None; p.channels() * 2];
        for i in 0..cycles as u64 {
            while p.decks[0].buffered_frames() < 1500 {
                std::thread::sleep(Duration::from_micros(200));
            }
            let position = i * N as u64;
            let clock = Clock {
                position,
                nsec: 1_000_000_000 + position * 1_000_000_000 / rate as u64,
                rate,
                frames: N as u32,
                ..Default::default()
            };
            let (mut l, mut r) = ([0.0f32; N], [0.0f32; N]);
            rt.process(&clock, &ins, [&mut l, &mut r], None);
            unsafe { p.meters.drain(|b| live.push(b)) };
            unsafe { p.program.skip(usize::MAX) };
            reader.read(p, live.last().unwrap(), |c| said.push(c));
        }
        (said, live, reader)
    }

    /// The louder of the chunks that make up a live block.
    fn over(said: &[Ahead], b: &MeterBlock, f: impl Fn(&Ahead) -> f32) -> Option<f32> {
        let end = b.stamp.nsec + N as u64 * 1_000_000_000 / 48_000;
        let mine: Vec<_> =
            said.iter().filter(|a| a.nsec + 1000 >= b.stamp.nsec && a.nsec + 1000 < end).collect();
        (mine.len() == N / STEP).then(|| mine.iter().map(|a| f(a)).fold(0.0, f32::max))
    }

    #[test]
    fn the_levels_read_ahead_are_those_the_callback_then_plays() {
        let p = Arc::new(Params::new(&["bus", "deck-a", "deck-b"]));
        // Everything the decks' path has: trim, EQ, fader, booth, master.
        p.set_trim(1, 0.8);
        p.set_gain(1, 0.7);
        p.set_eq(1, eq::Settings { low: 0.5, mid: 1.2, high: 0.8, filter: 0.0 });
        p.set_dj_group(0.9, false);
        p.set_handover_gain(0.8);
        let (said, live, _) = run(&p, 400);
        let mut checked = 0;
        for b in &live[40..] {
            let near = |a: Option<f32>, b: f32, what: &str| {
                let Some(a) = a else { return false };
                assert!((a - b).abs() < 0.004, "{what}: said {a}, played {b}");
                true
            };
            let deck = near(over(&said, b, |a| a.deck_peak[0][0]), b.ch_peak[1][0], "deck");
            let dj = near(over(&said, b, |a| a.dj_peak[1]), b.dj_peak[1], "booth");
            let out = near(over(&said, b, |a| a.out_peak[0]), b.out_peak[0], "program");
            checked += usize::from(deck && dj && out);
        }
        assert!(checked > 300, "followed all along: {checked}");
        assert!(said.iter().skip(40).all(|a| a.ok & (1 | AHEAD_BOOTH | AHEAD_PROGRAM) == 1 | AHEAD_BOOTH | AHEAD_PROGRAM));
    }

    #[test]
    fn it_is_known_well_before_it_plays() {
        let p = Arc::new(Params::new(&["deck-a", "deck-b"]));
        p.decks[0].spawn("ahead-test");
        let (said, live, mut reader) = run(&p, 300);
        let newest = said.last().unwrap().nsec;
        let lead = (newest - live.last().unwrap().stamp.nsec) as f64 / 1e6;
        assert!(lead >= 30.0, "only {lead} ms ahead");
        let (mut vu, mut sp) = ([0.0; 2], [0.0; BANDS]);
        assert_eq!(reader.program(&mut vu, &mut sp), newest);
        assert!(vu[0] > -60.0 && sp[..crate::analysis::BANDS].iter().any(|x| *x > -60.0));
    }

    #[test]
    fn what_cannot_be_known_stays_live() {
        let p = Arc::new(Params::new(&["deck-a", "deck-b"]));
        let (_, live, mut reader) = run(&p, 60);
        let last = *live.last().unwrap();
        // The deck jumps: nothing is said until its new audio plays.
        p.decks[0].send(Cmd::Seek(2.0));
        std::thread::sleep(Duration::from_millis(30));
        let mut said = vec![];
        reader.read(&p, &last, |c| said.push(c));
        assert!(said.is_empty(), "audio a jump throws away");
        assert_eq!(reader.program(&mut [0.0; 2], &mut [0.0; BANDS]), 0);
    }
}
