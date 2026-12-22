//! The Router, driven as a user would (pointer and
//! keys on the real window), over the simulated provider: no audio graph.
use patch_host::{HostedApp, SurfaceWindow};
use patch_surfaces::{
    AudioApp, AudioWindow,
    ui::{RouterCard, RouterState},
};
use slint::platform::{Key, PointerEventButton, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, Model};

const W: u32 = 1180;
const H: u32 = 760;

struct Router {
    win: AudioWindow,
    /// Where the canvas starts in the window.
    top: f32,
}

impl Router {
    fn s(&self) -> RouterState<'_> {
        self.win.global::<RouterState>()
    }
    fn card(&self, id: &str) -> RouterCard {
        self.s().get_cards().iter().find(|c| c.id == id).unwrap_or_else(|| panic!("no card {id}"))
    }
    /// (from, to) of the chosen unit's connections.
    fn links(&self) -> Vec<(bool, String)> {
        self.s().get_links().iter().map(|l| (l.incoming, l.name.to_string())).collect()
    }
    fn at(&self, x: f32, y: f32) -> LogicalPosition {
        LogicalPosition::new(x, y + self.top)
    }
    fn event(&self, e: WindowEvent) {
        ComponentHandle::window(&*self.win).dispatch_event(e);
        slint::platform::update_timers_and_animations();
    }
    fn click(&self, x: f32, y: f32) {
        let position = self.at(x, y);
        self.event(WindowEvent::PointerMoved { position });
        self.event(WindowEvent::PointerPressed { position, button: PointerEventButton::Left });
        self.event(WindowEvent::PointerReleased { position, button: PointerEventButton::Left });
    }
    /// From a card's connector; `watch` looks while the pointer is there.
    fn drag(&self, from: &str, to: (f32, f32), watch: impl Fn(&Self)) {
        let c = self.card(from);
        let fs = self.win.global::<patch_surfaces::ui::Theme>().get_fs();
        let from = self.at(c.x + c.w, c.y + if c.idle { fs * 1.25 } else { fs * 2.15 });
        self.event(WindowEvent::PointerMoved { position: from });
        self.event(WindowEvent::PointerPressed { position: from, button: PointerEventButton::Left });
        let to = self.at(to.0, to.1);
        for k in 1..=4 {
            let t = k as f32 / 4.0;
            let position = LogicalPosition::new(from.x + (to.x - from.x) * t, from.y + (to.y - from.y) * t);
            self.event(WindowEvent::PointerMoved { position });
        }
        watch(self);
        self.event(WindowEvent::PointerReleased { position: to, button: PointerEventButton::Left });
    }
    fn key(&self, text: impl Into<slint::SharedString>) {
        let text = text.into();
        self.event(WindowEvent::KeyPressed { text: text.clone() });
        self.event(WindowEvent::KeyReleased { text });
    }
}

