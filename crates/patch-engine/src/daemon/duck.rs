//! Ducking: the music goes down while someone talks into a microphone.
//!
//! All of it happens here, on a control thread that sleeps until ducking is
//! switched on: it reads the mic's level from the meter blocks the callback
//! already makes, and moves the faders' gains, which the callback already
//! ramps. The callback itself does nothing more than before.

use super::*;

const TICK: Duration = Duration::from_millis(10);
/// From full level to ducked, after the talking starts.
const ATTACK_MS: f32 = 60.0;
/// Pauses between words shorter than this don't bring the music back.
const HOLD_MS: f32 = 500.0;
/// Back to full level, after the last word.
const RELEASE_MS: f32 = 600.0;

pub(super) struct Duck {
    on: bool,
    mic: String,
    depth_db: f32,
    threshold_db: f32,
    /// An agent switched it on: it ends with the agent.
    agent: bool,
    talking: bool,
    /// What the music is turned down by now (0 … −depth).
    gain_db: f32,
}

impl Default for Duck {
    fn default() -> Self {
        Duck { on: false, mic: "mic-1".into(), depth_db: 14.0, threshold_db: -36.0, agent: false, talking: false, gain_db: 0.0 }
    }
}

#[derive(Default)]
struct Envelope {
    gain_db: f32,
    hold_ms: f32,
}

impl Envelope {
    /// One step of `dt` ms, in which the mic peaked at `level_db`.
    fn step(&mut self, dt: f32, level_db: f32, threshold_db: f32, depth_db: f32) -> f32 {
        self.hold_ms = if level_db > threshold_db { HOLD_MS } else { (self.hold_ms - dt).max(0.0) };
        self.gain_db = if self.hold_ms > 0.0 {
            // A depth made smaller meanwhile: up to it, at the release's pace.
            if self.gain_db < -depth_db {
                (self.gain_db + depth_db * dt / RELEASE_MS).min(-depth_db)
            } else {
                (self.gain_db - depth_db * dt / ATTACK_MS).max(-depth_db)
            }
        } else {
            (self.gain_db + depth_db * dt / RELEASE_MS).min(0.0)
        };
        self.gain_db
    }
}

/// {"op":"duck"}: how it stands. With "on": switch it; "mic" ("mic-1"),
/// "depth_db" (how far down) and "threshold_db" (the mic's peak, dBFS) may
/// be left out to keep them. Not saved: ducking is off after a restart.
pub(super) fn op_duck(s: &Shared, req: &Value) -> Result<Value, String> {
    if let Some(on) = req.get("on") {
        let on = on.as_bool().ok_or("'on' must be true or false")?;
        let mut mic = req["mic"].as_str().map(String::from);
        if on {
            let wanted = mic.clone().unwrap_or_else(|| s.duck.0.lock().unwrap().mic.clone());
            let mics = s.mics.lock().unwrap();
            if !mics.contains_key(&wanted) {
                return Err(match mics.keys().next() {
                    None => "no microphone in Patch: add one first (the Mic unit, or the bar)".into(),
                    Some(_) => format!(
                        "{wanted} is not in use (in use: {})",
                        mics.keys().cloned().collect::<Vec<_>>().join(", ")
                    ),
                });
            }
            mic = Some(wanted);
        }
        let mut d = s.duck.0.lock().unwrap();
        if let Some(v) = req["depth_db"].as_f64() {
            d.depth_db = (v as f32).clamp(3.0, 40.0);
        }
        if let Some(v) = req["threshold_db"].as_f64() {
            d.threshold_db = (v as f32).clamp(-60.0, -10.0);
        }
        if let Some(mic) = mic {
            d.mic = mic;
        }
        if req["agent"] != true {
            agent_hold::taken_over(&d.mic, agent_hold::Why::Duck);
        }
        d.agent = on && req["agent"] == true;
        d.on = on;
        // The mic stays open while ducking listens to it, in the mix or not.
        s.params.listen_to(on.then(|| s.params.channel(&d.mic)).flatten());
        drop(d);
        s.duck.1.notify_one();
        crate::events::kick();
    }
    Ok(duck_json(s))
}

