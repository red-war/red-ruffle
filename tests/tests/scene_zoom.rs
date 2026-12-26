//! Checks that two fingers zoom a map that knows nothing about that, and that it can still be dragged and clicked on.

use ruffle_core::ViewportDimensions;
use ruffle_core::events::{MouseButton, PlayerEvent};
use ruffle_test_framework::environment::Environment;
use ruffle_test_framework::options::TestOptions;
use ruffle_test_framework::runner::TestRunner;
use ruffle_test_framework::test::Test;
use ruffle_test_framework::vfs::{PhysicalFS, VfsPath};

struct Game(TestRunner);

impl Game {
    /// Lets as many frames pass.
    fn wait(&mut self, frames: u32) {
        for _ in 0..frames {
            self.0.tick().expect("The test takes too long");
            self.draw();
        }
    }

    fn draw(&mut self) {
        self.0.player().lock().unwrap().render();
    }

    /// Describes something, unless it isn't there.
    fn find(&self, name: &str, keys: &[&str]) -> serde_json::Value {
        let mut player = self.0.player().lock().unwrap();
        let selector = format!("#{name}").parse().unwrap();
        let mut found = player.inspect(|inspector| inspector.find(&selector, keys));
        found
            .get_mut(0)
            .map_or(serde_json::Value::Null, |first| first.take())
    }

    /// Where something is on the screen, as its left, top, width and height.
    fn place(&self, name: &str) -> [i64; 4] {
        serde_json::from_value(self.find(name, &[])["rect"].clone()).expect("It should be there")
    }

    /// Which cities have been clicked on so far.
    fn clicks(&self) -> String {
        self.find("clicks", &[])["label"].as_str().unwrap().into()
    }

    fn send(&mut self, event: PlayerEvent) {
        self.0.player().lock().unwrap().handle_event(event);
    }

    fn down(&mut self, x: f64, y: f64) {
        self.0.player().lock().unwrap().set_mouse_in_stage(true);
        let (button, index) = (MouseButton::Left, None);
        self.send(PlayerEvent::MouseDown {
            x,
            y,
            button,
            index,
        });
    }

    fn drag(&mut self, x: f64, y: f64) {
        self.send(PlayerEvent::MouseMove { x, y });
    }

    fn up(&mut self, x: f64, y: f64) {
        let button = MouseButton::Left;
        self.send(PlayerEvent::MouseUp { x, y, button });
        self.send(PlayerEvent::MouseLeave);
    }

    fn tap(&mut self, x: f64, y: f64) {
        self.down(x, y);
        self.wait(2);
        self.up(x, y);
        self.wait(2);
    }

    fn pinch(&mut self, first: [f64; 2], second: [f64; 2]) -> bool {
        let is_zooming = self.0.player().lock().unwrap().pinch([first, second]);
        self.draw();
        is_zooming
    }

    fn end_pinch(&mut self, x: f64, y: f64) {
        assert!(self.0.player().lock().unwrap().end_pinch([x, y]));
        self.up(x, y);
    }

    fn set_scenes(&mut self, signs: &[&str]) {
        let signs = signs.iter().map(|sign| sign.parse().unwrap()).collect();
        let menus = "#menu".parse().ok();
        let mut player = self.0.player().lock().unwrap();
        player.set_zoomable_scenes(signs, menus);
    }

    fn set_paused(&mut self, is_paused: bool) {
        self.0.player().lock().unwrap().set_zoom_paused(is_paused);
        self.draw();
    }
}

