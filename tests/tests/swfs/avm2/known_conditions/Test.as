package {
	import flash.display.MovieClip;

	// Has conditions that are always the same, like obfuscated code does. What's behind them mustn't have any influence on the rest.
	public class Test extends MovieClip {
		private var log: String = "";

		public function Test() {
			trace("// Loops");
			trace(sumOf([3, 4, 5]));
			trace(find([5, 7, 9], 7), find([5, 7, 9], 8), find([], 1));
			trace(countDown(5));

			trace("// Values that change later on");
			trace(turnsTrue(3), turnsTrue(0));
			trace(turnsNull("text"), turnsNull(null));
			trace(isReplaced(true), isReplaced(false));

			trace("// Other kinds of values");
			trace(emptyValues());
			trace(objects(new Item(3)), objects(null));

			trace("// Expressions");
			trace(expressions(1, 2), expressions(2, 1), expressions(0, 0));
			trace(chooses("a"), chooses("b"), chooses("c"));

			trace("// Errors");
			trace(catches(false), catches(true));
			trace(catchesNever());
			trace(finishes(2));

			trace("// Endless loops");
			trace(leaves(4));
			trace(neverRuns());

			trace("// Closures");
			trace(closure()());
			trace(log);
		}

		private function sumOf(list: Array): int {
			var yes: Boolean = true;
			var no: Boolean = false;
			var sum: int = 0;
			var unused: * = "unused";
			for each (var value: int in list) {
				if (no) {
					sum = 1000;
					unused = value;
				}
				if (yes || value > 3) {
					sum += value;
				}
				if (no && value > 3) {
					yes = false;
				}
			}
			return no ? -1 : sum;
		}

		private function find(list: Array, wanted: int): int {
			var no: Boolean = false;
			var i: int = 0;
			while (i < list.length) {
				if (no) {
					i = 100;
				}
				if (list[i] == wanted) {
					if (!no) {
						return i;
					}
				}
				i++;
			}
			return -1;
		}

		private function countDown(from: int): String {
			var yes: Boolean = true;
			var text: String = "";
			do {
				text += from;
				from--;
				if (!yes) {
					break;
				}
			} while (from > 0 && yes);
			return text;
		}

		private function turnsTrue(count: int): String {
			var condition: Boolean = false;
			var text: String = "";
			for (var i: int = 0; i < count; i++) {
				text += condition ? "yes " : "no ";
				if (i == 1) {
					condition = true;
				}
			}
			return text + condition;
		}

		private function turnsNull(text: String): String {
			var value: Object = null;
			var result: String = "";
			for (var i: int = 0; i < 3; i++) {
				if (value) {
					result += value;
				} else {
					result += i;
				}
				value = i == 0 ? text : null;
			}
			return result;
		}

		private function isReplaced(replace: Boolean): Boolean {
			var result: Boolean = false;
			if (replace) {
				result = true;
			}
			if (result) {
				return true;
			}
			return result;
		}

		private function emptyValues(): String {
			var text: String = "";
			var nothing: * = undefined;
			var none: Object = null;
			var empty: String = "";
			var zero: int = 0;
			var number: Number = NaN;
			if (nothing) text += "undefined ";
			if (none) text += "null ";
			if (empty) text += "empty ";
			if (zero) text += "zero ";
			if (number) text += "NaN ";
			if (!nothing && !none && !empty && !zero && !number) text += "all of them are false";
			return text;
		}

		private function objects(item: Item): String {
			var created: Item = new Item(5);
			var text: String = "";
			if (created) text += created.id;
			if (item) text += " " + item.id;
			if (!created) text += " never";
			created = item;
			if (created) text += " " + created.id;
			return text;
		}

		private function expressions(a: int, b: int): int {
			var yes: Boolean = true;
			var no: Boolean = false;
			var x: int = (yes && a > b) ? a : (no || a < b) ? b * 10 : 7;
			var y: int = no ? x : yes ? x + 1 : 0;
			return y + (yes ? 100 : 200);
		}

		private function chooses(text: String): int {
			var no: Boolean = false;
			var yes: Boolean = true;
			switch (text) {
				case "a":
					if (yes) {
						return 1;
					}
				case "b":
					if (no) {
						return 2;
					}
				default:
					return 3;
			}
		}

		private function catches(fail: Boolean): String {
			var yes: Boolean = true;
			var state: String = "start";
			try {
				state = "trying";
				if (fail) {
					throw new Error("failed");
				}
				if (yes) {
					state = "done";
				}
			} catch (error: Error) {
				yes = false;
				state += ", " + error.message;
			}
			return state + ", " + yes;
		}

		private function catchesNever(): String {
			var no: Boolean = false;
			try {
				if (no) {
					throw new Error("never");
				}
			} catch (error: Error) {
				return "caught";
			}
			return "not caught";
		}

		private function finishes(count: int): String {
			var yes: Boolean = true;
			var text: String = "";
			for (var i: int = 0; i < count; i++) {
				try {
					text += i;
					if (yes && i == 0) {
						continue;
					}
				} finally {
					text += "f";
				}
			}
			return text;
		}

		private function leaves(count: int): int {
			var yes: Boolean = true;
			var i: int = 0;
			while (yes) {
				if (++i >= count) {
					break;
				}
			}
			return i;
		}

		private function neverRuns(): String {
			var no: Boolean = false;
			var text: String = "it doesn't run";
			while (no) {
				text = "it runs";
				no = !no;
			}
			return text;
		}

		private function closure(): Function {
			var condition: Boolean = false;
			var change: Function = function (): void {
				condition = true;
			};
			log += condition ? "changed " : "unchanged ";
			change();
			log += condition ? "changed" : "unchanged";
			return function (): Boolean {
				return condition;
			};
		}
	}
}

class Item {
	public var id: int;

	public function Item(id: int) {
		this.id = id;
	}
}