pub(super) fn duck_json(s: &Shared) -> Value {
    let d = s.duck.0.lock().unwrap();
    json!({
        "on": d.on,
        "mic": d.mic,
        "agent": d.agent,
        "depth_db": d.depth_db,
        "threshold_db": d.threshold_db,
        "talking": d.talking,
        "gain_db": d.gain_db,
    })
}

pub(super) fn ducker(s: Arc<Shared>) {
    loop {
        let mut d = s.duck.0.lock().unwrap();
        while !d.on {
            d = s.duck.1.wait(d).unwrap();
        }
        drop(d);
        listen(&s);
    }
}

/// Follow the mic until ducking is off and the music is back.
fn listen(s: &Shared) {
    let p = &*s.params;
    let mut env = Envelope::default();
    let mut seen = s.history.lock().unwrap().back().map_or(0, |(q, _)| *q);
    let mut last = Instant::now();
    loop {
        std::thread::sleep(TICK);
        let dt = last.elapsed().as_secs_f32() * 1000.0;
        last = Instant::now();
        let (mut on, mic, depth, threshold) = {
            let d = s.duck.0.lock().unwrap();
            (d.on, d.mic.clone(), d.depth_db, d.threshold_db)
        };
        // The lane was removed: nobody to listen to.
        if on && !s.mics.lock().unwrap().contains_key(&mic) {
            s.duck.0.lock().unwrap().on = false;
            p.listen_to(None);
            on = false;
        }
        let level = p.channel(&mic).filter(|c| on && !p.is_muted(*c)).map_or(0.0f32, |c| {
            let h = s.history.lock().unwrap();
            let peak = h
                .iter()
                .rev()
                .take_while(|(q, _)| *q > seen)
                .fold(0.0f32, |m, (_, b)| m.max(b.ch_peak[c][0]).max(b.ch_peak[c][1]));
            seen = h.back().map_or(seen, |(q, _)| *q);
            peak
        });
        if !on {
            env.hold_ms = 0.0;
        }
        let gain = env.step(dt, linear_to_db(level), threshold, depth);
        p.set_duck(db_to_linear(gain));
        let mut d = s.duck.0.lock().unwrap();
        d.gain_db = gain;
        d.talking = env.hold_ms > 0.0;
        if !d.on && gain == 0.0 {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(e: &mut Envelope, ms: usize, level: f32) -> f32 {
        (0..ms / 10).for_each(|_| {
            e.step(10.0, level, -36.0, 14.0);
        });
        e.gain_db
    }

    #[test]
    fn talking_turns_the_music_down_and_silence_brings_it_back() {
        let mut e = Envelope::default();
        assert_eq!(run(&mut e, 1000, -50.0), 0.0, "room noise is not talking");
        assert!((run(&mut e, 70, -20.0) + 14.0).abs() < 0.01, "down within a syllable");
        assert!((run(&mut e, 400, -60.0) + 14.0).abs() < 0.01, "held between words");
        let rising = run(&mut e, 400, -60.0);
        assert!(rising > -14.0 && rising < 0.0);
        assert_eq!(run(&mut e, 700, -60.0), 0.0);
    }

    #[test]
    fn a_smaller_depth_while_talking_comes_up_smoothly() {
        let mut e = Envelope::default();
        run(&mut e, 100, -20.0);
        let g = e.step(10.0, -20.0, -36.0, 6.0);
        assert!(g > -14.0 && g < -13.0, "{g}");
        (0..200).for_each(|_| {
            e.step(10.0, -20.0, -36.0, 6.0);
        });
        assert_eq!(e.gain_db, -6.0);
    }
}
