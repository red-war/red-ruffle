//! Checks that things go away once a movie has no use for them any more, even if they have waited for a picture or an event, if they
//! are weak keys, or if the results of their methods have been kept.

use ruffle_test_framework::environment::Environment;
use ruffle_test_framework::options::TestOptions;
use ruffle_test_framework::runner::TestRunner;
use ruffle_test_framework::test::Test;
use ruffle_test_framework::vfs::{PhysicalFS, VfsPath};

fn wait(runner: &mut TestRunner, frames: u32) {
    for _ in 0..frames {
        runner.tick().expect("The test takes too long");
    }
}

fn text(runner: &TestRunner, selector: &str) -> String {
    let mut player = runner.player().lock().unwrap();
    let selector = selector.parse().unwrap();
    let found = player.inspect(|inspector| inspector.find(&selector, &[]));
    found[0]["label"].as_str().unwrap().into()
}

pub fn let_go(environment: &impl Environment) -> Result<(), libtest_mimic::Failed> {
    let test = Test::from_options(
        TestOptions {
            num_ticks: Some(1000),
            ..Default::default()
        },
        VfsPath::new(PhysicalFS::new("tests/swfs/avm2/let_go/")),
        "let_go".to_string(),
    )?;
    let mut runner = test.create_test_runner(environment)?;
    wait(&mut runner, 10);
    let loaded = [
        "picture: complete",
        "missing picture: ioError",
        "picture on the stage: complete",
        "movie: complete",
        "movie on the stage: complete",
    ];
    let text_loaded = text(&runner, "#loaded");
    for text in loaded {
        assert!(text_loaded.contains(text), "{text_loaded}");
    }

    // Results stay a while longer than they are needed
    wait(&mut runner, 500);

    // The first time could be the end of a collection that began when they were still needed
    for _ in 0..2 {
        runner.player().lock().unwrap().collect_all_garbage();
    }
    wait(&mut runner, 1);
    let needed = [
        "kept",
        "weak, then strong",
        "strong",
        "strong, then weak",
        "function",
        "picture on the stage",
        "key",
        "other fighter",
        "partner",
        "movie on the stage",
        "value: kept",
    ];
    assert_eq!(text(&runner, "#alive"), needed.join("; "));
    Ok(())
}
