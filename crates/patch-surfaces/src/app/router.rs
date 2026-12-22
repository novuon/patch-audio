//! The Router: the provider's
//! nodes and routes as units and cables, what each window shows of them, and
//! what its clicks, drags and keys do. What may be connected is only ever
//! the provider's word (`targets`, `edge_removable`); `router_layout` places
//! everything.

use super::*;
use crate::router_layout::{self as place, Cable, Graph, Layout, Port, Signal, Stage, Unit};

const DECKS: [&str; 2] = ["engine.deck-a", "engine.deck-b"];
const BOOTH: &str = "engine.dj-mixer";
const BUS: &str = "patch";
const PROGRAM: &str = "engine.program";
const CUE: &str = "engine.cue";
const UNDO: usize = 50;

/// What a unit says and can do, beside its place in the graph.
#[derive(Clone, Debug, Default, PartialEq)]
struct Info {
    name: String,
    detail: String,
    muted: bool,
    /// The Mixer strip with its fader and mute.
    strip: Option<String>,
    /// The strips its level is read from (the loudest).
    meters: Vec<String>,
    /// (id, name, current), as the provider gives them.
    targets: Vec<(String, String, bool)>,
    virtual_id: i32,
    channels: u16,
}

/// A cable's two provider ids (an output's pair has its own).
#[derive(Clone, Debug, PartialEq)]
struct Link {
    from: String,
    to: String,
    removable: bool,
    muted: bool,
    signal: Signal,
    /// The MIDI link's number.
    midi: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Picture {
    graph: Graph,
    info: Vec<Info>,
    links: Vec<Link>,
}

impl Picture {
    /// The unit (and its port) an id belongs to.
    fn find(&self, id: &str) -> Option<(usize, Option<usize>)> {
        let id = if matches!(id, "master" | "output") { PROGRAM } else { id };
        self.graph.units.iter().position(|u| u.id == id).map(|u| (u, None)).or_else(|| {
            self.graph
                .units
                .iter()
                .enumerate()
                .find_map(|(i, u)| Some((i, Some(u.ports.iter().position(|p| p.id == id)?))))
        })
    }

    /// Where `from` could go on this unit: the pair aimed at, or the one it
    /// uses there already, or the first it may have.
    fn target(&self, from: usize, unit: usize, port: Option<usize>) -> Option<&(String, String, bool)> {
        let here = |t: &&(String, String, bool)| self.find(&t.0).is_some_and(|(u, p)| u == unit && (port.is_none() || p == port));
        let targets = &self.info[from].targets;
        targets.iter().filter(here).find(|t| t.2).or_else(|| targets.iter().find(here))
    }

    fn name(&self, unit: usize, port: Option<usize>) -> String {
        match port.and_then(|p| self.graph.units[unit].ports.get(p)) {
            Some(p) => format!("{} · {}", self.info[unit].name, p.label),
            None => self.info[unit].name.clone(),
        }
    }

    /// Why a cable from `from` can't end on `to`.
    fn why(&self, from: usize, to: usize) -> String {
        let (f, t) = (&self.graph.units[from], &self.graph.units[to]);
        let name = &self.info[from].name;
        let feeds = self.graph.cables.iter().find(|c| c.from == from).map(|c| &self.info[c.to].name);
        if f.stage == Stage::Output {
            return format!("{name} is where the sound ends.");
        }
        if t.stage <= f.stage {
            return format!("{name} can't go back to {}.", self.info[to].name);
        }
        if f.id == CUE {
            return "Headphone Cue needs its own stereo pair, not one the main mix uses.".into();
        }
        match feeds {
            Some(feeds) if self.info[from].targets.iter().filter(|t| !t.2).count() == 0 => {
                format!("{name} always goes to {feeds}.")
            }
            Some(_) if t.stage > Stage::Channel && f.stage == Stage::Source => {
                format!("{name} is mixed first: it can't go straight to {}.", self.info[to].name)
            }
            _ => format!("{name} can't go to {}.", self.info[to].name),
        }
    }

    /// Whether a cable that can't be taken off can at least go elsewhere
    /// (a deck always plays to the Booth, with or without the Cue).
    fn movable(&self, link: usize) -> bool {
        !DECKS.contains(&self.links[link].from.as_str())
            && self.info[self.graph.cables[link].from].targets.iter().any(|t| !t.2 && self.find(&t.0).is_some())
    }

