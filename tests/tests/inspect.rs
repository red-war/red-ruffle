//! Checks what tools get to know about the stage, and how they find something there.

use ruffle_core::inspect::Inspector;
use ruffle_test_framework::environment::Environment;
use ruffle_test_framework::options::TestOptions;
use ruffle_test_framework::runner::TestStatus;
use ruffle_test_framework::test::Test;
use ruffle_test_framework::vfs::{PhysicalFS, VfsPath};

type Json = serde_json::Value;

fn find(inspector: &mut Inspector, selector: &str, keys: &[&str]) -> Vec<Json> {
    let selector = selector.parse().expect("The selector should be right");
    let found = inspector.find(&selector, keys);
    found.as_array().expect("It should be a list").clone()
}

fn count(inspector: &mut Inspector, selector: &str) -> usize {
    find(inspector, selector, &[]).len()
}

fn direct_point(inspector: &mut Inspector, selector: &str) -> Option<[f64; 2]> {
    inspector.direct_point(&selector.parse().unwrap())
}

/// How something would be selected that is at this place.
fn selector_at(inspector: &mut Inspector, x: f64, y: f64) -> String {
    let found = inspector.at(x, y);
    let element = &found["element"];
    assert_eq!(element["number"], 1, "{element} should be the only one");
    let selector = element["selector"]
        .as_str()
        .expect("There should be a selector");
    assert_eq!(count(inspector, selector), 1, "{selector}");
    selector.into()
}

