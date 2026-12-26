package {
	import flash.display.Sprite;
	import flash.utils.ByteArray;
	import flash.utils.Dictionary;

	// Does the same things with a dictionary that has weak keys as with one that hasn't. As long as something else refers to the keys, there's no difference.
	public class Test extends Sprite {
		public function Test() {
			for each (var weakKeys: Boolean in [false, true]) {
				trace("// Weak keys: " + weakKeys);
				check(new Dictionary(weakKeys));
			}
		}

		private function check(table: Dictionary): void {
			var keys: Array = [];
			for (var i: int = 0; i < 40; i++) {
				keys.push(new Key("key" + i));
			}

			table["name"] = "a string";
			table[5] = "a number";
			table[keys[0]] = "an object";
			trace(table["name"], table[5], table[keys[0]], table[keys[1]], table["key0"]);
			trace("name" in table, 5 in table, keys[0] in table, keys[1] in table);
			list(table);

			table[keys[0]] = "something else";
			trace(table[keys[0]]);
			trace(delete table[keys[0]], delete table[keys[1]], keys[0] in table, table[keys[0]]);
			list(table);

			for each (var key: Key in keys) {
				table[key] = key.name.toUpperCase();
			}
			list(table);
			table[keys[5]] = keys[5];
			trace(table[keys[5]], table[keys[5]] === keys[5], keys[5] in table);
			list(table);

			trace("// Nested loops");
			var pairs: int = 0;
			for each (var value: * in table) {
				for each (var other: * in table) {
					pairs++;
				}
			}
			trace(pairs);

			trace("// Deleting along the way");
			var seen: int = 0;
			for (var name: * in table) {
				seen++;
				if (name is Key) {
					delete table[name];
				}
			}
			trace(seen);
			list(table);

			trace("// Special values and keys");
			table[keys[3]] = null;
			table[keys[4]] = undefined;
			trace(table[keys[3]], table[keys[4]], keys[3] in table, keys[4] in table);
			table[Key] = "a class";
			table[check] = "a method";
			table[keys] = "an array";
			table[table] = "itself";
			trace(table[Key], table[check], table[keys], table[table]);
			trace(table.hasOwnProperty("name"), table.hasOwnProperty("key3"), table.propertyIsEnumerable("name"));
			delete table[table];
			delete table[check];
			delete table[Key];

			trace("// Adding along the way");
			seen = 0;
			for (name in table) {
				if (++seen == 1) {
					for (i = 10; i < 30; i++) {
						table[keys[i]] = i;
					}
				}
			}
			list(table);

			trace("// A copy");
			var bytes: ByteArray = new ByteArray();
			bytes.writeObject(table);
			bytes.position = 0;
			var copy: Dictionary = bytes.readObject() as Dictionary;
			seen = 0;
			for each (value in copy) {
				seen++;
			}
			trace(seen, copy["name"], copy[5]);
		}

		private function list(table: Dictionary): void {
			var entries: Array = [];
			for (var name: * in table) {
				entries.push(String(name) + "=" + table[name]);
			}
			var values: Array = [];
			for each (var value: * in table) {
				values.push(String(value));
			}
			trace(entries.length + ": " + entries.sort().join(", "));
			trace(values.sort().join(", "));
		}
	}
}

class Key {
	public var name: String;

	public function Key(name: String) {
		this.name = name;
	}

	public function toString(): String {
		return "[" + name + "]";
	}
}