    /// Why a cable that can't be taken off stays.
    fn fixed(&self, link: usize) -> String {
        let c = self.graph.cables[link];
        let (from, to) = (&self.info[c.from].name, &self.info[c.to].name);
        if self.movable(link) {
            return format!("{from} always plays somewhere: connect it elsewhere to move it.");
        }
        format!("{from} always goes to {to}.")
    }
}

/// "BLUE USB Audio 2.0" of "BLUE USB Audio 2.0 Analog Stereo": every
/// device has such an ending, and a card has no room for it.
fn short_device(name: &str) -> &str {
    [" Analog Stereo", " Digital Stereo (IEC958)", " Digital Stereo (HDMI)", " Analog Surround 5.1", " Pro", " Mono", " Stereo"]
        .iter()
        .find_map(|end| name.strip_suffix(end))
        .filter(|s| !s.is_empty())
        .unwrap_or(name)
}

/// The provider's audio graph as the Router shows it.
fn audio_picture(p: &dyn AudioProvider, describe: &dyn Fn(&Node) -> String) -> Picture {
    let nodes = p.nodes();
    let routes = p.routes();
    let strips = p.strips();
    let virtuals = p.virtual_devices();
    let rows = crate::device_rows::device_rows(&nodes.iter().map(|n| (n.kind, n.name)).collect::<Vec<_>>());
    let kind = |id: &str| nodes.iter().find(|n| n.id == id).map(|n| n.kind);
    let mut pic = Picture::default();
    let mut device: HashMap<u32, usize> = HashMap::new();
    for (n, row) in nodes.iter().zip(&rows) {
        let stage = match n.kind {
            NodeKind::Source => Stage::Source,
            NodeKind::Destination => Stage::Output,
            NodeKind::Processor if matches!(n.id, PROGRAM | CUE) => Stage::Mix,
            NodeKind::Processor if matches!(n.id, BUS | BOOTH) || n.id.starts_with("engine.mic-") => Stage::Channel,
            NodeKind::Processor => {
                let feeds = routes.iter().any(|r| r.from == n.id && kind(r.to) == Some(NodeKind::Processor));
                if feeds { Stage::Channel } else { Stage::Mix }
            }
        };
        if row.group > 0 {
            // One card per output device; its pairs and channels are ports.
            let unit = *device.entry(row.group).or_insert_with(|| {
                pic.graph.units.push(Unit { id: n.id.into(), stage, signal: Signal::Main, ports: vec![] });
                pic.info.push(Info { name: row.device.clone(), channels: n.channels, ..Default::default() });
                pic.graph.units.len() - 1
            });
            let whole = n.name.starts_with("Device · ");
            if whole {
                pic.graph.units[unit].id = n.id.into();
            } else {
                let label = n.name.split(" · ").next().unwrap_or(n.name).to_string();
                pic.graph.units[unit].ports.push(Port { id: n.id.into(), label, out: false });
            }
            continue;
        }
        let signal = match n.id {
            BOOTH => Signal::Dj,
            id if id.starts_with("engine.deck-") => Signal::Dj,
            PROGRAM | "master" => Signal::Main,
            CUE => Signal::Cue,
            id if id.starts_with("engine.mic-") => Signal::Voice,
            _ if stage == Stage::Source && matches!(n.role, NodeRole::HardwareIn { .. }) => Signal::Voice,
            _ => Signal::Apps,
        };
        pic.graph.units.push(Unit { id: n.id.into(), stage, signal, ports: vec![] });
        pic.info.push(Info { name: n.name.into(), channels: n.channels, ..Default::default() });
    }
    // Short device names, where they still tell the devices apart.
    let hardware = |u: &Unit| u.stage == Stage::Output || (u.stage == Stage::Source && u.signal == Signal::Voice);
    let full: Vec<String> = pic.info.iter().map(|i| i.name.clone()).collect();
    for (i, u) in pic.graph.units.iter().enumerate().filter(|(_, u)| hardware(u)) {
        let short = short_device(&full[i]);
        let same = (0..full.len()).any(|o| o != i && pic.graph.units[o].stage == u.stage && short_device(&full[o]) == short);
        if !same {
            pic.info[i].name = short.to_string();
        }
    }
    for r in &routes {
        let (Some((from, _)), Some((to, port))) = (pic.find(r.from), pic.find(r.to)) else { continue };
        pic.graph.cables.push(Cable { from, to, from_port: None, to_port: port });
        pic.links.push(Link {
            from: r.from.into(),
            to: r.to.into(),
            removable: p.edge_removable(r.from, r.to),
            muted: false,
            signal: Signal::Apps,
            midi: 0,
        });
    }
    // A microphone feeds the lane that listens to it.
    for n in nodes.iter().filter(|n| n.id.starts_with("engine.mic-")) {
        let NodeRole::HardwareIn { device } = n.role else { continue };
        let (Some((from, _)), Some((to, _))) = (pic.find(device), pic.find(n.id)) else { continue };
        if pic.graph.units[from].stage == Stage::Source && !pic.links.iter().any(|l| l.from == device && l.to == n.id) {
            pic.graph.cables.push(Cable { from, to, ..Default::default() });
            pic.links.push(Link { from: device.into(), to: n.id.into(), removable: false, muted: false, signal: Signal::Voice, midi: 0 });
        }
    }
    // Anything else between (a chain) carries what feeds it.
    for _ in 0..4 {
        for i in 0..pic.graph.units.len() {
            let u = &pic.graph.units[i];
            if u.signal != Signal::Apps || u.id == BUS || u.stage == Stage::Source {
                continue;
            }
            if let Some(s) = pic.graph.cables.iter().filter(|c| c.to == i).map(|c| pic.graph.units[c.from].signal).max() {
                pic.graph.units[i].signal = s;
            }
        }
    }
    for i in 0..pic.info.len() {
        let id = pic.graph.units[i].id.clone();
        let strip = if id == PROGRAM { "master" } else { id.as_str() };
        if let Some(s) = strips.iter().find(|s| s.node == strip) {
            pic.info[i].strip = Some(strip.into());
            pic.info[i].muted = s.mute;
        }
        pic.info[i].targets = p.targets(&id).into_iter().map(|(a, b, c)| (a.to_string(), b.to_string(), c)).collect();
        pic.info[i].virtual_id =
            virtuals.iter().find(|v| v.name == id).and_then(|v| i32::try_from(v.id).ok()).unwrap_or(0);
    }
    for (c, l) in pic.graph.cables.iter().zip(&mut pic.links) {
        l.muted = pic.info[c.from].muted;
        l.signal = if l.to == CUE { Signal::Cue } else { pic.graph.units[c.from].signal };
    }
    // Levels: its own strip, or what feeds it (the bus, an output).
    for i in 0..pic.info.len() {
        let own = pic.info[i].strip.clone();
        let reach = |i: usize, feeds: bool| -> Vec<String> {
            let near = pic.graph.cables.iter().filter(|c| if feeds { c.to == i } else { c.from == i });
            near.filter_map(|c| pic.info[if feeds { c.from } else { c.to }].strip.clone()).collect()
        };
        let used = place::used(&pic.graph, i);
        pic.info[i].meters = match own {
            _ if !used => vec![],
            Some(s) => vec![s],
            None if pic.graph.units[i].stage == Stage::Source => reach(i, false),
            None => reach(i, true),
        };
    }
    for i in 0..pic.info.len() {
        let u = &pic.graph.units[i];
        let node = nodes.iter().find(|n| n.id == u.id);
        let detail = match u.id.as_str() {
            _ if pic.info[i].muted => "Muted".to_string(),
            "system-sounds" => "Alerts".into(),
            BOOTH => "Decks + crossfader".into(),
            BUS => "Apps + system".into(),
            PROGRAM => "Main mix".into(),
            CUE if pic.graph.cables.iter().any(|c| c.from == i) => "Pre-listen".into(),
            CUE => "Off".into(),
            id if DECKS.contains(&id) || id.starts_with("engine.deck-") => "DJ deck".into(),
            id if id.starts_with("engine.mic-") => {
                let fed = pic.graph.cables.iter().find(|c| c.to == i).map(|c| pic.info[c.from].name.clone());
                fed.unwrap_or_else(|| "Voice channel".into())
            }
            _ if u.stage == Stage::Output => {
                let mut from: Vec<String> = vec![];
                for (c, l) in pic.graph.cables.iter().zip(&pic.links).filter(|(c, _)| c.to == i) {
                    let what = if pic.graph.units[c.from].stage == Stage::Mix { l.signal.label().to_string() } else { pic.info[c.from].name.clone() };
                    from.push(match c.to_port.and_then(|p| u.ports.get(p)) {
                        Some(p) => format!("{what} · {}", p.label),
                        None => what,
                    });
                }
                if from.is_empty() { "Not used".into() } else { from.join(", ") }
            }
            _ => match node.map(|n| &n.role) {
                Some(NodeRole::AppStream { process, .. }) if process.eq_ignore_ascii_case(&pic.info[i].name) => "Application".into(),
                Some(NodeRole::AppStream { process, .. }) => process.to_string(),
                Some(NodeRole::HardwareIn { .. }) => "Microphone or line in".into(),
                _ => node.map(describe).unwrap_or_default(),
            },
        };
        pic.info[i].detail = detail;
    }
    pic
}

/// The MIDI patchbay: a device that both sends and receives stands on
/// either side.
fn midi_picture(m: &MidiGraph) -> Picture {
    let mut pic = Picture::default();
    for n in &m.nodes {
        for (stage, ports, side) in [(Stage::Source, &n.outputs, "out"), (Stage::Output, &n.inputs, "in")] {
            if ports.is_empty() {
                continue;
            }
            pic.graph.units.push(Unit {
                id: format!("{side}:{}", n.id),
                stage,
                signal: Signal::Voice,
                ports: ports.iter().map(|p| Port { id: p.id.to_string(), label: p.label.clone(), out: side == "out" }).collect(),
            });
            pic.info.push(Info { name: n.label.clone(), ..Default::default() });
        }
    }
    for l in &m.links {
        let (Some((from, from_port)), Some((to, to_port))) = (pic.find(&l.out_port.to_string()), pic.find(&l.in_port.to_string())) else { continue };
        pic.graph.cables.push(Cable { from, to, from_port, to_port });
        pic.links.push(Link {
            from: l.out_port.to_string(),
            to: l.in_port.to_string(),
            removable: true,
            muted: false,
            signal: Signal::Voice,
            midi: l.id,
        });
    }
    pic
}

/// A step back: what each bus played to, or a MIDI cable made or cut.
#[derive(Clone, Debug, PartialEq)]
enum Undo {
    Audio { from: String, to: String, before: Vec<(String, Option<String>)> },
    Midi { out: i32, input: i32, made: bool },
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Show {
    #[default]
    Graph,
    Matrix,
    Midi,
}

/// One table of the matrix: who is in its lines and columns.
#[derive(Clone, Debug, Default, PartialEq)]
struct Table {
    title: &'static str,
    /// (unit, port)
    columns: Vec<(usize, Option<usize>)>,
    lines: Vec<usize>,
    /// (state, signal, the link)
    cells: Vec<Vec<(i32, Signal, Option<usize>)>>,
}

/// What can be connected to what, as tables: into the channels, and to the
/// outputs. Lines and columns with nothing in them are left out.
fn tables(pic: &Picture, split: bool) -> Vec<Table> {
    let g = &pic.graph;
    let ends = |stages: &[Stage]| -> Vec<(usize, Option<usize>)> {
        let mut out = vec![];
        for (i, u) in g.units.iter().enumerate().filter(|(_, u)| stages.contains(&u.stage)) {
            if split && !u.ports.is_empty() {
                out.extend((0..u.ports.len()).map(|p| (i, Some(p))));
            } else {
                out.push((i, None));
            }
        }
        out
    };
    let cell = |from: usize, (to, port): (usize, Option<usize>)| {
        let link = g.cables.iter().position(|c| c.from == from && c.to == to && (port.is_none() || c.to_port == port));
        if let Some(l) = link {
            let fixed = !pic.links[l].removable && !pic.movable(l);
            return (if fixed { 3 } else { 2 }, pic.links[l].signal, link);
        }
        let can = pic.target(from, to, port).is_some();
        (i32::from(can), g.units[from].signal, None)
    };
    let make = |title, from: &[Stage], to: &[Stage]| {
        let columns = ends(to);
        let lines: Vec<usize> = (0..g.units.len()).filter(|i| from.contains(&g.units[*i].stage)).collect();
        let cells: Vec<Vec<_>> = lines.iter().map(|l| columns.iter().map(|c| cell(*l, *c)).collect()).collect();
        let keep_line: Vec<bool> = cells.iter().map(|l: &Vec<(i32, Signal, Option<usize>)>| l.iter().any(|c| c.0 != 0)).collect();
        let keep_col: Vec<bool> = (0..columns.len()).map(|c| cells.iter().any(|l| l[c].0 != 0)).collect();
        let kept = |keep: &[bool], i: usize| keep[i];
        Table {
            title,
            columns: columns.into_iter().enumerate().filter(|(i, _)| kept(&keep_col, *i)).map(|(_, c)| c).collect(),
            lines: lines.into_iter().enumerate().filter(|(i, _)| kept(&keep_line, *i)).map(|(_, l)| l).collect(),
            cells: cells
                .into_iter()
                .enumerate()
                .filter(|(i, _)| kept(&keep_line, *i))
                .map(|(_, l)| l.into_iter().enumerate().filter(|(i, _)| kept(&keep_col, *i)).map(|(_, c)| c).collect())
                .collect(),
        }
    };
    [
        make("SOURCES TO CHANNELS", &[Stage::Source], &[Stage::Channel, Stage::Mix]),
        make("TO OUTPUTS", &[Stage::Source, Stage::Channel, Stage::Mix], &[Stage::Output]),
    ]
    .into_iter()
    .filter(|t| !t.lines.is_empty())
    .collect()
}

/// One Router window: what it shows and the models it draws from.
pub(super) struct RouterView {
    win: slint::Weak<PatchWindow>,
    size: Cell<(f32, f32)>,
    show: Cell<Show>,
    split: Cell<bool>,
    /// The chosen cable (its two ids).
    picked: RefCell<Option<(String, String)>>,
    /// The chosen MIDI port.
    port: RefCell<Option<String>>,
    /// The unit or port a cable is being dragged from.
    drag: RefCell<Option<String>>,
    over: Cell<Option<(usize, Option<usize>)>>,
    hover: Cell<Option<usize>>,
    said: RefCell<String>,
    /// Table, line, column.
    cursor: Cell<(usize, usize, usize)>,
    layout: RefCell<Layout>,
    shown_tables: RefCell<(Vec<Table>, (usize, usize, usize))>,
    cards: Rc<VecModel<RouterCard>>,
    rows: Rc<VecModel<RouterRow>>,
    cables: Rc<VecModel<RouterCable>>,
    heads: Rc<VecModel<RouterHead>>,
    levels: Rc<VecModel<f32>>,
    links: Rc<VecModel<RouterLink>>,
    /// Which cable each inspector line is.
    link_ix: RefCell<Vec<usize>>,
    choices: Rc<VecModel<SharedString>>,
    choice_ids: RefCell<Vec<String>>,
}

#[derive(Default)]
pub(super) struct RouterUi {
    audio: RefCell<Picture>,
    midi: RefCell<Picture>,
    undo: RefCell<Vec<Undo>>,
    views: RefCell<Vec<Rc<RouterView>>>,
    levels_at: Cell<f64>,
}

/// Rows into a model without remaking what did not change: a reset drops
/// every element, with the drag that is running on one of them.
fn sync<T: Clone + PartialEq + 'static>(model: &VecModel<T>, rows: Vec<T>) {
    if model.row_count() != rows.len() {
        model.set_vec(rows);
        return;
    }
    for (i, r) in rows.into_iter().enumerate() {
        if model.row_data(i).as_ref() != Some(&r) {
            model.set_row_data(i, r);
        }
    }
}

impl RouterView {
    fn state<R>(&self, f: impl FnOnce(&RouterState) -> R) -> Option<R> {
        Some(f(&self.win.upgrade()?.global::<RouterState>()))
    }
    fn say(&self, text: impl Into<String>) {
        *self.said.borrow_mut() = text.into();
    }
    fn midi(&self) -> bool {
        self.show.get() == Show::Midi
    }
}

impl AudioApp {
    pub(super) fn bind_router(&self, w: &PatchWindow) {
        if w.get_surface() != "graph" {
            return;
        }
        let view = Rc::new(RouterView {
            win: w.as_weak(),
            size: Cell::default(),
            show: Cell::default(),
            split: Cell::default(),
            picked: RefCell::default(),
            port: RefCell::default(),
            drag: RefCell::default(),
            over: Cell::default(),
            hover: Cell::default(),
            said: RefCell::default(),
            cursor: Cell::default(),
            layout: RefCell::default(),
            shown_tables: RefCell::default(),
            cards: Rc::default(),
            rows: Rc::default(),
            cables: Rc::default(),
            heads: Rc::default(),
            levels: Rc::default(),
            links: Rc::default(),
            link_ix: RefCell::default(),
            choices: Rc::default(),
            choice_ids: RefCell::default(),
        });
        let s = w.global::<RouterState>();
        s.set_cards(view.cards.clone().into());
        s.set_rows(view.rows.clone().into());
        s.set_cables(view.cables.clone().into());
        s.set_heads(view.heads.clone().into());
        s.set_levels(view.levels.clone().into());
        s.set_links(view.links.clone().into());
        s.set_choices(view.choices.clone().into());
        macro_rules! on {
            ($setter:ident, |$a:ident, $v:ident $(, $arg:ident)*| $body:expr) => {{
                let me = self.me.clone();
                let view = Rc::downgrade(&view);
                s.$setter(move |$($arg),*| {
                    if let (Some($a), Some($v)) = (me.upgrade(), view.upgrade()) {
                        $body;
                    }
                });
            }};
        }
        on!(on_fit, |a, v, w, h| {
            v.size.set((w, h));
            a.router_show(&v);
        });
        on!(on_show, |a, v, i| a.router_view(&v, i));
        on!(on_toggle_split, |a, v| {
            v.split.set(!v.split.get());
            v.cursor.set((0, 0, 0));
            a.router_show(&v);
        });
        on!(on_undo, |a, v| a.router_undo(&v));
        on!(on_pick, |a, v, id| a.router_pick(&v, &id));
        on!(on_pick_row, |a, v, id| a.router_pick_row(&v, &id));
        on!(on_tap, |a, v, x, y| a.router_tap(&v, x, y));
        on!(on_hover, |a, v, x, y| {
            let at = place::cable_at(&v.layout.borrow(), x, y);
            if v.hover.replace(at) != at {
                a.router_message(&v);
            }
        });
        on!(on_leave, |a, v| if v.hover.replace(None).is_some() { a.router_message(&v) });
        on!(on_drag_start, |a, v, id| {
            *v.drag.borrow_mut() = Some(id.to_string());
            *v.picked.borrow_mut() = None;
            v.over.set(None);
            a.set_graph_dragging(true);
            a.router_show(&v);
        });
        on!(on_drag_move, |a, v, x, y| {
            let at = place::unit_at(&v.layout.borrow(), x, y);
            if v.over.replace(at) != at {
                a.router_show(&v);
            }
        });
        on!(on_drag_end, |a, v, x, y| a.router_drop(&v, x, y));
        on!(on_cut, |a, v| a.router_cut_picked(&v));
        on!(on_cut_link, |a, v, i| {
            let link = v.link_ix.borrow().get(i.max(0) as usize).copied();
            if let Some(l) = link { a.router_cut(&v, l) }
        });
        on!(on_choose, |a, v, i| {
            let to = v.choice_ids.borrow().get(i.max(0) as usize).cloned();
            if let Some(to) = to { a.router_choose(&v, &to) }
        });
        on!(on_no_choice, |a, v| {
            let name = v.state(|s| s.get_name()).unwrap_or_default();
            v.say(if name.is_empty() { "Choose a unit first.".to_string() } else { format!("{name} has nowhere else to go.") });
            a.router_message(&v);
        });
        on!(on_move, |a, v, dx, dy| a.router_move(&v, dx, dy));
        on!(on_press, |a, v| {
            let (t, l, c) = v.cursor.get();
            a.router_cell(&v, t, l, c)
        });
        on!(on_cell, |a, v, t, l, c| a.router_cell(&v, t.max(0) as usize, l.max(0) as usize, c.max(0) as usize));
        self.router.views.borrow_mut().push(view);
    }