pub fn inspect(environment: &impl Environment) -> Result<(), libtest_mimic::Failed> {
    let test = &Test::from_options(
        TestOptions {
            num_ticks: Some(3),
            ..Default::default()
        },
        VfsPath::new(PhysicalFS::new("tests/swfs/avm2/inspect/")),
        "inspect".to_string(),
    )?;
    let mut runner = test.create_test_runner(environment)?;
    while !matches!(runner.tick()?, TestStatus::Finished) {}
    let mut player = runner.player().lock().unwrap();
    player.inspect(|inspector| {
        // Both windows have the same button. It takes what is around them to tell which is which.
        let icons = "[picture=CloseIcon]";
        assert_eq!(count(inspector, icons), 2);
        assert_eq!(count(inspector, "Sprite:has(> [picture^=Close])"), 2);
        assert_eq!(selector_at(inspector, 170.0, 50.0), ".Message [picture=CloseIcon]");
        assert_eq!(count(inspector, "#windows [picture=CloseIcon]"), 1);

        // Only one of them can be clicked
        let reachable = find(inspector, "[picture=CloseIcon]:clickable", &[]);
        assert_eq!(reachable.len(), 1);
        assert_eq!(reachable[0]["rect"], serde_json::json!([165, 45, 10, 10]));
        assert_eq!(reachable[0]["point"], serde_json::json!([170.0, 50.0]));
        for query in [icons, "[picture=CloseIcon]:clickable", "[_type=2]", "#windows:direct"] {
            let mut expected = find(inspector, query, &["level"]);
            for item in &mut expected {
                item.as_object_mut().unwrap().remove("point");
            }
            assert_eq!(find(inspector, query, &["!point", "level"]), expected);
        }
        assert_eq!(count(inspector, "[picture=CloseIcon]:unique"), 0);
        assert_eq!(count(inspector, "[picture=CloseIcon]:clickable:unique"), 1);
        assert_eq!(count(inspector, "#missing:unique"), 0);
        assert_eq!(direct_point(inspector, icons), None);
        assert_eq!(direct_point(inspector, "#missing"), None);
        assert_eq!(direct_point(inspector, "[picture=CloseIcon]:top"), None);
        assert_eq!(direct_point(inspector, "[picture=CloseIcon]:bottom"), Some([170.0, 50.0]));
        assert_eq!(direct_point(inspector, "Sprite [picture=CloseIcon]:direct:unique"), Some([170.0, 50.0]));

        // The shade is a sibling of the windows. A direct click must not go to it.
        assert_eq!(count(inspector, "#windows:clickable:not(:direct)"), 1);
        assert_eq!(direct_point(inspector, "#windows"), None);

        // The movie's data belongs to what it handles the events of
        let keys = ["_id", "level", "data.name", "data.stored.1"];
        let units = find(inspector, "[_type=2]", &keys);
        assert_eq!(units.len(), 3);
        // Overlapping paths still return each match once, in drawing order rather than query order.
        assert_eq!(find(inspector, "[_id=3], [_type=2], [_id=1]", &keys), units);
        assert_eq!(find(inspector, "[_id=2], #missing", &keys), units[1..2]);
        assert_eq!(count(inspector, "#missing, #alsoMissing"), 0);
        let values = serde_json::json!({"_id": 2, "level": 12, "data.name": "oil well", "data.stored.1": 200});
        assert_eq!(units[1]["values"], values);
        assert_eq!(count(inspector, "[level>=12][data.name$=well]"), 2);
        assert_eq!(count(inspector, "[_type=2]:not([_id=1], [_id=3])"), 1);
        for (place, id) in [
            ("first", 1),
            ("nth(2)", 2),
            ("last", 3),
            ("left", 1),
            ("right", 3),
            ("top", 1),
            ("bottom", 1),
            ("min(level)", 1),
            ("max(level)", 3),
            ("max(data.stored.1)", 3),
            ("max(data.stored.0)", 1),
        ] {
            let selected = find(inspector, &format!("[_type=2]:{place}"), &["_id"]);
            assert_eq!(selected.len(), 1, "{place}");
            assert_eq!(selected[0]["values"]["_id"], id, "{place}");
        }
        assert_eq!(count(inspector, "[_type=2]:max(data.name)"), 0);
        assert_eq!(count(inspector, "[_type=2]:min(missing)"), 0);
        assert_eq!(find(inspector, "Sprite:min(level)", &keys), units[..1]);
        let random = find(inspector, "[_type=2]:random", &keys);
        assert_eq!(random.len(), 1);
        assert!(units.contains(&random[0]));
        assert_eq!(count(inspector, "#missing:random"), 0);
        assert_eq!(selector_at(inspector, 130.0, 210.0), "[_id=2]");

        // That is known next to the part that takes the clicks, too
        let edge = inspector.at(155.0, 235.0);
        assert_eq!(edge["picture"][1]["data"][0]["_id"], 2);

        // The invisible hit area covers the middle of its sibling, but not the whole of it.
        let shape = "Sprite:has(> [_id=2]) > Shape";
        assert_eq!(find(inspector, shape, &[])[0]["point"], serde_json::json!([140.0, 220.0]));
        assert_eq!(direct_point(inspector, shape), Some([156.0, 220.0]));
        assert_eq!(direct_point(inspector, "Sprite:has(> [_id=2])"), Some([140.0, 220.0]));

        // The parts of buttons
        assert_eq!(selector_at(inspector, 250.0, 125.0), "#go");
        assert_eq!(count(inspector, "Sprite:has(> TextField[text^=Go])"), 2);
        assert_eq!(count(inspector, "#go ~ Sprite:gray"), 1);
        assert_eq!(count(inspector, "#go + #used, #go, #go"), 2);
        assert_eq!(count(inspector, "#go:gray"), 0);
        assert_eq!(direct_point(inspector, "#go:direct, #go"), Some([235.0, 115.0]));

        // How Flash itself treats them doesn't depend on any names or drawings
        assert_eq!(count(inspector, "[buttonMode]"), 1);
        assert_eq!(count(inspector, "#go[buttonMode]"), 1);
        assert_eq!(count(inspector, "#used[buttonMode=false]"), 1);
        assert_eq!(count(inspector, "Sprite[events=click]"), 2);
        assert_eq!(count(inspector, "Sprite[events*=mouse]"), 3);
        assert_eq!(count(inspector, "Sprite:has(> [picture=CloseIcon]):not([events])"), 0);
        assert_eq!(count(inspector, "#layer > Sprite[mouseEnabled=false]"), 2);
        assert_eq!(count(inspector, "#layer[mouseEnabled]"), 1);
        let button = &inspector.at(250.0, 125.0)["target"][0];
        assert_eq!(button["buttonMode"], true, "{button}");
        assert!(button["conditions"].to_string().contains("[buttonMode]"), "{button}");
        let close = inspector.at(170.0, 50.0);
        assert!(close["target"].to_string().contains("[events*=click]"), "{close}");

        // What they say is better than their order, apart from the numbers in it
        assert_eq!(count(inspector, ".Choice"), 2);
        let expected = "Sprite:has(> [text=\"Take *\"])";
        assert_eq!(selector_at(inspector, 255.0, 165.0), expected);
        assert_eq!(selector_at(inspector, 275.0, 150.0), "[text=Leave]");

        // What a demonstration records before the actual click, including nested and covered items.
        let close = inspector.record(170.0, 50.0);
        assert_eq!(close["choices"][0]["selector"], ".Message [picture=CloseIcon]", "{close}");
        let unit = inspector.record(130.0, 210.0);
        assert_eq!(unit["choices"][0]["selector"], "[_id=2]", "{unit}");
        assert!(inspector.record(390.0, 290.0).is_null());
        let row = inspector.record(280.0, 200.0);
        let npc = ".WMListViewItem_CLIP[level=34] > #attackBtn";
        assert_eq!(row["choices"][0]["selector"], npc, "{row}");
        assert_eq!(count(inspector, "[level=34] > #attackBtn"), 2);
        assert_eq!(direct_point(inspector, "#attackBtn"), None);
        assert_eq!(direct_point(inspector, &format!("{npc}:not(:gray, [_enabled=false])")), Some([290.0, 200.0]));
        assert_eq!(count(inspector, ".WMListViewItem_CLIP[level=33] > #attackBtn"), 0);

        // It's also possible to click where there's nothing to see
        let area = &find(inspector, "#area:clickable", &[])[0];
        assert_eq!(area["rect"], serde_json::json!([350, 40, 30, 20]));
        assert_eq!(direct_point(inspector, "#area"), Some([365.0, 50.0]));
        assert_eq!(selector_at(inspector, 365.0, 50.0), "#area");

        // What's behind something else can't be clicked, even if the click would get to what both are in
        assert_eq!(count(inspector, "#layer:clickable"), 1);
        assert_eq!(count(inspector, "#covered"), 1);
        assert_eq!(count(inspector, "#covered:clickable"), 0);

        // What's written into a field takes the place of what was there before, and the movie notices that
        let fill = |inspector: &mut Inspector, selector: &str, text: &str| {
            inspector.fill(&selector.parse().unwrap(), text)
        };
        assert!(fill(inspector, "#amount", "2x5"));
        assert_eq!(count(inspector, "#amount[text=25]"), 1);
        assert_eq!(count(inspector, "#doubled[text=50]"), 1);
        assert!(fill(inspector, "#amount", "1234"));
        assert_eq!(count(inspector, "#amount[text=123]"), 1);
        for (text, expected) in [("1", "1"), ("20", "20"), ("5", "5"), ("250", "99"), ("", "1")] {
            assert!(fill(inspector, "#counter", text));
            assert_eq!(count(inspector, &format!("#counter[text={expected}]")), 1, "{text}");
        }
        assert!(!fill(inspector, "#doubled", "7"));
        assert!(!fill(inspector, "#go", "7"));

        // The rows of a list are better known by what they say, as long as that tells them apart
        let best = |inspector: &mut Inspector, x: f64, y: f64| {
            let found = inspector.record(x, y);
            let choices = found["choices"].as_array().unwrap().iter();
            let selectors: Vec<_> = choices.map(|choice| choice["selector"].clone()).collect();
            for selector in &selectors {
                assert_eq!(count(inspector, selector.as_str().unwrap()), 1, "{selector}");
            }
            selectors
        };
        let metal = best(inspector, 75.0, 285.0);
        assert_eq!(metal[..2], [".Item:has([text=Metal])", "#item1"]);
        assert_eq!(best(inspector, 115.0, 285.0)[0], ".Item:has([text=Metal]) #check");
        assert_eq!(best(inspector, 135.0, 285.0)[0], ".Item:has([text=\"Fuel *\"])");
        assert_eq!(best(inspector, 15.0, 285.0)[0], "#item0");
        // With so few of them, it's a matter of taste
        let leave = best(inspector, 275.0, 165.0);
        assert!(leave.contains(&".Choice:has([text=Leave])".into()), "{leave:?}");

        // What something says can also be in one of its parts, and there can be more than a number
        assert_eq!(count(inspector, ".Item[title.text=\"Oil 7\"]"), 1);
        for (selector, name) in [
            (".Item:max(title.text)", "item3"),
            (".Item:min(title.text)", "item2"),
            (".Item:not([title.text^=Fuel]):min(title.text)", "item0"),
        ] {
            assert_eq!(find(inspector, selector, &[])[0]["name"], name, "{selector}");
        }

        // Whatever a mask hides isn't there to be clicked
        let strip = find(inspector, "#strip", &[]);
        assert_eq!(strip[0]["rect"], serde_json::json!([300, 10, 20, 20]));

        // Unreadable names are shown, but there's nothing that relies on them
        let outline = inspector.outline(&"#windows > *".parse().unwrap(), 2);
        assert!(
            outline.starts_with("_-4kuWindow:Window:Sprite "),
            "{outline}"
        );
        let unit = inspector.at(130.0, 210.0);
        assert_eq!(unit["target"][0]["data"][0]["_-9ab"], 7);
        for (x, y) in [(30.0, 80.0), (100.0, 100.0), (130.0, 210.0), (155.0, 235.0), (305.0, 15.0)] {
            let found = inspector.at(x, y);
            assert!(!found["element"].to_string().contains("_-"), "{found}");
            for list in ["target", "picture"] {
                for level in found[list].as_array().into_iter().flatten() {
                    assert!(!level["conditions"].to_string().contains("_-"), "{level}");
                }
            }
        }
        assert!(inspector.at(390.0, 290.0)["element"].is_null());
    });
    Ok(())
}
