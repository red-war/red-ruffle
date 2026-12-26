//! Checks that windows are kept in view on a small screen, and that everything else stays where it is.

use ruffle_core::ViewportDimensions;
use ruffle_test_framework::environment::Environment;
use ruffle_test_framework::options::TestOptions;
use ruffle_test_framework::runner::{TestRunner, TestStatus};
use ruffle_test_framework::test::Test;
use ruffle_test_framework::vfs::{PhysicalFS, VfsPath};

/// Where something is on the screen, as its left, top, width and height.
fn place(runner: &TestRunner, name: &str) -> [i64; 4] {
    let mut player = runner.player().lock().unwrap();
    let selector = format!("#{name}").parse().unwrap();
    player.inspect(|inspector| {
        let found = inspector.find(&selector, &[]);
        serde_json::from_value(found[0]["rect"].clone()).expect("It should be there")
    })
}

pub fn fit_windows(environment: &impl Environment) -> Result<(), libtest_mimic::Failed> {
    let test = &Test::from_options(
        TestOptions {
            num_ticks: Some(100),
            ..Default::default()
        },
        VfsPath::new(PhysicalFS::new("tests/swfs/avm2/fit_windows/")),
        "fit_windows".to_string(),
    )?;
    let mut runner = test.create_test_runner(environment)?;
    {
        // The movie has 400 x 300, and this shows what is in the middle of it.
        let mut player = runner.player().lock().unwrap();
        player.set_fit_windows(true);
        player.set_viewport_dimensions(ViewportDimensions {
            width: 300,
            height: 200,
            scale_factor: 1.0,
        });
    }
    let mut moves = 0;
    let mut last = None;
    while !matches!(runner.tick()?, TestStatus::Finished) {
        if !runner.is_preloaded() {
            continue;
        }
        runner.player().lock().unwrap().render();
        assert_eq!(place(&runner, "map"), [-890, -20, 1200, 900]);
        let scene = place(&runner, "scene");
        moves += usize::from(last.replace(scene).is_some_and(|last| last != scene));
    }

    // Its upper part would be out of view otherwise
    assert_eq!(place(&runner, "window"), [50, 20, 200, 160]);

    // This could be a window, but the movie puts it back each time
    assert_eq!(last, Some([-30, 50, 260, 180]));
    assert!((1..=50).contains(&moves), "It moved {moves} times");
    Ok(())
}