    fn router_views(&self) -> Vec<Rc<RouterView>> {
        self.router.views.borrow_mut().retain(|v| v.win.upgrade().is_some());
        self.router.views.borrow().clone()
    }

    /// The graph changed: read it again and show it in every Router.
    pub(super) fn rebuild_router(&self) {
        let views = self.router_views();
        if views.is_empty() {
            return;
        }
        {
            let p = self.provider.borrow();
            *self.router.audio.borrow_mut() = audio_picture(&**p, &|n| self.node_detail(n));
            *self.router.midi.borrow_mut() = midi_picture(&p.midi_graph());
        }
        for v in views {
            self.router_show(&v);
        }
    }

    /// A notice for the status line (what connecting did, a fault).
    pub(super) fn router_notice(&self, text: &str) {
        for v in self.router_views() {
            v.say(text);
            self.router_message(&v);
        }
    }

    fn picture(&self, v: &RouterView) -> std::cell::Ref<'_, Picture> {
        if v.midi() { self.router.midi.borrow() } else { self.router.audio.borrow() }
    }

    /// The unit (or MIDI port's unit) the window has chosen.
    fn router_selected(&self, v: &RouterView, pic: &Picture) -> Option<(usize, Option<usize>)> {
        if v.midi() {
            return pic.find(v.port.borrow().as_deref()?);
        }
        pic.find(&self.selected.borrow()).map(|(u, _)| (u, None))
    }