pub fn scene_zoom(environment: &impl Environment) -> Result<(), libtest_mimic::Failed> {
    let test = &Test::from_options(
        TestOptions {
            num_ticks: Some(5000),
            ..Default::default()
        },
        VfsPath::new(PhysicalFS::new("tests/swfs/avm2/scene_zoom/")),
        "scene_zoom".to_string(),
    )?;
    let mut game = Game(test.create_test_runner(environment)?);
    game.0
        .player()
        .lock()
        .unwrap()
        .set_viewport_dimensions(ViewportDimensions {
            width: 400,
            height: 300,
            scale_factor: 1.0,
        });
    while !game.0.is_preloaded() {
        game.0.tick()?;
    }
    game.wait(5);

    // By default, there's nothing to zoom
    assert_eq!(game.place("city1"), [240, 180, 20, 20]);
    assert!(!game.pinch([150.0, 150.0], [250.0, 150.0]));
    game.set_scenes(&["#nothing", "#bar"]);
    game.tap(250.0, 190.0);
    assert_eq!(game.clicks(), "city1");

    // Zooming in, with the first finger on a city
    game.down(250.0, 190.0);
    game.wait(1);
    assert!(game.pinch([250.0, 190.0], [150.0, 110.0]));
    assert!(game.pinch([300.0, 230.0], [100.0, 70.0]));
    let zoomed = [280, 210, 40, 40];
    assert_eq!(game.place("city1"), zoomed);
    game.wait(3);
    assert_eq!(game.place("city1"), zoomed);
    game.end_pinch(300.0, 230.0);
    game.wait(60);
    assert_eq!(game.place("city1"), zoomed, "It stays like that");
    assert_eq!(game.clicks(), "city1", "That wasn't a click");
    game.tap(315.0, 245.0);
    assert_eq!(game.clicks(), "city1 city1");

    // The map is always where the finger is, however long the game takes to follow
    game.down(300.0, 230.0);
    game.drag(285.0, 220.0);
    game.drag(225.0, 190.0);
    let moved = [220, 180, 40, 40];
    for frames in [0, 1, 1, 60] {
        game.wait(frames);
        game.draw();
        assert_eq!(game.place("city1"), moved);
    }
    game.up(225.0, 190.0);
    for frames in [1, 1, 60] {
        game.wait(frames);
        assert_eq!(game.place("city1"), moved);
    }
    assert_eq!(game.clicks(), "city1 city1", "That wasn't a click either");

    // All of the map can be reached
    for _ in 0..6 {
        game.down(20.0, 40.0);
        game.wait(1);
        game.drag(200.0, 150.0);
        game.wait(1);
        game.drag(390.0, 290.0);
        game.wait(3);
        game.up(390.0, 290.0);
        game.wait(20);
    }
    assert_eq!(game.place("ground"), [0, 0, 2400, 1800]);
    game.tap(40.0, 45.0);
    assert_eq!(game.clicks(), "city1 city1 city2");
    game.wait(60);
    assert_eq!(game.place("ground"), [0, 0, 2400, 1800]);

    // What the game shows by itself gets to the middle
    game.tap(10.0, 10.0);
    game.wait(60);
    assert_eq!(game.place("city1"), [180, 130, 40, 40]);

    // Zooming out ends before there's something beyond the map
    let covers = |[left, top, width, height]: [i64; 4]| {
        left <= 0 && top <= 0 && left + width >= 400 && top + height >= 300
    };
    game.down(100.0, 150.0);
    for x in [120.0, 140.0, 160.0, 180.0, 190.0] {
        assert!(game.pinch([x, 150.0], [400.0 - x, 150.0]));
        assert!(covers(game.place("ground")));
        game.wait(1);
        assert!(covers(game.place("ground")));
    }
    game.end_pinch(190.0, 150.0);
    game.wait(60);
    let small = game.place("ground");
    assert!(covers(small) && small[2..] == [480, 360], "{small:?}");

    // Menus stay as large as they are, at the place that was clicked on
    let clicks = game.clicks();
    let [left, top, width, height] = game.place("city1");
    assert_eq!((width, height), (8, 8));
    let (x, y) = (left + 4, top + 4);
    game.tap(x as f64, y as f64);
    assert_eq!(game.clicks(), format!("{clicks} city1"));
    for frames in [0, 1, 20] {
        game.wait(frames);
        let menu = game.place("menu");
        let expected = [x - 20, y - 15, 100, 30];
        let is_close = (0..4).all(|i| (menu[i] - expected[i]).abs() <= 1);
        assert!(is_close, "{menu:?} instead of {expected:?}");
    }
    game.tap(x as f64 + 70.0, y as f64 + 10.0);
    game.wait(5);
    assert_eq!(
        game.place("menu")[2..],
        [100, 30],
        "The mouse is still on it"
    );
    game.set_paused(true);
    assert_eq!(game.place("menu")[2..], [100, 30]);
    game.set_paused(false);
    assert_eq!(game.place("menu")[2..], [100, 30]);
    game.tap(200.0, 280.0);
    game.wait(5);
    assert!(
        game.find("menu", &[]).is_null(),
        "The mouse is somewhere else"
    );
    game.down(20.0, 40.0);
    game.drag(200.0, 150.0);
    game.drag(390.0, 290.0);
    game.up(390.0, 290.0);
    game.wait(60);
    assert_eq!(game.place("ground"), [0, 0, 480, 360]);

    // While that's paused, everything is where the game has put it
    let place = |game: &Game| {
        let values = &game.find("ground", &["place"])["values"];
        let (x, y) = values["place"].as_str().unwrap().split_once(',').unwrap();
        let [x, y]: [i64; 2] = [x, y].map(|part| part.parse().unwrap());
        [x - 600, y - 450, 1200, 900]
    };
    game.set_paused(true);
    assert_eq!(game.place("ground"), place(&game));
    assert!(!game.pinch([150.0, 150.0], [250.0, 150.0]));
    game.set_paused(false);
    assert_eq!(game.place("ground")[2..], [480, 360]);

    // The next map has the same scale
    game.tap(40.0, 10.0);
    game.wait(10);
    let next = game.place("ground");
    assert!(covers(next) && next[2..] == [480, 360], "{next:?}");

    // It's exactly the usual one again if the fingers get close to that. The first one can also be on a button.
    let clicks = game.clicks();
    game.down(10.0, 10.0);
    assert!(game.pinch([10.0, 10.0], [110.0, 110.0]));
    assert!(game.pinch([0.0, 0.0], [240.0, 240.0]));
    game.end_pinch(0.0, 0.0);
    game.wait(60);
    assert_eq!(game.place("ground")[2..], [1200, 900]);
    assert_eq!(game.place("ground"), place(&game));
    assert_eq!(game.clicks(), clicks);
    let before = place(&game);
    game.down(200.0, 150.0);
    game.drag(170.0, 140.0);
    game.wait(20);
    game.up(170.0, 140.0);
    game.wait(20);
    assert_eq!(place(&game), [before[0] - 30, before[1] - 10, 1200, 900]);
    assert_eq!(game.place("ground"), place(&game));

    // Neither finger is on the map
    assert!(!game.pinch([60.0, 5.0], [200.0, 5.0]));
    Ok(())
}
