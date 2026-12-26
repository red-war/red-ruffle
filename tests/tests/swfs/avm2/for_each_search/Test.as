package {
	import flash.display.MovieClip;

	// Loops that only do something with some elements of a list. The others can be skipped, unless that makes any difference.
	public class Test extends MovieClip {
		private static var shared: Vector.<Item>;

		public function Test() {
			var items: Vector.<Item> = new Vector.<Item>();
			for (var i: int = 0; i < 12; i++) {
				items.push(new Item(i % 5, "name" + i % 3, i % 4 == 0, i / 2));
			}
			shared = items;
			var list: Array = [];
			for each (var item: Item in items) {
				list.push(item);
			}

			trace("// Vectors");
			trace(byId(items, 3), byId(items, 7), byId(new Vector.<Item>(), 1));
			trace(names(allById(items, 2)));
			trace(names(allByName(items, "name1")), "|", names(allByName(items, "name7")), "|", names(allByName(items, null)));
			trace(names(allOpen(items)));
			trace(names(allClosed(items)));
			trace(names(allExcept(items, 1)));
			trace(names(byBoth(items, 4, "name0")));
			trace(names(byEither(items, 4, "name0")));
			trace(bySize(items, 2.5), bySize(items, 3), bySize(items, NaN));
			trace(byIdBackwards(items, 4), findShared(1));

			trace("// Arrays");
			trace(names(allInArray(list, 2)));
			delete list[2];
			list.extra = new Item(2, "extra", false, 0);
			trace(names(allInArray(list, 2)));
			var sparse: Array = [];
			sparse[5] = items[2];
			sparse[100000] = items[7];
			trace(names(allInArray(sparse, 2)));

			trace("// The last element");
			trace(lastSeen(items, 100), lastSeen(items, 0), lastSeen(new Vector.<Item>(), 0));
			trace(position(items, 3), position(items, 100));

			trace("// Subclasses");
			items[3] = new SpecialItem(3, "special", false, 0);
			items[4] = new SpecialItem(9, "nine", false, 0);
			trace(byId(items, 3), byId(items, 9));

			trace("// Elements that aren't there");
			items[6] = null;
			trace(byId(items, 0));
			try {
				trace(byId(items, 100));
			} catch (error: Error) {
				trace("Error " + error.errorID);
			}
			trace(catches(items, 100));
			items[6] = new Item(1, "back", false, 0);

			trace("// Elements of another type");
			list = [items[0], items[1], "text", items[2]];
			for (i = 0; i < 3; i++) {
				try {
					trace(names(allInArray(list, i)));
				} catch (error: Error) {
					trace("Error " + error.errorID);
				}
			}

			trace("// The list changes");
			trace(removes(items.concat(), 1), adds(items.concat(), 1));
			trace(replaces(items.concat()));

			trace("// What's wanted changes");
			trace(follows(items));

			trace("// Slots of any type");
			var boxes: Vector.<Box> = new Vector.<Box>();
			for each (var value: * in [1, "1", 1.5, true, null, undefined, "text", items[0], -0.0, NaN, false, ""]) {
				boxes.push(new Box(value));
			}
			for each (value in [1, "1", true, false, null, undefined, items[0], 0, "", NaN, 1.5]) {
				trace(value, boxesWith(boxes, value), boxesExactly(boxes, value));
			}
			trace(filled(boxes));

			trace("// Loops within loops");
			trace(pairs(items));

			trace("// Getters have effects");
			var counters: Vector.<Counter> = new <Counter>[new Counter(1), new Counter(2), new Counter(3)];
			trace(countsReads(counters, 3), Counter.reads);

			trace("// Long lists");
			var table: Vector.<Item> = new Vector.<Item>();
			for (i = 0; i < 100; i++) {
				table.push(new Item((i * 7) % 50, "row" + i, false, i));
			}
			check("made", table);
			check("again", table);
			table[20].id = 1000;
			check("a number", table);
			table[20].name = "renamed";
			table[21].size = 5;
			check("something else", table);
			table.push(new Item(3, "last", false, 0));
			check("one more", table);
			table.unshift(new Item(3, "first", false, 0));
			check("one in front", table);
			table.splice(40, 10);
			check("some less", table);
			table[7] = new Item(12, "other", false, 0);
			check("another one", table);
			table.reverse();
			check("the other way round", table);
			table.sort(function (a: Item, b: Item): int {
				return a.id - b.id;
			});
			check("in order", table);
			table[3] = table[60];
			table[3].id = -5;
			check("twice", table);
			table.length = 50;
			check("half of it", table);
			table[10] = new SpecialItem(4, "special", false, 0);
			check("a subclass", table);
			var other: Vector.<Item> = table.concat();
			other.pop();
			check("a copy", other);
			check("the original", table);
			table = new Vector.<Item>();
			for (i = 0; i < 60; i++) {
				table.push(new Item(i, "new" + i, false, i));
			}
			check("a new one", table);
			table.length = 0;
			check("empty", table);

			trace("// Numbers that aren't integers");
			for (i = 0; i < 80; i++) {
				table.push(new Item(i % 9, "", false, i / 4));
			}
			for (i = 0; i < 60; i++) {
				bySize(table, i / 4);
				byNumber(table, i / 4);
			}
			trace(bySize(table, 3), bySize(table, 3.25), bySize(table, 100), byNumber(table, 3), byNumber(table, 3.5));

			trace("// Something is missing");
			for (i = 0; i < 40; i++) {
				byId(table, 50);
			}
			table[70] = null;
			trace(byId(table, 5));
			try {
				trace(byId(table, 50));
			} catch (error: Error) {
				trace("Error " + error.errorID);
			}

			trace("// Changes in between");
			table.length = 60;
			for (i = 0; i < 40; i++) {
				byId(table, 50);
			}
			trace(movesOn(table));
		}

		// Compares all ways to find something. The first ones go through the list often enough for an index.
		private function check(what: String, items: Vector.<Item>): void {
			var mistakes: int = 0;
			var found: int = 0;
			for (var round: int = 0; round < 3; round++) {
				for (var id: int = -6; id < 60; id++) {
					var expected: Array = [];
					for (var i: int = 0; i < items.length; i++) {
						if (items[i].id === id) {
							expected[expected.length] = items[i];
						}
					}
					var all: Array = allById(items, id);
					found += all.length;
					if (all.join() != expected.join() || byId(items, id) != (expected.length ? expected[0] : null)) {
						mistakes++;
					}
					if (lastSeen(items, id) != (expected.length ? expected[0] : items.length ? items[items.length - 1] : null)) {
						mistakes++;
					}
				}
			}
			trace(what + ": " + items.length + ", " + found + " found, " + mistakes + " mistakes");
		}

		private function byNumber(items: Vector.<Item>, id: Number): Item {
			for each (var item: Item in items) {
				if (item.id == id) {
					return item;
				}
			}
			return null;
		}

		// Changes the numbers that it's looking for along the way.
		private function movesOn(items: Vector.<Item>): String {
			var seen: String = "";
			for each (var item: Item in items) {
				if (item.id == 3) {
					seen += items.indexOf(item) + " ";
					items[Math.min(items.length - 1, items.indexOf(item) + 5)].id = 3;
				}
			}
			return seen;
		}

		private function byId(items: Vector.<Item>, id: int): Item {
			for each (var item: Item in items) {
				if (item.id == id) {
					return item;
				}
			}
			return null;
		}

		private function byIdBackwards(items: Vector.<Item>, id: int): Item {
			for each (var item: Item in items) {
				if (id == item.id) {
					return item;
				}
			}
			return null;
		}

		private static function findShared(id: int): Item {
			for each (var item: Item in shared) {
				if (item.id == id) {
					return item;
				}
			}
			return null;
		}

		private function allById(items: Vector.<Item>, id: int): Array {
			var result: Array = [];
			for each (var item: Item in items) {
				if (item.id == id) {
					result.push(item);
				}
			}
			return result;
		}

		private function allByName(items: Vector.<Item>, name: String): Array {
			var result: Array = [];
			for each (var item: Item in items) {
				if (item.name == name) {
					result.push(item);
				}
			}
			return result;
		}

		private function allOpen(items: Vector.<Item>): Array {
			var result: Array = [];
			for each (var item: Item in items) {
				if (item.isOpen) {
					result.push(item);
				}
			}
			return result;
		}

		private function allClosed(items: Vector.<Item>): Array {
			var result: Array = [];
			for each (var item: Item in items) {
				if (!item.isOpen) {
					result.push(item);
				}
			}
			return result;
		}

		private function allExcept(items: Vector.<Item>, id: int): Array {
			var result: Array = [];
			for each (var item: Item in items) {
				if (item.id == id) {
					continue;
				}
				result.push(item);
			}
			return result;
		}

		private function byBoth(items: Vector.<Item>, id: int, name: String): Array {
			var result: Array = [];
			for each (var item: Item in items) {
				if (item.id == id && item.name == name) {
					result.push(item);
				}
			}
			return result;
		}

		private function byEither(items: Vector.<Item>, id: int, name: String): Array {
			var result: Array = [];
			for each (var item: Item in items) {
				if (item.id == id || item.name == name) {
					result.push(item);
				}
			}
			return result;
		}

		private function bySize(items: Vector.<Item>, size: Number): Item {
			for each (var item: Item in items) {
				if (item.size === size) {
					return item;
				}
			}
			return null;
		}

		private function allInArray(list: Array, id: int): Array {
			var result: Array = [];
			for each (var item: Item in list) {
				if (item.id == id) {
					result.push(item);
				}
			}
			return result;
		}

		private function lastSeen(items: Vector.<Item>, id: int): Item {
			var item: Item = null;
			for each (item in items) {
				if (item.id == id) {
					break;
				}
			}
			return item;
		}

		private function position(items: Vector.<Item>, id: int): int {
			var count: int = 0;
			for each (var item: Item in items) {
				if (item.id == id) {
					return count;
				}
				count++;
			}
			return -count;
		}

		private function catches(items: Vector.<Item>, id: int): String {
			var item: Item;
			try {
				for each (item in items) {
					if (item.id == id) {
						return "found";
					}
				}
			} catch (error: Error) {
				return "Error " + error.errorID + " at " + item;
			}
			return "not found";
		}

		private function removes(items: Vector.<Item>, id: int): String {
			for each (var item: Item in items) {
				if (item.id == id) {
					items.splice(items.indexOf(item), 1);
				}
			}
			return items.join();
		}

		private function adds(items: Vector.<Item>, id: int): int {
			for each (var item: Item in items) {
				if (item.id == id && items.length < 20) {
					items.push(new Item(id, "new", false, 0));
				}
			}
			return items.length;
		}

		private function replaces(items: Vector.<Item>): String {
			var seen: String = "";
			for each (var item: Item in items) {
				if (item.id == 1) {
					seen += item + " ";
					items = new <Item>[item, item];
				}
			}
			return seen + items.length;
		}

		private function follows(items: Vector.<Item>): String {
			var seen: String = "";
			var wanted: int = 0;
			for each (var item: Item in items) {
				if (item.id == wanted) {
					seen += item + " ";
					wanted = item.id + 2;
				}
			}
			return seen + wanted;
		}

		private function boxesWith(boxes: Vector.<Box>, value: *): String {
			var found: Array = [];
			var i: int = 0;
			for each (var box: Box in boxes) {
				i = boxes.indexOf(box);
				if (box.content == value) {
					found.push(i);
				}
			}
			var count: int = 0;
			for each (box in boxes) {
				if (box.content == value) {
					count++;
				}
			}
			return found + " (" + count + ")";
		}

		private function boxesExactly(boxes: Vector.<Box>, value: *): int {
			var count: int = 0;
			for each (var box: Box in boxes) {
				if (box.content === value) {
					count++;
				}
			}
			return count;
		}

		private function filled(boxes: Vector.<Box>): int {
			var count: int = 0;
			for each (var box: Box in boxes) {
				if (box.content) {
					count++;
				}
			}
			return count;
		}

		private function pairs(items: Vector.<Item>): String {
			var text: String = "";
			for each (var a: Item in items) {
				if (a.isOpen) {
					for each (var b: Item in items) {
						if (b.id == a.id) {
							text += a + "-" + b + " ";
						}
					}
				}
			}
			return text;
		}

		private function countsReads(counters: Vector.<Counter>, id: int): Boolean {
			for each (var counter: Counter in counters) {
				if (counter.id == id) {
					return true;
				}
			}
			return false;
		}

		private function names(items: Array): String {
			return items.length + ": " + items.join(" ");
		}
	}
}

class Item {
	public var id: int;
	public var name: String;
	public var isOpen: Boolean;
	public var size: Number;

	public function Item(id: int, name: String, isOpen: Boolean, size: Number) {
		this.id = id;
		this.name = name;
		this.isOpen = isOpen;
		this.size = size;
	}

	public function toString(): String {
		return name + "/" + id;
	}
}

class SpecialItem extends Item {
	public var more: int = 5;

	public function SpecialItem(id: int, name: String, isOpen: Boolean, size: Number) {
		super(id, name, isOpen, size);
	}
}

class Box {
	public var content: *;

	public function Box(content: *) {
		this.content = content;
	}
}

class Counter {
	public static var reads: int = 0;
	private var _id: int;

	public function Counter(id: int) {
		_id = id;
	}

	public function get id(): int {
		reads++;
		return _id;
	}
}