    fn router_show(&self, v: &RouterView) {
        let (w, _) = v.size.get();
        let Some(win) = v.win.upgrade().filter(|_| w > 0.0) else { return };
        let s = win.global::<RouterState>();
        let fs = win.global::<Theme>().get_fs();
        let pic = self.picture(v);
        let g = &pic.graph;
        let view = place::View { width: w, fs, split: v.split.get() };
        let l = if v.midi() { place::midi(g, view) } else { place::audio(g, view) };

        // A cable that is gone can't stay chosen.
        let picked = v.picked.borrow().as_ref().and_then(|(a, b)| pic.links.iter().position(|l| l.from == *a && l.to == *b));
        if picked.is_none() {
            *v.picked.borrow_mut() = None;
        }
        let sel = self.router_selected(v, &pic);
        let on_path = match (sel, picked) {
            (_, Some(p)) => {
                let mut on = vec![false; g.cables.len()];
                on[p] = true;
                on
            }
            (Some((_, Some(port))), None) => {
                let u = sel.map_or(0, |s| s.0);
                g.cables.iter().map(|c| (c.from == u && c.from_port == Some(port)) || (c.to == u && c.to_port == Some(port))).collect()
            }
            (Some((u, None)), None) => place::path(g, u),
            _ => vec![],
        };
        let any = on_path.iter().any(|b| *b);
        let strong = |i: usize| on_path.get(i).copied().unwrap_or(false);

        let drag = v.drag.borrow().as_deref().and_then(|id| pic.find(id));
        let over = v.over.get();
        let allowed = |unit: usize, port: Option<usize>| drag.is_some_and(|d| self.router_may(v, &pic, d, (unit, port)));
        let cards: Vec<RouterCard> = g
            .units
            .iter()
            .enumerate()
            .map(|(i, u)| {
                let (f, info) = (l.cards[i], &pic.info[i]);
                let used = place::used(g, i);
                let ports = l.rows.iter().any(|r| r.unit == i);
                let can = if v.midi() { (0..u.ports.len()).any(|p| allowed(i, Some(p))) } else { allowed(i, None) };
                RouterCard {
                    x: f.x,
                    y: f.y,
                    w: f.w,
                    h: f.h,
                    id: u.id.as_str().into(),
                    name: info.name.as_str().into(),
                    detail: info.detail.as_str().into(),
                    signal: u.signal as i32,
                    selected: !v.midi() && sel.is_some_and(|(s, _)| s == i),
                    lit: g.cables.iter().enumerate().any(|(e, c)| strong(e) && (c.from == i || c.to == i)),
                    idle: v.midi() || !used,
                    used,
                    muted: info.muted,
                    port: !v.midi() && u.stage != Stage::Output,
                    fed: g.cables.iter().any(|c| c.from == i),
                    grab: !info.targets.is_empty(),
                    meter: !info.meters.is_empty(),
                    can: can && !ports,
                    off: drag.is_some_and(|d| d.0 != i) && !can,
                    hot: !ports && can && over.is_some_and(|o| o.0 == i),
                }
            })
            .collect();
        let rows: Vec<RouterRow> = l
            .rows
            .iter()
            .map(|r| {
                let p = &g.units[r.unit].ports[r.port];
                let mut into = g.cables.iter().zip(&pic.links).filter(|(c, _)| {
                    (c.to == r.unit && c.to_port == Some(r.port)) || (c.from == r.unit && c.from_port == Some(r.port))
                });
                let on = into.next();
                let can = allowed(r.unit, Some(r.port));
                RouterRow {
                    x: r.frame.x,
                    y: r.frame.y,
                    w: r.frame.w,
                    h: r.frame.h,
                    id: p.id.as_str().into(),
                    label: p.label.as_str().into(),
                    signal: on.map_or(Signal::Apps, |(_, l)| l.signal) as i32,
                    on: on.is_some(),
                    selected: v.midi() && sel == Some((r.unit, Some(r.port))),
                    side: if !v.midi() { 0 } else if p.out { 2 } else { 1 },
                    can,
                    off: drag.is_some_and(|d| d != (r.unit, Some(r.port))) && !can,
                    hot: can && over == Some((r.unit, Some(r.port))),
                }
            })
            .collect();
        let cables: Vec<RouterCable> = l
            .routes
            .iter()
            .zip(&pic.links)
            .enumerate()
            .map(|(i, (route, link))| {
                let b = place::bounds(route);
                let end = route.last().copied().unwrap_or_default();
                RouterCable {
                    x: b.x,
                    y: b.y,
                    w: b.w,
                    h: b.h,
                    end_x: end.0,
                    end_y: end.1,
                    path: place::commands(route).into(),
                    signal: link.signal as i32,
                    strong: strong(i),
                    faint: (any && !strong(i)) || drag.is_some(),
                    muted: link.muted,
                    picked: picked == Some(i),
                }
            })
            .collect();
        if v.levels.row_count() != cards.len() {
            v.levels.set_vec(vec![0.0; cards.len()]);
        }
        sync(&v.cards, cards);
        sync(&v.rows, rows);
        sync(&v.cables, cables);
        sync(&v.heads, l.heads.iter().map(|(x, t)| RouterHead { x: *x, text: (*t).into() }).collect());
        s.set_head_w(l.col_w);
        s.set_content_h(l.height);
        let cut = picked.filter(|i| pic.links[*i].removable).and_then(|i| l.routes.get(i));
        s.set_cut_shown(cut.is_some());
        if let Some(r) = cut {
            let m = place::middle(r);
            s.set_cut_x(m.0);
            s.set_cut_y(m.1);
        }
        s.set_view(v.show.get() as i32);
        s.set_split(v.split.get());
        s.set_can_split(self.router.audio.borrow().graph.units.iter().any(|u| !u.ports.is_empty()));
        s.set_can_undo(!self.router.undo.borrow().is_empty());
        s.set_connections(self.router.audio.borrow().links.len() as i32);
        let midi = self.router.midi.borrow();
        let devices: HashSet<&str> = midi.info.iter().map(|i| i.name.as_str()).collect();
        s.set_midi_count(devices.len() as i32);
        let used: Vec<Signal> = Signal::ALL.into_iter().filter(|x| pic.links.iter().any(|l| l.signal == *x)).collect();
        let names: Vec<SharedString> = used.iter().map(|x| x.label().into()).collect();
        if !same_rows(&s.get_legend(), &names) {
            s.set_legend(ModelRc::new(VecModel::from(names)));
            s.set_legend_signals(ModelRc::new(VecModel::from(used.iter().map(|x| *x as i32).collect::<Vec<_>>())));
        }

        // The panel: the chosen unit or port, its connections, its level.
        match sel {
            Some((u, port)) => {
                let info = &pic.info[u];
                s.set_name(pic.name(u, port).into());
                let ch = info.channels;
                s.set_detail(
                    match port.and_then(|p| g.units[u].ports.get(p)) {
                        Some(p) => if p.out { "MIDI output" } else { "MIDI input" }.to_string(),
                        None if ch > 0 => format!("{} · {}", info.detail, match ch { 1 => "mono".into(), 2 => "stereo".into(), n => format!("{n} channels") }),
                        None => info.detail.clone(),
                    }
                    .into(),
                );
                s.set_virtual_id(info.virtual_id);
                s.set_strip(info.strip.as_deref().unwrap_or("").into());
                let rack = (g.units[u].id == PROGRAM).then(|| self.plugin_node()).flatten();
                s.set_plugins(rack.map(|(_, name, _)| name).unwrap_or_default().into());
                s.set_sel_y(l.cards[u].y);
                s.set_sel_h(l.cards[u].h);
            }
            None => {
                s.set_name(if v.midi() { "MIDI" } else { "Nothing chosen" }.into());
                s.set_detail(if v.midi() { "Choose a port" } else { "Choose a unit" }.into());
                s.set_virtual_id(0);
                s.set_strip("".into());
                s.set_plugins("".into());
            }
        }
        let mine = |c: &Cable| sel.is_some_and(|(u, p)| (c.to == u && (p.is_none() || c.to_port == p)) || (c.from == u && (p.is_none() || c.from_port == p)));
        let ix: Vec<usize> = (0..g.cables.len()).filter(|i| mine(&g.cables[*i])).collect();
        let links = ix
            .iter()
            .map(|i| {
                let (c, link) = (&g.cables[*i], &pic.links[*i]);
                let incoming = sel.is_some_and(|(u, _)| c.to == u);
                RouterLink {
                    incoming,
                    name: if incoming { pic.name(c.from, c.from_port) } else { pic.name(c.to, c.to_port) }.into(),
                    note: if link.removable || pic.movable(*i) { "" } else { "fixed" }.into(),
                    cut: link.removable,
                    signal: link.signal as i32,
                }
            })
            .collect();
        sync(&v.links, links);
        *v.link_ix.borrow_mut() = ix;
        let choices = self.router_choices(v, &pic, sel);
        sync(&v.choices, choices.iter().map(|c| c.1.as_str().into()).collect());
        *v.choice_ids.borrow_mut() = choices.into_iter().map(|c| c.0).collect();

        if v.show.get() == Show::Matrix {
            let t = tables(&pic, v.split.get());
            let mut cur = v.cursor.get();
            cur.0 = cur.0.min(t.len().saturating_sub(1));
            if let Some(t) = t.get(cur.0) {
                cur.1 = cur.1.min(t.lines.len().saturating_sub(1));
                cur.2 = cur.2.min(t.columns.len().saturating_sub(1));
            }
            v.cursor.set(cur);
            let now = (t, cur);
            if *v.shown_tables.borrow() != now {
                let model: Vec<RouterTable> = now.0.iter().enumerate().map(|(ti, t)| RouterTable {
                    title: t.title.into(),
                    columns: ModelRc::new(VecModel::from(t.columns.iter().map(|(u, p)| pic.name(*u, *p).into()).collect::<Vec<SharedString>>())),
                    lines: ModelRc::new(VecModel::from(t.lines.iter().enumerate().map(|(li, u)| RouterLine {
                        name: pic.info[*u].name.as_str().into(),
                        cells: ModelRc::new(VecModel::from(t.cells[li].iter().enumerate().map(|(ci, c)| RouterCell {
                            state: c.0,
                            signal: c.1 as i32,
                            cursor: cur == (ti, li, ci),
                        }).collect::<Vec<_>>())),
                    }).collect::<Vec<_>>())),
                }).collect();
                s.set_tables(ModelRc::new(VecModel::from(model)));
                *v.shown_tables.borrow_mut() = now;
            }
        }
        drop(pic);
        *v.layout.borrow_mut() = l;
        self.router_gain(v);
        self.router_message(v);
    }

