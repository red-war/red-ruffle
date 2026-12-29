//! Checks that countdowns are over sooner if nobody wants to wait for them, but not before everything is there that the movie itself
//! waits for.

use ruffle_core::inspect::Countdowns;
use ruffle_test_framework::environment::Environment;
use ruffle_test_framework::options::TestOptions;
use ruffle_test_framework::test::Test;
use ruffle_test_framework::vfs::{PhysicalFS, VfsPath};

/// Returns in which frames the two were over, and what the movie has complained about.
fn run(
    environment: &impl Environment,
    mut countdowns: Option<&mut Countdowns>,
) -> Result<(u32, u32, String), libtest_mimic::Failed> {
    let test = Test::from_options(
        TestOptions {
            num_ticks: Some(200),
            ..Default::default()
        },
        VfsPath::new(PhysicalFS::new("tests/swfs/avm2/countdowns/")),
        "countdowns".to_string(),
    )?;
    let mut runner = test.create_test_runner(environment)?;
    for _ in 0..150 {
        runner.tick().expect("The test takes too long");
        if let Some(countdowns) = &mut countdowns {
            let mut player = runner.player().lock().unwrap();
            player.inspect(|inspector| inspector.hurry(countdowns));
        }
    }
    let mut player = runner.player().lock().unwrap();
    let selector = "#state".parse().unwrap();
    let state = player.inspect(|inspector| inspector.find(&selector, &[]));
    let state = state[0]["label"].as_str().unwrap().to_string();
    let parts: Vec<_> = state.split(' ').collect();
    let (round, pause) = (parts[0].parse()?, parts[parts.len() - 1].parse()?);
    Ok((round, pause, parts[1..parts.len() - 1].join(" ")))
}

pub fn countdowns(environment: &impl Environment) -> Result<(), libtest_mimic::Failed> {
    let (round, pause, complaints) = run(environment, None)?;
    assert_eq!((round, complaints.as_str()), (100, ""));
    assert!(pause > 60, "{pause}");

    let texts = ["round_is_slow", "break_is_over_in", "something_else"];
    let mut countdowns = Countdowns::new(texts.map(String::from).to_vec());
    let (round, pause, complaints) = run(environment, Some(&mut countdowns))?;
    // The second answer comes in frame 40
    assert_eq!((round, complaints.as_str()), (41, ""));
    assert!((1..6).contains(&pause), "{pause}");
    assert_eq!(countdowns.found(), texts[..2]);
    // 60 steps were left of the first one, and one of each is left to the movie
    assert_eq!(countdowns.skipped(), 59 + 29);
    Ok(())
}