/// One test: AudioApp and the shot platform are one to a thread.
#[test]
fn the_router_connects_undoes_and_explains() {
    patch_host::shot::install().unwrap();
    let app = AudioApp::new();
    let win = app.create("graph");
    win.set_style(patch_ui::style::Style::Patch);
    let shooter = patch_host::shot::Shooter { scale: 1.0 };
    let _ = shooter.render(&win, W, H);
    let _ = ComponentHandle::show(&*win);
    ComponentHandle::window(&*win).dispatch_event(WindowEvent::WindowActiveChanged(true));
    // Header, then toolbar (row + 2 and 8 each side).
    let t = win.global::<patch_surfaces::ui::Theme>();
    let top = t.get_header_h() + t.get_row_h() + 18.0;
    let r = Router { win, top };
    let s = r.s();
    assert!(s.get_cards().row_count() > 8);
    assert_eq!(s.get_cards().row_count(), s.get_levels().row_count());

    // A click chooses a card and shows what it plays to.
    let c = r.card("firefox");
    r.click(c.x + 20.0, c.y + 20.0);
    assert_eq!(s.get_name(), "Firefox");
    assert_eq!(r.links(), [(false, "Headphones".to_string())]);
    assert!(r.card("firefox").selected && r.card("headphones").lit && !r.card("recorder").lit);

    // Dragged to another output: allowed places are marked, then it moves.
    let to = r.card("speakers");
    r.drag("firefox", (to.x + 30.0, to.y + 20.0), |r| {
        assert!(r.card("speakers").hot && r.card("stream").can, "{:?}", r.s().get_message());
        assert!(r.card("mic").off && !r.card("mic").can);
        assert!(r.s().get_message().contains("Speakers"), "{}", r.s().get_message());
    });
    assert_eq!(r.links(), [(false, "Speakers".to_string())]);
    assert!(s.get_message().contains("Firefox → Speakers"), "{}", s.get_message());
    assert!(s.get_can_undo());
    assert!(!r.card("stream").can, "the marks go with the drag");

    // u takes it back.
    r.key("u");
    assert_eq!(r.links(), [(false, "Headphones".to_string())]);
    assert!(!s.get_can_undo());

    // To a place it can't go: nothing changes, and the line says why.
    let mic = r.card("mic");
    r.drag("firefox", (mic.x + 30.0, mic.y + 20.0), |_| {});
    assert_eq!(r.links(), [(false, "Headphones".to_string())]);
    assert!(s.get_message().contains("can't go back"), "{}", s.get_message());
    // Beside every card: nothing happens.
    r.drag("firefox", (c.x + c.w + 20.0, c.y + c.h + 3.0), |_| {});
    assert_eq!(r.links(), [(false, "Headphones".to_string())]);

    // c lists where it can go; enter takes the first.
    let first = s.get_choices().row_data(0).unwrap();
    r.key("c");
    r.key(Key::Return);
    assert_eq!(r.links(), [(false, first.to_string())]);
    r.key("u");
    assert_eq!(r.links(), [(false, "Headphones".to_string())]);

    // A click on a cable chooses it, beside it lets go.
    let cable = s.get_cables().iter().find(|c| c.strong).expect("a cable on the path");
    r.click(cable.end_x - 14.0, cable.end_y);
    let picked: Vec<_> = s.get_cables().iter().filter(|c| c.picked).collect();
    assert_eq!(picked.len(), 1);
    assert!(s.get_message().contains('→'));
    r.click(4.0, 4.0);
    assert!(s.get_cables().iter().all(|c| !c.picked));

    // Arrows walk the signal path; space mutes the chosen strip.
    r.key(Key::RightArrow);
    assert_eq!(s.get_name(), "Headphones");
    r.key(Key::LeftArrow);
    assert!(!s.get_strip().is_empty());
    let muted = s.get_muted();
    r.key(" ");
    assert_ne!(s.get_muted(), muted);
    r.key(" ");
    assert_eq!(s.get_muted(), muted);

    // The matrix: a cell connects, the same rules, the same undo.
    r.key("2");
    assert_eq!(s.get_view(), 1);
    let n = s.get_connections();
    let t = s.get_tables();
    let (ti, li, ci) = t
        .iter()
        .enumerate()
        .flat_map(|(ti, t)| t.lines.iter().enumerate().map(move |(li, l)| (ti, li, l)).collect::<Vec<_>>())
        .filter(|(_, _, l)| l.name == "Firefox")
        .find_map(|(ti, li, l)| Some((ti, li, l.cells.iter().position(|c| c.state == 1)?)))
        .expect("a cell to connect");
    s.invoke_cell(ti as i32, li as i32, ci as i32);
    let cell = s.get_tables().row_data(ti).unwrap().lines.row_data(li).unwrap().cells.row_data(ci).unwrap();
    assert!(cell.state >= 2 && cell.cursor);
    r.key("u");
    assert_eq!(s.get_connections(), n);
    for _ in 0..40 {
        r.key(Key::DownArrow);
        r.key(Key::RightArrow);
    }
    let cursors = s.get_tables().iter().flat_map(|t| t.lines.iter().flat_map(|l| l.cells.iter().collect::<Vec<_>>()).collect::<Vec<_>>()).filter(|c| c.cursor).count();
    assert_eq!(cursors, 1, "the cursor stays on the table");

    // MIDI: choose a port, connect it, cut the cable, undo both.
    r.key("3");
    assert_eq!(s.get_view(), 2);
    let cables = s.get_cables().row_count();
    let out = s.get_rows().iter().find(|p| p.side == 2 && !p.on).expect("a free output");
    r.click(out.x + 40.0, out.y + out.h / 2.0);
    assert!(s.get_name().contains(out.label.as_str()));
    assert!(s.get_choices().row_count() > 0);
    r.key("c");
    r.key(Key::Return);
    assert_eq!(s.get_cables().row_count(), cables + 1);
    r.key(Key::Delete);
    assert_eq!(s.get_cables().row_count(), cables);
    r.key("u");
    assert_eq!(s.get_cables().row_count(), cables + 1);
    r.key("u");
    assert_eq!(s.get_cables().row_count(), cables);

    // Every size down to the window's own least keeps the cards inside.
    r.key("1");
    for (w, h) in [(300, 240), (420, 420), (640, 420), (900, 500), (2400, 1350)] {
        let _ = shooter.render(&r.win, w, h);
        for c in r.s().get_cards().iter() {
            assert!(c.x >= 0.0 && c.x + c.w <= w as f32, "{} at {w}", c.name);
        }
    }
}