    /// Whether a cable dragged from `from` may end on `to`.
    fn router_may(&self, v: &RouterView, pic: &Picture, from: (usize, Option<usize>), to: (usize, Option<usize>)) -> bool {
        if v.midi() {
            // Either end may be dragged: an output to an input, or back.
            let side = |(u, p): (usize, Option<usize>)| p.and_then(|p| pic.graph.units[u].ports.get(p)).map(|p| p.out);
            return matches!((side(from), side(to)), (Some(a), Some(b)) if a != b);
        }
        from.0 != to.0 && pic.target(from.0, to.0, to.1).is_some()
    }

    /// "Connect … to": what the chosen unit does not play to yet.
    fn router_choices(&self, v: &RouterView, pic: &Picture, sel: Option<(usize, Option<usize>)>) -> Vec<(String, String)> {
        let Some((unit, port)) = sel else { return vec![] };
        let g = &pic.graph;
        if v.midi() {
            let mine = port.and_then(|p| g.units[unit].ports.get(p));
            let Some(mine) = mine else { return vec![] };
            let linked = |id: &str| pic.links.iter().any(|l| (l.from == mine.id && l.to == id) || (l.to == mine.id && l.from == id));
            return g
                .units
                .iter()
                .zip(&pic.info)
                .flat_map(|(u, i)| u.ports.iter().map(move |p| (p, i)))
                .filter(|(p, _)| p.out != mine.out && !linked(&p.id))
                .map(|(p, i)| (p.id.clone(), format!("{} · {}", i.name, p.label)))
                .collect();
        }
        pic.info[unit]
            .targets
            .iter()
            .filter(|t| !t.2)
            // Only places on the picture ("Off" is the cable's ×), that it
            // does not feed already (a deck always plays to the Booth).
            .filter_map(|t| pic.find(&t.0).map(|at| (t, at)))
            .filter(|(_, (u, p))| !g.cables.iter().any(|c| c.from == unit && c.to == *u && c.to_port == *p))
            .map(|(t, (u, p))| (t.0.clone(), pic.name(u, p)))
            .collect()
    }

