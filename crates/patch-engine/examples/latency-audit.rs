//! Isolated, paced four-deck graph. Each process owns its workers until exit.
//! No PipeWire, controller, audio device, network, or persistent settings.
use patch_engine::{
    Clock, Params, Rt,
    deck::{pcm::Pcm, transport::Cmd},
};
use serde_json::json;
use std::{
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};

const RATE: usize = 48_000;
const START: usize = 4837; // deliberately inside a cycle at all three quanta

fn percentile(sorted: &[u64], permille: usize) -> u64 {
    sorted[(sorted.len() * permille).div_ceil(1000) - 1]
}

fn main() -> Result<(), String> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [frames, target] = args.as_slice() else {
        return Err("usage: latency-audit 64|128|256 standard|responsive".into());
    };
    let frames: usize = frames.parse().map_err(|_| "invalid quantum")?;
    if !matches!(frames, 64 | 128 | 256) || !matches!(target.as_str(), "standard" | "responsive") {
        return Err("invalid quantum or buffer mode".into());
    }
    let params = Arc::new(Params::new(&["deck-a", "deck-b", "deck-c", "deck-d"]));
    let mut rt = Rt::new(params.clone());
    params.set_pfl(0, true);
    params.set_cue_mix(0.0);
    params.set_cue_level(1.0);
    for (d, sh) in params.decks.iter().enumerate() {
        let signal = (0..12 * RATE)
            .flat_map(|i| {
                let t = i as f32 / RATE as f32;
                let x = 0.08
                    * (std::f32::consts::TAU * (220.0 + 55.0 * d as f32) * t).cos()
                    * (0.5 + 0.5 * (-15.0 * (t % 0.5)).exp());
                [x, x]
            })
            .collect();
        params.set_gain(d, 0.5);
        sh.quantum.store(frames, Ordering::Relaxed);
        sh.set_responsive(target == "responsive");
        sh.spawn(&format!("audit-{d}"));
        sh.send(Cmd::Load(Pcm::from_samples(RATE as u32, signal)));
        sh.send(Cmd::Keylock(true));
        sh.send(Cmd::Tempo(0.04));
        sh.send(Cmd::PlayAt(START as u64));
    }
    std::thread::sleep(Duration::from_millis(500));
    if params
        .decks
        .iter()
        .any(|sh| !sh.active.load(Ordering::Acquire))
    {
        return Err("a worker did not load in time".into());
    }
    let [mut l, mut r, mut cl, mut cr] = std::array::from_fn(|_| vec![0.0; frames]);
    let budget = frames as u64 * 1_000_000_000 / RATE as u64;
    let mut costs = Vec::new();
    let mut responses = Vec::new();
    let mut pending = None;
    let mut first_cue = None;
    let mut first_program = None;
    let mut wake_late = 0;
    let per_half = (RATE / 2).div_ceil(frames);
    let mut commands = 0usize;
    let started = Instant::now();
    for cycle in 0..(RATE * 8 / frames) {
        let pos = cycle * frames;
        let ns = pos as u64 * 1_000_000_000 / RATE as u64;
        let scheduled = started + Duration::from_nanos(ns);
        if let Some(wait) = scheduled.checked_duration_since(Instant::now()) {
            std::thread::sleep(wait);
        }
        if Instant::now().duration_since(scheduled).as_nanos() > u128::from(budget) {
            wake_late += 1;
        }
        if pos >= RATE && cycle % per_half == 0 {
            if pending.is_some() {
                return Err("previous tempo change never reached consumer".into());
            }
            let tempo = if commands.is_multiple_of(2) {
                0.06
            } else {
                0.04
            };
            for sh in &params.decks {
                sh.send(Cmd::Tempo(tempo));
            }
            commands += 1;
            pending = Some((pos, 1.0 + tempo));
        }
        if pos >= RATE {
            params.set_gain(1, 0.25 + 0.2 * (cycle as f32 * 0.02).sin());
            params.set_cue_mix(0.5);
        }
        let clock = Clock {
            position: pos as u64,
            nsec: ns,
            frames: frames as u32,
            rate: RATE as u32,
            ..Clock::default()
        };
        let t = Instant::now();
        rt.process(
            &clock,
            &[None; 8],
            [&mut l, &mut r],
            Some([&mut cl, &mut cr]),
        );
        let elapsed = t.elapsed().as_nanos() as u64;
        if pos >= RATE {
            costs.push(elapsed);
        }
        // SAFETY: this harness is the only consumer of both rings.
        unsafe {
            params.meters.skip(usize::MAX);
            params.program.skip(usize::MAX);
        }
        if l.iter()
            .chain(&r)
            .chain(&cl)
            .chain(&cr)
            .any(|x| !x.is_finite())
        {
            return Err("nonfinite output".into());
        }
        if first_cue.is_none() {
            first_cue = cl.iter().position(|v| v.abs() > 1e-5).map(|i| pos + i);
        }
        if first_program.is_none() {
            first_program = l.iter().position(|v| v.abs() > 1e-5).map(|i| pos + i);
        }
        if let Some((sent, step)) = pending
            && params
                .decks
                .iter()
                .all(|sh| (sh.playhead().1 - step).abs() < 1e-5)
        {
            responses.push((pos + frames - sent) as u64);
            pending = None;
        }
    }
    if responses.len() != commands || responses.is_empty() {
        return Err("incomplete tempo measurements".into());
    }
    let cue = first_cue.ok_or("silent cue")?;
    let program = first_program.ok_or("silent program")?;
    costs.sort_unstable();
    responses.sort_unstable();
    let underruns: u64 = params
        .decks
        .iter()
        .map(|sh| sh.underruns_total.load(Ordering::Relaxed))
        .sum();
    let fill = params
        .decks
        .iter()
        .map(|sh| sh.fill_min.load(Ordering::Relaxed))
        .min();
    println!(
        "{}",
        json!({
            "frames":frames,"mode":target,
            "targets":params.decks.iter().map(|d| d.render_target(RATE as u32)).collect::<Vec<_>>(),
            "fallbacks":params.decks.iter().filter(|d| d.buffer_mode()!=target).count(),
            "cycles":costs.len(),"period_us":budget as f64/1000.0,
            "cue_onset_frames":cue as i64-START as i64,"main_onset_frames":program as i64-START as i64,
            "tempo_changes":commands,"tempo_median_ms":percentile(&responses,500) as f64/48.0,
            "tempo_max_ms":*responses.last().unwrap() as f64/48.0,
            "callback_p99_us":percentile(&costs,990) as f64/1000.0,
            "callback_p999_us":percentile(&costs,999) as f64/1000.0,
            "callback_max_us":*costs.last().unwrap() as f64/1000.0,
            "overruns":costs.iter().filter(|&&c|c>budget).count(),
            "underruns":underruns,"min_fill":fill,"late_harness_wakes":wake_late
        })
    );
    Ok(())
}
