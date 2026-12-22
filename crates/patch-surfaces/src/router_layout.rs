//! The Router's picture: where its
//! cards stand, how the cables run between them and what a click hits.
//! Plain numbers in logical pixels, no toolkit: `app/router.rs` fills the
//! [`Graph`] from the provider and shows the [`Layout`].

/// What a cable carries, and so its colour.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Signal {
    Dj,
    #[default]
    Apps,
    Voice,
    Main,
    Cue,
}

impl Signal {
    pub const ALL: [Signal; 5] = [Signal::Dj, Signal::Apps, Signal::Voice, Signal::Main, Signal::Cue];
    pub fn label(self) -> &'static str {
        ["DJ", "Apps", "Voice", "Main", "Cue"][self as usize]
    }
}

/// The four stages sound goes through.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Stage {
    Source,
    Channel,
    Mix,
    Output,
}

/// One pair or channel of an output device, or one MIDI port.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Port {
    pub id: String,
    pub label: String,
    /// A MIDI output: its dot is on the card's right edge.
    pub out: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Unit {
    pub id: String,
    pub stage: Stage,
    pub signal: Signal,
    pub ports: Vec<Port>,
}

/// A connection between two units (indices into [`Graph::units`]).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Cable {
    pub from: usize,
    pub to: usize,
    /// The port at each end, when the unit has ports.
    pub from_port: Option<usize>,
    pub to_port: Option<usize>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Graph {
    pub units: Vec<Unit>,
    pub cables: Vec<Cable>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Frame {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Frame {
    pub fn mid(&self) -> f32 {
        self.y + self.h / 2.0
    }
    fn holds(&self, x: f32, y: f32) -> bool {
        x >= self.x && x <= self.x + self.w && y >= self.y && y <= self.y + self.h
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Row {
    pub unit: usize,
    pub port: usize,
    pub frame: Frame,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layout {
    /// One per unit, in the graph's order.
    pub cards: Vec<Frame>,
    /// The column each unit stands in.
    pub cols: Vec<usize>,
    pub rows: Vec<Row>,
    /// One polyline per cable, in the graph's order.
    pub routes: Vec<Vec<(f32, f32)>>,
    pub heads: Vec<(f32, &'static str)>,
    pub col_w: f32,
    /// A whole card's height (an unused one is shorter).
    pub card_h: f32,
    pub height: f32,
}

/// What the window asks for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub width: f32,
    /// The theme's base type size: the cards grow with it.
    pub fs: f32,
    /// Show every output's pairs and single channels.
    pub split: bool,
}

/// Under this width Mix and Outputs share the last column.
pub const NARROW: f32 = 640.0;
/// How near a click must be to a cable.
pub const REACH: f32 = 7.0;
/// The bend's radius.
const BEND: f32 = 7.0;

/// Whether a unit has a cable at either end.
pub fn used(g: &Graph, unit: usize) -> bool {
    g.cables.iter().any(|c| c.from == unit || c.to == unit)
}

/// The audio graph in three or four columns.
pub fn audio(g: &Graph, v: View) -> Layout {
    let narrow = v.width < NARROW;
    let cols = if narrow { 3 } else { 4 };
    let pad = if narrow { 12.0 } else { 20.0 };
    let gap = if narrow { 28.0 } else { (v.width * 0.055).max(44.0) };
    let width = v.width.max(240.0);
    // Narrow, the rail from the mix to the outputs runs at the right edge.
    let right = if narrow { 26.0 } else { pad };
    let cw = ((width - pad - right - (cols - 1) as f32 * gap) / cols as f32).min(300.0).floor();
    // A very wide window spreads the columns, not the cards.
    let gap = (width - pad - right - cols as f32 * cw) / (cols - 1) as f32;
    let col_x = |c: usize| (pad + c as f32 * (cw + gap)).round();
    let card_h = (v.fs * 4.3).round();
    let idle_h = (v.fs * 2.5).round();
    let row_h = (v.fs * 1.75).round();
    let space = if narrow { 10.0 } else { 14.0 };
    let col_of = |u: &Unit| match u.stage {
        Stage::Source => 0,
        Stage::Channel => 1,
        Stage::Mix => 2,
        Stage::Output => cols - 1,
    };
    let unit_col: Vec<usize> = g.units.iter().map(col_of).collect();
    let skips = |c: &Cable| unit_col[c.to] > unit_col[c.from] + 1;
    let over = g.cables.iter().filter(|c| skips(c)).count();
    let head = (v.fs * 2.9).round();
    let top = head + if over > 0 { over as f32 * 9.0 + 8.0 } else { 0.0 };

    let mut cards = vec![Frame::default(); g.units.len()];
    let mut rows = Vec::new();
    let mut height = top;
    for c in 0..cols {
        // (unused last, outputs under the mix when they share, where the
        // feeders stand, the provider's order)
        let mut order: Vec<(bool, bool, f32, Signal, usize)> = (0..g.units.len())
            .filter(|i| unit_col[*i] == c)
            .map(|i| {
                let feeds: Vec<f32> = g
                    .cables
                    .iter()
                    .filter(|e| e.to == i && unit_col[e.from] < c)
                    .map(|e| cards[e.from].y)
                    .collect();
                let want = if feeds.is_empty() { 0.0 } else { feeds.iter().sum::<f32>() / feeds.len() as f32 };
                let below = narrow && g.units[i].stage == Stage::Output;
                (!used(g, i), below, want, g.units[i].signal, i)
            })
            .collect();
        order.sort_by(|a, b| {
            (a.0, a.1).cmp(&(b.0, b.1)).then(a.2.total_cmp(&b.2)).then(a.3.cmp(&b.3)).then(a.4.cmp(&b.4))
        });
        let mut y = top;
        for (idle, below, want, _, i) in order {
            let u = &g.units[i];
            let ports = if v.split && u.stage == Stage::Output { u.ports.len() } else { 0 };
            let base = if idle { idle_h } else { card_h };
            let h = base + ports as f32 * row_h;
            if !idle && !below {
                y = y.max(want);
            }
            cards[i] = Frame { x: col_x(c), y, w: cw, h };
            for port in 0..ports {
                rows.push(Row {
                    unit: i,
                    port,
                    frame: Frame { x: col_x(c), y: y + base + port as f32 * row_h, w: cw, h: row_h },
                });
            }
            y += h + space;
        }
        height = height.max(y);
    }

    let row = |unit: usize, port: Option<usize>| rows.iter().find(|r| r.unit == unit && Some(r.port) == port).map(|r| r.frame);
    // The head of a card: cables leave and arrive there, above its rows.
    let face = |i: usize| {
        let h = if used(g, i) { card_h } else { idle_h };
        Frame { h, ..cards[i] }
    };
    // Cables into one card spread over its edge in the order they come from.
    let mut arrive = vec![0.0f32; g.cables.len()];
    for i in 0..g.units.len() {
        let mut into: Vec<usize> = (0..g.cables.len()).filter(|e| g.cables[*e].to == i).collect();
        into.sort_by(|a, b| {
            let y = |e: &usize| cards[g.cables[*e].from].y;
            y(a).total_cmp(&y(b)).then(a.cmp(b))
        });
        let n = into.len() as f32;
        let step = if n > 1.0 { (9.0f32).min((card_h - 14.0) / (n - 1.0)) } else { 0.0 };
        for (k, e) in into.iter().enumerate() {
            let off = (k as f32 - (n - 1.0) / 2.0) * step;
            arrive[*e] = match row(i, g.cables[*e].to_port) {
                Some(r) => r.mid() + off.clamp(-5.0, 5.0),
                None => face(i).mid() + off,
            };
        }
    }
    let ends: Vec<End> = g
        .cables
        .iter()
        .enumerate()
        .map(|(e, c)| End {
            from: (cards[c.from].x + cw, face(c.from).mid()),
            to: (cards[c.to].x, arrive[e]),
            a: unit_col[c.from],
            b: unit_col[c.to],
        })
        .collect();
    let routes = run(&ends, gap, cw, head - 2.0);
    let names: &[&'static str] = if narrow {
        &["SOURCES", "CHANNELS", "MIX / OUT"]
    } else {
        &["SOURCES", "CHANNELS", "MIX", "OUTPUTS"]
    };
    Layout {
        cards,
        cols: unit_col,
        rows,
        routes,
        heads: names.iter().enumerate().map(|(c, n)| (col_x(c), *n)).collect(),
        col_w: cw,
        card_h,
        height: height.ceil(),
    }
}

/// MIDI: what sends on the left, what receives on the right, a row a port.
pub fn midi(g: &Graph, v: View) -> Layout {
    let narrow = v.width < NARROW;
    let pad = if narrow { 12.0 } else { 20.0 };
    let width = v.width.max(240.0);
    let cw = ((width - 2.0 * pad) * 0.4).min(360.0).floor();
    let gap = width - 2.0 * pad - 2.0 * cw;
    let col_x = |c: usize| (pad + c as f32 * (cw + gap)).round();
    let name_h = (v.fs * 2.5).round();
    let row_h = (v.fs * 1.9).round();
    let top = (v.fs * 2.9).round();
    let cols: Vec<usize> = g.units.iter().map(|u| usize::from(u.stage != Stage::Source)).collect();
    let mut cards = vec![Frame::default(); g.units.len()];
    let mut rows = Vec::new();
    let mut next = [top; 2];
    for (i, u) in g.units.iter().enumerate() {
        let c = cols[i];
        let f = Frame { x: col_x(c), y: next[c], w: cw, h: name_h + u.ports.len() as f32 * row_h };
        for port in 0..u.ports.len() {
            rows.push(Row { unit: i, port, frame: Frame { y: f.y + name_h + port as f32 * row_h, h: row_h, ..f } });
        }
        cards[i] = f;
        next[c] += f.h + 12.0;
    }
    let mid = |unit: usize, port: Option<usize>| {
        rows.iter().find(|r| r.unit == unit && Some(r.port) == port).map_or(cards[unit].mid(), |r| r.frame.mid())
    };
    let ends: Vec<End> = g
        .cables
        .iter()
        .map(|c| End {
            from: (cards[c.from].x + cw, mid(c.from, c.from_port)),
            to: (cards[c.to].x, mid(c.to, c.to_port)),
            a: 0,
            b: 1,
        })
        .collect();
    let routes = run(&ends, gap, cw, top);
    Layout {
        cards,
        cols,
        rows,
        routes,
        heads: vec![(col_x(0), "FROM"), (col_x(1), "TO")],
        col_w: cw,
        card_h: name_h,
        height: next[0].max(next[1]).ceil(),
    }
}

/// A cable's two ends and the columns they are in.
struct End {
    from: (f32, f32),
    to: (f32, f32),
    a: usize,
    b: usize,
}

/// Right-angled runs that share a gap without lying on each other: the
/// further a cable climbs or falls, the further right its vertical.
fn run(ends: &[End], gap: f32, col_w: f32, corridor: f32) -> Vec<Vec<(f32, f32)>> {
    let (mut skip, mut side) = (0, 0);
    ends.iter()
        .enumerate()
        .map(|(i, e)| {
            let (x1, y1) = e.from;
            let (x2, y2) = e.to;
            if e.a == e.b {
                // Within a column: down a rail beside the cards and in again
                // from the right.
                side += 1;
                let edge = x2 + col_w;
                let x = x1 + 5.0 + (side as f32 * 4.0).min((gap / 2.0).min(13.0));
                let y2 = if (y2 - y1).abs() < 14.0 { y2 + 12.0 } else { y2 };
                return vec![(x1, y1), (x, y1), (x, y2), (edge, y2)];
            }
            if e.b > e.a + 1 {
                // Past a column: over the top of the cards.
                let k = skip as f32;
                skip += 1;
                let y = corridor + k * 9.0;
                let (xa, xb) = (x1 + 7.0 + (k * 3.0).min(gap / 3.0), x2 - 8.0 - (k * 3.0).min(gap / 3.0));
                return vec![(x1, y1), (xa, y1), (xa, y), (xb, y), (xb, y2), (x2, y2)];
            }
            if (y1 - y2).abs() < 1.5 {
                return vec![(x1, y1), (x2, y1)];
            }
            let mut lanes: Vec<(f32, usize)> = ends
                .iter()
                .enumerate()
                .filter(|(_, o)| o.a == e.a && o.b == o.a + 1 && (o.from.1 - o.to.1).abs() >= 1.5)
                .map(|(k, o)| ((o.from.1 - o.to.1).abs(), k))
                .collect();
            lanes.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
            let n = lanes.len() as f32;
            let k = lanes.iter().position(|l| l.1 == i).unwrap_or(0) as f32;
            let step = (9.0f32).min((gap - 16.0).max(1.0) / n.max(1.0));
            let x = x1 + gap / 2.0 + (k - (n - 1.0) / 2.0) * step;
            vec![(x1, y1), (x, y1), (x, y2), (x2, y2)]
        })
        .collect()
}

/// The box a cable is drawn in: its points and room for the stroke.
pub fn bounds(route: &[(f32, f32)]) -> Frame {
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for (x, y) in route {
        x0 = x0.min(*x);
        y0 = y0.min(*y);
        x1 = x1.max(*x);
        y1 = y1.max(*y);
    }
    if route.is_empty() {
        return Frame::default();
    }
    let (x, y) = ((x0 - 3.0).floor(), (y0 - 3.0).floor());
    Frame { x, y, w: (x1 + 3.0).ceil() - x, h: (y1 + 3.0).ceil() - y }
}

/// The polyline with rounded corners, as path commands.
pub fn commands(route: &[(f32, f32)]) -> String {
    use std::fmt::Write as _;
    let Some(first) = route.first() else { return String::new() };
    let mut d = format!("M {:.1} {:.1}", first.0, first.1);
    let len = |p: (f32, f32), q: (f32, f32)| (p.0 - q.0).hypot(p.1 - q.1);
    for w in route.windows(3) {
        let (a, b, c) = (w[0], w[1], w[2]);
        let r = BEND.min(len(a, b) / 2.0).min(len(b, c) / 2.0);
        let toward = |q: (f32, f32)| {
            let l = len(b, q).max(1e-3);
            (b.0 + (q.0 - b.0) * r / l, b.1 + (q.1 - b.1) * r / l)
        };
        let (p, q) = (toward(a), toward(c));
        let _ = write!(d, " L {:.1} {:.1} Q {:.1} {:.1} {:.1} {:.1}", p.0, p.1, b.0, b.1, q.0, q.1);
    }
    if let Some(last) = route.last().filter(|_| route.len() > 1) {
        let _ = write!(d, " L {:.1} {:.1}", last.0, last.1);
    }
    d
}

/// The middle of a cable's longest stretch: where its × sits.
pub fn middle(route: &[(f32, f32)]) -> (f32, f32) {
    route
        .windows(2)
        .max_by(|a, b| {
            let l = |w: &[(f32, f32)]| (w[0].0 - w[1].0).hypot(w[0].1 - w[1].1);
            l(a).total_cmp(&l(b))
        })
        .map_or((0.0, 0.0), |w| ((w[0].0 + w[1].0) / 2.0, (w[0].1 + w[1].1) / 2.0))
}

/// The cable at a point, if one is near enough.
pub fn cable_at(l: &Layout, x: f32, y: f32) -> Option<usize> {
    let near = |route: &Vec<(f32, f32)>| {
        route
            .windows(2)
            .map(|w| {
                let ((ax, ay), (bx, by)) = (w[0], w[1]);
                let (dx, dy) = (bx - ax, by - ay);
                let t = (((x - ax) * dx + (y - ay) * dy) / (dx * dx + dy * dy).max(1e-6)).clamp(0.0, 1.0);
                (x - ax - t * dx).hypot(y - ay - t * dy)
            })
            .fold(f32::MAX, f32::min)
    };
    l.routes
        .iter()
        .enumerate()
        .map(|(i, r)| (near(r), i))
        .filter(|(d, _)| *d <= REACH)
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, i)| i)
}

/// The unit at a point, and the port row there.
pub fn unit_at(l: &Layout, x: f32, y: f32) -> Option<(usize, Option<usize>)> {
    if let Some(r) = l.rows.iter().find(|r| r.frame.holds(x, y)) {
        return Some((r.unit, Some(r.port)));
    }
    l.cards.iter().position(|f| f.holds(x, y)).map(|u| (u, None))
}

/// The cables the signal through `unit` takes, before and after it.
pub fn path(g: &Graph, unit: usize) -> Vec<bool> {
    let mut on = vec![false; g.cables.len()];
    for down in [true, false] {
        let mut reach = vec![unit];
        while let Some(u) = reach.pop() {
            for (i, c) in g.cables.iter().enumerate() {
                let (here, there) = if down { (c.from, c.to) } else { (c.to, c.from) };
                if here == u && !on[i] {
                    on[i] = true;
                    reach.push(there);
                }
            }
        }
    }
    on
}

/// Where an arrow key goes: along a cable when there is one that way,
/// else to the nearest card of the next column; up and down in a column.
pub fn step(g: &Graph, l: &Layout, at: usize, dx: i32, dy: i32) -> Option<usize> {
    let here = l.cards.get(at)?;
    let near = |a: &usize, b: &usize| {
        let d = |i: &usize| (l.cards[*i].y - here.y).abs();
        d(a).total_cmp(&d(b)).then(a.cmp(b))
    };
    if dx != 0 {
        let along = g.cables.iter().filter_map(|c| match dx > 0 {
            true => (c.from == at).then_some(c.to),
            false => (c.to == at).then_some(c.from),
        });
        if let Some(u) = along.min_by(near) {
            return Some(u);
        }
        let col = l.cols[at] as i32 + dx.signum();
        return (0..l.cards.len()).filter(|i| l.cols[*i] as i32 == col).min_by(near);
    }
    (0..l.cards.len())
        .filter(|i| l.cols[*i] == l.cols[at] && if dy > 0 { l.cards[*i].y > here.y } else { l.cards[*i].y < here.y })
        .min_by(near)
}

#[cfg(test)]
mod tests {
    use super::*;
    use Stage::{Channel, Mix, Output, Source};

    fn unit(id: &str, stage: Stage, signal: Signal, ports: usize) -> Unit {
        let ports = (0..ports).map(|i| Port { id: format!("{id}:{i}"), label: format!("{i}"), out: false }).collect();
        Unit { id: id.into(), stage, signal, ports }
    }

    fn cable(from: usize, to: usize) -> Cable {
        Cable { from, to, ..Default::default() }
    }

    /// Decks, browser, alerts and a mic through booth, bus and lane into
    /// the program; the cue off; two outputs, one unused.
    fn patch() -> Graph {
        Graph {
            units: vec![
                unit("browser", Source, Signal::Apps, 0),
                unit("alerts", Source, Signal::Apps, 0),
                unit("deck-a", Source, Signal::Dj, 0),
                unit("deck-b", Source, Signal::Dj, 0),
                unit("mic", Source, Signal::Voice, 0),
                unit("spare-mic", Source, Signal::Voice, 0),
                unit("bus", Channel, Signal::Apps, 0),
                unit("booth", Channel, Signal::Dj, 0),
                unit("lane", Channel, Signal::Voice, 0),
                unit("program", Mix, Signal::Main, 0),
                unit("cue", Mix, Signal::Cue, 0),
                unit("blue", Output, Signal::Main, 3),
                unit("board", Output, Signal::Apps, 3),
            ],
            cables: vec![
                cable(0, 6),
                cable(1, 6),
                cable(2, 7),
                cable(3, 7),
                cable(4, 8),
                cable(6, 9),
                cable(7, 9),
                cable(8, 9),
                Cable { from: 9, to: 11, from_port: None, to_port: Some(0) },
            ],
        }
    }

    fn views() -> impl Iterator<Item = View> {
        [300.0, 420.0, 560.0, 639.0, 640.0, 800.0, 1100.0, 1600.0, 3840.0]
            .into_iter()
            .flat_map(|width| [(13.0, false), (13.0, true), (18.0, true)].map(|(fs, split)| View { width, fs, split }))
    }

    fn apart(frames: &[Frame]) {
        for (i, a) in frames.iter().enumerate() {
            for b in &frames[i + 1..] {
                let over = a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h;
                assert!(!over, "{a:?} lies on {b:?}");
            }
        }
    }

    #[test]
    fn every_card_fits_the_window_and_none_overlap() {
        for v in views() {
            let l = audio(&patch(), v);
            apart(&l.cards);
            for f in &l.cards {
                assert!(f.x >= 0.0 && f.x + f.w <= v.width + 1.0, "{f:?} in {v:?}");
                assert!(f.y >= 0.0 && f.y + f.h <= l.height, "{f:?} in {}", l.height);
                assert!(f.w >= 60.0, "{f:?} is too thin in {v:?}");
            }
            assert_eq!(l.rows.len(), if v.split { 6 } else { 0 });
            for r in &l.rows {
                let c = l.cards[r.unit];
                assert!(r.frame.y >= c.y && r.frame.y + r.frame.h <= c.y + c.h + 0.5);
            }
        }
    }

    #[test]
    fn cables_are_square_and_stay_in_the_window() {
        for v in views() {
            let mut g = patch();
            // One that skips the mix, one within a column.
            g.cables.push(cable(0, 12));
            g.units.push(unit("gate", Channel, Signal::Voice, 0));
            g.cables.push(cable(8, 13));
            let l = audio(&g, v);
            for (r, c) in l.routes.iter().zip(&g.cables) {
                for p in r {
                    assert!(p.0 >= 0.0 && p.0 <= v.width.max(240.0) && p.1 >= 0.0 && p.1 <= l.height, "{p:?} of {c:?} in {v:?}");
                }
                for w in r.windows(2) {
                    assert!((w[0].0 - w[1].0).abs() < 0.01 || (w[0].1 - w[1].1).abs() < 0.01, "{w:?} slants");
                }
                let b = bounds(r);
                assert!(r.iter().all(|p| b.holds(p.0, p.1)));
                assert!(commands(r).starts_with("M "));
            }
        }
    }

    #[test]
    fn cables_in_a_gap_keep_apart() {
        let g = patch();
        let l = audio(&g, View { width: 1200.0, fs: 13.0, split: false });
        let uprights: Vec<f32> = l.routes.iter().filter(|r| r.len() == 4).map(|r| r[1].0).collect();
        for (i, a) in uprights.iter().enumerate() {
            for b in &uprights[i + 1..] {
                assert!((a - b).abs() > 2.0, "two uprights at {a}");
            }
        }
        // Into the program from three channels: three places on its edge.
        let mut ends: Vec<f32> = (5..8).map(|e| l.routes[e].last().unwrap().1).collect();
        ends.sort_by(f32::total_cmp);
        assert!(ends[1] - ends[0] > 5.0 && ends[2] - ends[1] > 5.0);
    }

    #[test]
    fn unused_units_go_to_the_bottom() {
        let l = audio(&patch(), View { width: 1200.0, fs: 13.0, split: false });
        let spare = l.cards[5];
        assert!(l.cards[..5].iter().all(|f| f.y < spare.y));
        assert!(spare.h < l.cards[0].h, "an unused card is smaller");
        assert!(l.cards[10].y > l.cards[9].y, "the cue is off: under the program");
        // Decks first, whatever order the provider gave.
        assert!(l.cards[2].y < l.cards[0].y);
    }

    #[test]
    fn a_click_finds_the_cable_and_the_card() {
        let g = patch();
        for split in [false, true] {
            let l = audio(&g, View { width: 1100.0, fs: 13.0, split });
            for (i, r) in l.routes.iter().enumerate() {
                let end = r[r.len() - 1];
                assert_eq!(cable_at(&l, end.0 - 3.0, end.1 + 1.0), Some(i), "{split}");
            }
            for (i, f) in l.cards.iter().enumerate() {
                assert_eq!(unit_at(&l, f.x + 4.0, f.y + 4.0), Some((i, None)));
            }
            assert_eq!(unit_at(&l, 1.0, 1.0), None);
            assert_eq!(cable_at(&l, 1.0, 1.0), None);
        }
        let l = audio(&g, View { width: 1100.0, fs: 13.0, split: true });
        let r = l.rows.iter().find(|r| r.unit == 12 && r.port == 2).unwrap();
        assert_eq!(unit_at(&l, r.frame.x + 5.0, r.frame.mid()), Some((12, Some(2))));
    }

    #[test]
    fn the_path_is_what_feeds_it_and_where_it_goes() {
        let g = patch();
        let on = path(&g, 2);
        let names: Vec<usize> = (0..on.len()).filter(|i| on[*i]).collect();
        assert_eq!(names, vec![2, 6, 8], "deck A, booth, program");
        let on = path(&g, 9);
        assert!(on.iter().all(|b| *b), "everything is on the program's path");
        assert!(path(&g, 10).iter().all(|b| !*b));
    }

    #[test]
    fn arrows_follow_the_cables() {
        let g = patch();
        let l = audio(&g, View { width: 1100.0, fs: 13.0, split: false });
        assert_eq!(step(&g, &l, 2, 1, 0), Some(7));
        assert_eq!(step(&g, &l, 7, 1, 0), Some(9));
        assert_eq!(step(&g, &l, 9, 1, 0), Some(11));
        assert_eq!(step(&g, &l, 11, 1, 0), None);
        assert_eq!(step(&g, &l, 2, 0, -1), None, "the top");
        assert_eq!(step(&g, &l, 2, 0, 1), Some(3));
        // Every card can be reached from the first one.
        let (mut seen, mut next) = (vec![false; l.cards.len()], vec![2]);
        while let Some(u) = next.pop() {
            if std::mem::replace(&mut seen[u], true) {
                continue;
            }
            for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                next.extend(step(&g, &l, u, dx, dy));
            }
        }
        assert!(seen.iter().all(|s| *s), "{seen:?}");
    }

    #[test]
    fn midi_stands_in_two_columns() {
        let mut g = Graph {
            units: vec![unit("keys", Source, Signal::Voice, 2), unit("synth", Output, Signal::Voice, 3), unit("thru", Source, Signal::Voice, 1)],
            cables: vec![Cable { from: 0, to: 1, from_port: Some(1), to_port: Some(2) }],
        };
        g.units[0].ports[0].out = true;
        for v in views() {
            let l = midi(&g, v);
            apart(&l.cards);
            assert_eq!(l.rows.len(), 6);
            assert!(l.cards.iter().all(|f| f.x + f.w <= v.width.max(240.0)));
            let out = l.rows.iter().find(|r| r.unit == 0 && r.port == 1).unwrap().frame;
            assert_eq!(l.routes[0][0], (out.x + out.w, out.mid()));
        }
    }

    #[test]
    fn an_empty_graph_draws_nothing() {
        for v in views() {
            let l = audio(&Graph::default(), v);
            assert!(l.cards.is_empty() && l.routes.is_empty() && l.height > 0.0);
            assert!(midi(&Graph::default(), v).cards.is_empty());
        }
        assert_eq!(commands(&[]), "");
        assert_eq!(bounds(&[]), Frame::default());
        assert_eq!(step(&Graph::default(), &Layout::default(), 0, 1, 0), None);
    }
}