    /// The level column: the strip's fader as the Mixer has it.
    fn router_gain(&self, v: &RouterView) {
        let Some(win) = v.win.upgrade() else { return };
        let s = win.global::<RouterState>();
        let id = s.get_strip();
        if id.is_empty() {
            return;
        }
        let strips = self.provider.borrow().strips();
        let Some(strip) = strips.iter().find(|x| x.node == id.as_str()) else { return };
        let live = self.is_live();
        let (pos, db) = match id.strip_prefix("engine.deck-") {
            Some(l) => {
                let pos = self.deck_gain.get()[Self::deck_index(l)];
                (pos, db_text(patch_engine::session::fader_db(pos)))
            }
            None => (
                fader_pos_with_headroom(strip.node, live, strip.headroom, strip.gain_db),
                strip_gain_text(strip.node, live, strip.headroom, strip.gain_db),
            ),
        };
        s.set_gain(pos);
        s.set_db(db.into());
        s.set_muted(strip.mute);
    }

    /// Faders moved, here or anywhere else.
    pub(super) fn sync_router_gain(&self) {
        for v in self.router_views() {
            self.router_gain(&v);
        }
    }

    /// The status line: the drag, else the cable under the pointer, else
    /// what happened last, else how to begin.
    fn router_message(&self, v: &RouterView) {
        let pic = self.picture(v);
        let hover = v.hover.get().filter(|i| *i < pic.links.len());
        let cable = |i: usize| {
            let c = pic.graph.cables[i];
            format!("{} → {}", pic.name(c.from, c.from_port), pic.name(c.to, c.to_port))
        };
        let drag = v.drag.borrow().as_deref().and_then(|id| pic.find(id));
        let text = if let Some(from) = drag {
            let name = pic.name(from.0, from.1);
            match v.over.get().filter(|o| o.0 != from.0 || o.1 != from.1) {
                Some(to) if self.router_may(v, &pic, from, to) => {
                    let end = if v.midi() { to } else { pic.target(from.0, to.0, to.1).and_then(|t| pic.find(&t.0)).unwrap_or(to) };
                    format!("{name} → {} · let go to connect", pic.name(end.0, end.1))
                }
                Some(_) if v.midi() => "Join an output to an input.".into(),
                Some(to) if to.0 != from.0 => pic.why(from.0, to.0),
                _ => format!("Drag {name} to one of the outlined places."),
            }
        } else if let Some(i) = hover {
            cable(i)
        } else if let Some((i, (a, b))) = v.picked.borrow().as_ref().and_then(|(a, b)| pic.links.iter().position(|l| l.from == *a && l.to == *b).zip(Some((a, b)))) {
            let _ = (a, b);
            if pic.links[i].removable { format!("{} · × or del disconnects", cable(i)) } else { format!("{} · {}", cable(i), pic.fixed(i)) }
        } else if !v.said.borrow().is_empty() {
            v.said.borrow().clone()
        } else {
            match v.show.get() {
                Show::Graph => "Drag from a connector, or press c to connect.",
                Show::Matrix => "Click a cell, or move with the arrows and press enter.",
                Show::Midi => "Drag from a port to a port, or press c to connect.",
            }
            .into()
        };
        drop(pic);
        v.state(|s| {
            s.set_message(text.into());
            s.set_over_cable(hover.is_some());
        });
    }

    fn router_view(&self, v: &RouterView, i: i32) {
        let show = [Show::Graph, Show::Matrix, Show::Midi][i.clamp(0, 2) as usize];
        if v.show.replace(show) == show {
            return;
        }
        v.say("");
        v.hover.set(None);
        *v.picked.borrow_mut() = None;
        if show == Show::Midi {
            self.refresh_graph_now();
        }
        self.router_show(v);
    }

    fn router_pick(&self, v: &RouterView, id: &str) {
        *v.picked.borrow_mut() = None;
        v.say("");
        if v.midi() {
            // A device's name: its first port.
            let port = self.picture(v).find(id).and_then(|(u, _)| self.picture(v).graph.units[u].ports.first().map(|p| p.id.clone()));
            *v.port.borrow_mut() = port;
            self.router_show(v);
        } else {
            self.select(id);
        }
    }

    fn router_pick_row(&self, v: &RouterView, id: &str) {
        if v.midi() {
            *v.picked.borrow_mut() = None;
            v.say("");
            *v.port.borrow_mut() = Some(id.to_string());
            self.router_show(v);
            return;
        }
        let unit = {
            let pic = self.picture(v);
            pic.find(id).map(|(u, _)| pic.graph.units[u].id.clone())
        };
        if let Some(u) = unit {
            self.router_pick(v, &u);
        }
    }

    /// A click beside the cards: the cable there, or nothing chosen.
    fn router_tap(&self, v: &RouterView, x: f32, y: f32) {
        let at = place::cable_at(&v.layout.borrow(), x, y);
        let link = at.and_then(|i| self.picture(v).links.get(i).map(|l| (l.from.clone(), l.to.clone())));
        v.say("");
        *v.picked.borrow_mut() = link;
        self.router_show(v);
    }

