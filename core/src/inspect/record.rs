//! A demonstration is read before the movie gets the press. Nothing about this particular run of the
//! movie (not even the point that was pressed) needs to go into the script.

use super::*;

/// How far around something to look for the row of a list that it's in.
const MAX_ROW_LEVELS: usize = 6;

/// With as many rows, a number in the name of one of them is taken for its place in the list.
const MIN_LIST: usize = 4;

impl<'gc> Inspector<'_, 'gc> {
    /// Ways to repeat a click. A suggestion is only good if it selects the very same object now.
    pub fn record(&mut self, x: f64, y: f64) -> Json {
        let point = self.context().stage.inverse_view_matrix() * Point::from_pixels(x, y);
        let Some(hit) = self.pick(point).map(|hit| hit.as_displayobject()) else {
            return Json::Null;
        };
        let picture = self.visible_at(self.stage(), point);
        let element = self.describe_element(Some(hit), picture);
        let Some(primary) = element["selector"].as_str() else {
            return Json::Null;
        };
        let mut choices = Vec::new();
        let mut offer = |this: &mut Self, text: &str| {
            if choices.len() >= 6 || text.contains("_-") {
                return;
            }
            let Some(choice) = this.suggest(hit, text) else {
                return;
            };
            if !choices
                .iter()
                .any(|other: &Json| other["selector"] == choice["selector"])
            {
                choices.push(choice);
            }
        };
        // Two kinds of rows can share the name of a button. Keep the row's class and level when
        // that singles it out, rather than relying on the position of the row in the list.
        for button in std::iter::successors(Some(hit), |object| object.parent()).take(3) {
            let Some(name) = button
                .name()
                .map(|s| s.to_string())
                .filter(|s| is_lasting_name(s))
            else {
                continue;
            };
            let Some(row) = button.parent() else { break };
            let Some(level) = self.value_of(row, "level").and_then(|n| n.as_u64()) else {
                continue;
            };
            let mut classes = self.class_names(row);
            classes.pop();
            if let Some(class) = classes.iter().find(|s| is_readable(s)) {
                offer(self, &format!(".{class}[level={level}] > #{name}"));
            }
            break;
        }
        // The rows of a list can be in another order the next time, so what they say is better than their number.
        let row = self.select_by_row(hit);
        let is_place = |rows| element["number"] != 1 || rows >= MIN_LIST && is_numbered(primary);
        let is_better = row.as_ref().is_some_and(|(_, rows)| is_place(*rows));
        if let Some((selector, _)) = row.as_ref().filter(|_| is_better) {
            offer(self, selector);
        }
        // The inspector may have had to resort to counting all Shapes on the stage. Don't replay that.
        if element["basis"] != "order" {
            offer(self, primary);
        }
        if let Some((selector, _)) = &row {
            offer(self, selector);
        }
        for object in [Some(hit), picture].into_iter().flatten() {
            let size = self.size(hit);
            if !is_within(object, hit)
                || self.size(object) * 3 < size && object.as_bitmap().is_none()
            {
                continue;
            }
            for condition in self.lasting_conditions(object).into_iter().take(5) {
                let text = condition.to_string();
                if text != primary {
                    offer(self, &text);
                }
            }
        }
        json!({"choices": choices, "rect": element["rect"]})
    }

    /// Selects something in a list by a text that no other row has. Also returns how many rows there are.
    fn select_by_row(&mut self, hit: DisplayObject<'gc>) -> Option<(String, usize)> {
        let mut row = hit;
        for _ in 0..MAX_ROW_LEVELS {
            let parent = row.parent().filter(|parent| parent.as_stage().is_none())?;
            if let Some(kind) = self.row_kind(row) {
                let others: Vec<_> = self
                    .children(parent)
                    .into_iter()
                    .filter(|other| other.visible() && !DisplayObject::ptr_eq(*other, row))
                    .filter(|other| self.fits(*other, &kind))
                    .collect();
                let mut texts = self.lasting_texts(row);
                for other in &others {
                    let other = self.lasting_texts(*other);
                    texts.retain(|text| !other.contains(text));
                }
                // Those without any numbers say more
                let text = texts.into_iter().min_by_key(|text| text.contains('*'));
                if let Some(text) = text.filter(|_| !others.is_empty()) {
                    let text =
                        Selector::from_path(vec![vec![Condition::equals("text", text)].into()]);
                    let step = vec![kind, Condition::Has(text)].into();
                    let mut path = vec![step];
                    if !DisplayObject::ptr_eq(row, hit) {
                        path.push(vec![self.lasting_conditions(hit).into_iter().next()?].into());
                    }
                    return Some((Selector::from_path(path).to_string(), others.len() + 1));
                }
            }
            row = parent;
        }
        None
    }

    /// What the rows of a list have in common.
    fn row_kind(&mut self, row: DisplayObject<'gc>) -> Option<Condition> {
        let conditions = self.lasting_conditions(row);
        let class = conditions
            .iter()
            .find(|condition| matches!(condition, Condition::Class(_)));
        class.cloned().or_else(|| {
            let Some(Condition::Name(name)) = conditions.first() else {
                return None;
            };
            let start = name.trim_end_matches(|c: char| c.is_ascii_digit());
            (start.len() < name.len()).then(|| Condition::Name(format!("{start}*")))
        })
    }

    /// What can be read in an object, apart from texts that are nothing but numbers.
    fn lasting_texts(&mut self, object: DisplayObject<'gc>) -> Vec<String> {
        let mut texts = Vec::new();
        let mut objects = vec![object];
        while let Some(object) = objects.pop() {
            let text = self.own_text(object).filter(|text| {
                text.chars().count() <= MAX_LABEL && text.chars().any(char::is_alphabetic)
            });
            texts.extend(text.map(|text| lasting_text(&text)));
            if texts.len() >= MAX_PARTS {
                break;
            }
            // The first ones come first
            let children = self.children(object).into_iter().rev();
            objects.extend(children.filter(|child| child.visible()));
        }
        texts
    }

    fn suggest(&mut self, hit: DisplayObject<'gc>, text: &str) -> Option<Json> {
        let mut selector = text.parse::<Selector>().ok()?;
        let step = selector.paths.first_mut()?.last_mut()?;
        let picked = step.place.take();
        let all = self.find_all(&selector);
        if all.is_empty() || all.len() > 64 {
            return None;
        }
        let belongs = |object| is_within(hit, object) || is_within(object, hit);
        let object = if let Some(Place::Nth(n)) = picked {
            *all.get(n - 1)?
        } else {
            *all.iter().find(|object| belongs(**object))?
        };
        if !belongs(object) || self.click_point(object, true).is_none() {
            return None;
        }
        let mut value = selector.to_string();
        let count = all.len();
        let mut rank = String::new();
        if count > 1 {
            let reachable = all
                .into_iter()
                .filter(|other| self.click_point(*other, true).is_some())
                .collect::<Vec<_>>();
            let index = position(&reachable, object)?;
            value.push_str(":direct");
            if reachable.len() > 1 {
                let rects: Vec<_> = reachable
                    .iter()
                    .map(|object| self.rectangle(*object))
                    .collect();
                rank = distinguish(&rects, index - 1, value.contains("frame_button_close"));
                value.push_str(&rank);
            }
        }
        // Even if the edges round to the same pixel or two objects have the same name, the script
        // must not silently change the choice.
        let actual = self.find_all(&value.parse().ok()?);
        if actual.len() != 1 || !DisplayObject::ptr_eq(actual[0], object) {
            return None;
        }
        Some(json!({"selector": value, "count": count, "rank": rank}))
    }
}