    fn router_drop(&self, v: &RouterView, x: f32, y: f32) {
        let from = v.drag.take();
        v.over.set(None);
        self.set_graph_dragging(false);
        let at = place::unit_at(&v.layout.borrow(), x, y);
        let act = {
            let pic = self.picture(v);
            let from = from.and_then(|id| pic.find(&id).map(|f| (id, f)));
            match (from, at) {
                (Some((id, f)), Some(to)) if f != to && (v.midi() || f.0 != to.0) => {
                    if !self.router_may(v, &pic, f, to) {
                        Err(if v.midi() { "Join an output to an input.".into() } else { pic.why(f.0, to.0) })
                    } else if v.midi() {
                        Ok(Some((id, to.1.map(|p| pic.graph.units[to.0].ports[p].id.clone()).unwrap_or_default())))
                    } else {
                        Ok(pic.target(f.0, to.0, to.1).map(|t| (id, t.0.clone())))
                    }
                }
                _ => Ok(None),
            }
        };
        match act {
            Ok(Some((from, to))) => self.router_connect(v, &from, &to),
            Ok(None) => v.say(""),
            Err(why) => v.say(why),
        }
        self.router_show(v);
    }

    fn router_choose(&self, v: &RouterView, to: &str) {
        let from = if v.midi() { v.port.borrow().clone() } else {
            let pic = self.picture(v);
            self.router_selected(v, &pic).map(|(u, _)| pic.graph.units[u].id.clone())
        };
        if let Some(from) = from {
            self.router_connect(v, &from, to);
        }
    }

    /// Where the buses a change can move play now.
    fn router_places(&self, from: &str) -> Vec<(String, Option<String>)> {
        let p = self.provider.borrow();
        let mut ids = vec![from];
        ids.extend([PROGRAM, CUE].into_iter().filter(|b| *b != from));
        ids.into_iter()
            .map(|id| (id.to_string(), p.targets(id).into_iter().find(|t| t.2).map(|t| t.0.to_string())))
            .collect()
    }

    fn push_undo(&self, u: Undo) {
        let mut stack = self.router.undo.borrow_mut();
        if stack.len() >= UNDO {
            stack.remove(0);
        }
        stack.push(u);
    }

    fn router_connect(&self, v: &RouterView, from: &str, to: &str) {
        *v.picked.borrow_mut() = None;
        if v.midi() {
            let out_first = self.picture(v).find(from).is_some_and(|(u, _)| self.picture(v).graph.units[u].stage == Stage::Source);
            let (out, input) = if out_first { (from, to) } else { (to, from) };
            let (Ok(out), Ok(input)) = (out.parse::<i32>(), input.parse::<i32>()) else { return };
            if self.connect_midi(out, input) {
                self.push_undo(Undo::Midi { out, input, made: true });
                self.router_said(v, |pic| pic.links.iter().position(|l| l.from == out.to_string() && l.to == input.to_string()));
            }
            return;
        }
        let before = self.router_places(from);
        if before.first().is_some_and(|(_, at)| at.as_deref() == Some(to)) {
            v.say("Already connected.");
            self.router_message(v);
            return;
        }
        if self.connect(from, to) {
            self.push_undo(Undo::Audio { from: from.into(), to: to.into(), before });
            self.router_said(v, |pic| pic.links.iter().position(|l| l.from == from && l.to == to));
        }
    }

    /// "Deck A → Headphone Cue." once the change is on the picture.
    fn router_said(&self, v: &RouterView, link: impl Fn(&Picture) -> Option<usize>) {
        let text = {
            let pic = self.picture(v);
            link(&pic).map(|i| {
                let c = pic.graph.cables[i];
                format!("{} → {}.", pic.name(c.from, c.from_port), pic.name(c.to, c.to_port))
            })
        };
        if let Some(t) = text {
            v.say(t);
        }
        self.router_show(v);
    }

    fn router_cut_picked(&self, v: &RouterView) {
        let link = {
            let pic = self.picture(v);
            let picked = v.picked.borrow().clone();
            match picked {
                Some((a, b)) => pic.links.iter().position(|l| l.from == a && l.to == b),
                // No cable chosen: the chosen unit's, when only one can go.
                None => {
                    let sel = self.router_selected(v, &pic);
                    let loose: Vec<usize> = (0..pic.links.len())
                        .filter(|i| pic.links[*i].removable)
                        .filter(|i| {
                            let c = pic.graph.cables[*i];
                            sel.is_some_and(|(u, p)| (c.from == u && (p.is_none() || c.from_port == p)) || (p.is_some() && c.to == u && c.to_port == p))
                        })
                        .collect();
                    if loose.len() == 1 { Some(loose[0]) } else { None }
                }
            }
        };
        match link {
            Some(l) => self.router_cut(v, l),
            None => {
                v.say("Choose the cable to disconnect.");
                self.router_message(v);
            }
        }
    }

    fn router_cut(&self, v: &RouterView, link: usize) {
        let (l, text, fixed) = {
            let pic = self.picture(v);
            let Some(l) = pic.links.get(link).cloned() else { return };
            let c = pic.graph.cables[link];
            let text = format!("Disconnected {} from {}.", pic.name(c.from, c.from_port), pic.name(c.to, c.to_port));
            (l, text, pic.fixed(link))
        };
        if !l.removable {
            v.say(fixed);
            self.router_message(v);
            return;
        }
        let done = if v.midi() {
            let done = self.disconnect_midi(l.midi as i32);
            if let (true, Ok(out), Ok(input)) = (done, l.from.parse(), l.to.parse()) {
                self.push_undo(Undo::Midi { out, input, made: false });
            }
            done
        } else {
            let before = self.router_places(&l.from);
            let done = self.disconnect_edge(&l.from, &l.to);
            if done {
                self.push_undo(Undo::Audio { from: l.from, to: String::new(), before });
            }
            done
        };
        if done {
            *v.picked.borrow_mut() = None;
            v.say(text);
        }
        self.router_show(v);
    }

    fn router_undo(&self, v: &RouterView) {
        let Some(u) = self.router.undo.borrow_mut().pop() else {
            v.say("Nothing to undo.");
            self.router_message(v);
            return;
        };
        let done = match u {
            Undo::Midi { out, input, made: false } => self.connect_midi(out, input),
            Undo::Midi { out, input, made: true } => {
                // The link's number changes with every refresh: find it again.
                let id = self.router.midi.borrow().links.iter().find(|l| l.from == out.to_string() && l.to == input.to_string()).map(|l| l.midi);
                id.is_none_or(|id| self.disconnect_midi(id as i32))
            }
            Undo::Audio { from, to, before } => {
                let now = self.router_places(&from);
                let mut done = true;
                for ((id, was), (_, is)) in before.into_iter().zip(now) {
                    if was == is {
                        continue;
                    }
                    done &= match was {
                        Some(was) => self.connect(&id, &was),
                        None => id == from && !to.is_empty() && self.disconnect_edge(&from, &to),
                    };
                }
                done
            }
        };
        if done {
            v.say("Undone.");
        }
        self.router_show(v);
    }

    fn router_move(&self, v: &RouterView, dx: i32, dy: i32) {
        if v.show.get() == Show::Matrix {
            let (mut t, mut l, mut c) = v.cursor.get();
            {
                let tables = v.shown_tables.borrow();
                let lines = |t: usize| tables.0.get(t).map_or(0, |t| t.lines.len());
                if dy > 0 && l + 1 < lines(t) {
                    l += 1;
                } else if dy > 0 && t + 1 < tables.0.len() {
                    (t, l) = (t + 1, 0);
                } else if dy < 0 && l > 0 {
                    l -= 1;
                } else if dy < 0 && t > 0 {
                    t -= 1;
                    l = lines(t).saturating_sub(1);
                }
                let cols = tables.0.get(t).map_or(0, |t| t.columns.len());
                c = (c as i32 + dx).clamp(0, cols.saturating_sub(1) as i32) as usize;
            }
            v.cursor.set((t, l, c));
            self.router_show(v);
            return;
        }
        if v.midi() {
            let next = {
                let pic = self.picture(v);
                let l = &*v.layout.borrow();
                let rows = |c: usize| l.rows.iter().filter(move |r| l.cols[r.unit] == c);
                let id = |u: usize, p: usize| pic.graph.units[u].ports[p].id.clone();
                match self.router_selected(v, &pic) {
                    Some((u, Some(p))) => {
                        let here = l.rows.iter().find(|r| r.unit == u && r.port == p).map_or(0.0, |r| r.frame.y);
                        let near = |a: &&place::Row, b: &&place::Row| (a.frame.y - here).abs().total_cmp(&(b.frame.y - here).abs());
                        if dx != 0 {
                            let to = usize::from(dx > 0);
                            // Along its cable, else straight across.
                            let along = pic.graph.cables.iter().find_map(|c| {
                                if dx > 0 && c.from == u && c.from_port == Some(p) { Some((c.to, c.to_port?)) }
                                else if dx < 0 && c.to == u && c.to_port == Some(p) { Some((c.from, c.from_port?)) }
                                else { None }
                            });
                            along.or_else(|| (to != l.cols[u]).then(|| rows(to).min_by(near).map(|r| (r.unit, r.port))).flatten()).map(|(u, p)| id(u, p))
                        } else {
                            rows(l.cols[u]).filter(|r| if dy > 0 { r.frame.y > here } else { r.frame.y < here }).min_by(near).map(|r| id(r.unit, r.port))
                        }
                    }
                    _ => l.rows.first().map(|r| id(r.unit, r.port)),
                }
            };
            if let Some(id) = next {
                self.router_pick_row(v, &id);
            }
            return;
        }
        let next = {
            let pic = self.picture(v);
            let l = v.layout.borrow();
            let to = match self.router_selected(v, &pic) {
                Some((u, _)) => place::step(&pic.graph, &l, u, dx, dy),
                None => (!pic.graph.units.is_empty()).then_some(0),
            };
            to.map(|u| pic.graph.units[u].id.clone())
        };
        if let Some(id) = next {
            self.router_pick(v, &id);
        }
    }

    /// A cell of the matrix: connect, disconnect, or say why not.
    fn router_cell(&self, v: &RouterView, t: usize, l: usize, c: usize) {
        v.cursor.set((t, l, c));
        let found = {
            let tables = v.shown_tables.borrow();
            tables.0.get(t).and_then(|t| Some((*t.lines.get(l)?, *t.columns.get(c)?, *t.cells.get(l)?.get(c)?)))
        };
        let Some((from, (to, port), (state, _, link))) = found else { return };
        if let (2 | 3, Some(link)) = (state, link) {
            self.router_cut(v, link);
            self.router_show(v);
            return;
        }
        let (id, target, why) = {
            let pic = self.picture(v);
            (pic.graph.units[from].id.clone(), pic.target(from, to, port).map(|t| t.0.clone()), pic.why(from, to))
        };
        match target {
            Some(target) => self.router_connect(v, &id, &target),
            None => v.say(why),
        }
        self.router_show(v);
    }

    /// The thin level lines: at most 30 times a second, only in a Router
    /// that is in sight, and only lines that moved by a pixel or so.
    pub(super) fn router_levels(&self, t: f64, order: &[&str], strips: &[f32]) {
        if t - self.router.levels_at.get() < 1.0 / 30.5 && t >= self.router.levels_at.get() {
            return;
        }
        self.router.levels_at.set(t);
        if self.router.views.borrow().is_empty() {
            return;
        }
        let pic = self.router.audio.borrow();
        for v in self.router.views.borrow().iter() {
            let Some(w) = v.win.upgrade() else { continue };
            if v.show.get() != Show::Graph || v.levels.row_count() != pic.info.len() || !self.in_sight(&w) {
                continue;
            }
            for (i, info) in pic.info.iter().enumerate().filter(|(_, i)| !i.meters.is_empty()) {
                let level = info
                    .meters
                    .iter()
                    .filter_map(|id| order.iter().position(|o| o == id))
                    .filter_map(|i| strips.get(i))
                    .map(|db| meter_pos(patch_ui::meter::MeterKind::System, *db))
                    .fold(0.0f32, f32::max);
                let level = if info.muted { 0.0 } else { (level * 200.0).round() / 200.0 };
                if v.levels.row_data(i) != Some(level) {
                    v.levels.set_row_data(i, level);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mock() -> Picture {
        audio_picture(&MockAudioProvider::default(), &|_| String::new())
    }

    #[test]
    fn every_route_is_a_cable_and_every_node_a_place() {
        let p = MockAudioProvider::default();
        let pic = mock();
        assert_eq!(pic.links.len(), p.routes().len());
        assert_eq!(pic.graph.cables.len(), pic.links.len());
        assert_eq!(pic.graph.units.len(), pic.info.len());
        for n in p.nodes() {
            assert!(pic.find(n.id).is_some(), "{} is missing", n.name);
        }
    }

    #[test]
    fn only_what_the_provider_allows_can_be_connected() {
        let p = MockAudioProvider::default();
        let pic = mock();
        for (i, u) in pic.graph.units.iter().enumerate() {
            let allowed = p.targets(&u.id);
            for to in 0..pic.graph.units.len() {
                if let Some(t) = pic.target(i, to, None) {
                    assert!(allowed.iter().any(|a| a.0 == t.0), "{} → {}", u.id, t.0);
                } else {
                    assert!(!allowed.iter().any(|a| pic.find(a.0).is_some_and(|f| f.0 == to)));
                    assert!(!pic.why(i, to).is_empty());
                }
            }
        }
    }

    #[test]
    fn the_matrix_shows_every_cable_once() {
        let pic = mock();
        for split in [false, true] {
            let t = tables(&pic, split);
            let mut shown: Vec<usize> = t.iter().flat_map(|t| t.cells.iter().flatten()).filter_map(|c| c.2).collect();
            let n = shown.len();
            shown.sort();
            shown.dedup();
            assert_eq!(n, shown.len());
            for t in &t {
                assert!(t.cells.iter().all(|l| l.len() == t.columns.len()));
                assert!(t.cells.iter().all(|l| l.iter().any(|c| c.0 != 0)), "an empty line in {}", t.title);
            }
        }
    }

    #[test]
    fn midi_devices_stand_where_they_send_and_receive() {
        let m = MockAudioProvider::default().midi_graph();
        let pic = midi_picture(&m);
        let sides = m.nodes.iter().map(|n| usize::from(!n.inputs.is_empty()) + usize::from(!n.outputs.is_empty())).sum::<usize>();
        assert_eq!(pic.graph.units.len(), sides);
        assert_eq!(pic.links.len(), m.links.len());
        for c in &pic.graph.cables {
            assert!(c.from_port.is_some() && c.to_port.is_some());
            assert_eq!((pic.graph.units[c.from].stage, pic.graph.units[c.to].stage), (Stage::Source, Stage::Output));
        }
    }
}