/// Whether there's a name like `item3` on the way to something.
fn is_numbered(selector: &str) -> bool {
    let mut names = selector.split(' ').filter(|step| step.starts_with('#'));
    names.any(|name| name.ends_with(|c: char| c.is_ascii_digit()))
}

/// Compare centres, not edges: buttons need not all be the same size. Paint order matters for windows
/// on top of each other. A number is the last resort, never a reason to guess a random choice.
fn distinguish(rects: &[[i32; 4]], index: usize, close: bool) -> String {
    if close && index + 1 == rects.len() {
        return ":last".into();
    }
    for (axis, low, high) in [(0, ":left", ":right"), (1, ":top", ":bottom")] {
        let centre = |r: &[i32; 4]| 2 * i64::from(r[axis]) + i64::from(r[axis + 2]);
        let chosen = centre(&rects[index]);
        let mut others = rects
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != index)
            .map(|(_, r)| centre(r));
        if others.clone().all(|other| other > chosen + 2) {
            return low.into();
        }
        if others.all(|other| other < chosen - 2) {
            return high.into();
        }
    }
    if index + 1 == rects.len() {
        ":last".into()
    } else if index == 0 {
        ":first".into()
    } else {
        format!(":nth({})", index + 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_with_a_place() {
        for (selector, expected) in [
            ("#taskItem11", true),
            (".Panel #item_0", true),
            ("#item0 #go", true),
            ("#bHero", false),
            ("[_id=10070]", false),
            (".Row2", false),
        ] {
            assert_eq!(is_numbered(selector), expected, "{selector}");
        }
    }

    #[test]
    fn choices_in_a_demonstration() {
        let row = [[50, 10, 20, 10], [30, 10, 20, 10], [0, 10, 20, 10]];
        assert_eq!(distinguish(&row, 0, false), ":right");
        assert_eq!(distinguish(&row, 1, false), ":nth(2)");
        assert_eq!(distinguish(&row, 2, false), ":left");
        assert_eq!(distinguish(&row, 2, true), ":last");
        let column = [[10, 50, 10, 20], [10, 10, 10, 20]];
        assert_eq!(distinguish(&column, 0, false), ":bottom");
        assert_eq!(distinguish(&column, 1, false), ":top");
    }
}
