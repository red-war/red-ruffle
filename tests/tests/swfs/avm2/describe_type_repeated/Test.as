package {
	import flash.display.MovieClip;
	import flash.utils.describeType;

	/** Asks for the description of the same types over and over, and does something else with it each time. */
	public class Test extends MovieClip {
		private var mistakes: int = 0;

		public function Test() {
			var unit: Unit = new Unit(1);
			var expected: String = sorted(describeType(unit));
			var expectedStatic: String = sorted(describeType(Unit));
			var expectedPlace: String = sorted(describeType(new Place()));
			var others: Array = [5, -1.5, "text", true, null, [], {}, new Vector.<int>(), int];
			var expectedOthers: Array = [];
			for each (var other: * in others) {
				expectedOthers.push(sorted(describeType(other)));
			}
			trace(expected != expectedStatic, expected != expectedPlace);

			var book: XML = <book/>;
			for (var i: int = 0; i < 60; i++) {
				var description: XML = describeType(unit);
				same("instance " + i, sorted(description), expected);
				same("class " + i, sorted(describeType(Unit)), expectedStatic);
				same("place " + i, sorted(describeType(new Place())), expectedPlace);
				for (var j: int = 0; j < others.length; j++) {
					same("other " + j + " " + i, sorted(describeType(others[j])), expectedOthers[j]);
				}
				change(description, i % 12, book);
			}
			trace(mistakes + " mistakes");
			trace(book.children().length() + " in the book");

			trace(unit);
			trace(new Unit(2));
			lists();
		}

		private function same(what: String, actual: String, expected: String): void {
			if (actual != expected) {
				mistakes++;
				trace(what + ": " + actual);
			}
		}

		/** The order depends on the player. */
		private function sorted(description: XML): String {
			var lines: Array = [];
			for each (var part: XML in description.children()) {
				lines.push(part.toXMLString().split("\n").sort().join(""));
			}
			lines.sort();
			var attributes: Array = [];
			for each (var attribute: XML in description.attributes()) {
				attributes.push(attribute.name() + "=" + attribute);
			}
			attributes.sort();
			return description.name() + " " + attributes.join(" ") + " " + lines.join(" ");
		}

		private function change(description: XML, how: int, book: XML): void {
			switch (how) {
				case 0:
					description.@name = "changed";
					break;
				case 1:
					description.appendChild(<more/>);
					break;
				case 2:
					delete description.accessor;
					break;
				case 3:
					description.accessor[0].@access = "nobody";
					break;
				case 4:
					description.setName("other");
					break;
				case 5:
					book.appendChild(description);
					break;
				case 6:
					description.method[0].appendChild("text");
					break;
				case 7:
					description.setChildren("nothing");
					break;
				case 8:
					delete description.@base;
					break;
				case 9:
					description.addNamespace(new Namespace("n", "http://example.org"));
					break;
				case 10:
					book.appendChild(description.accessor[0]);
					break;
			}
		}

		/** What can be done with the lists that filters and properties of lists give. */
		private function lists(): void {
			var xml: XML = <list><group name="a"><item id="1" kind="x"/><item id="2"/></group><group name="b"/><group name="c"><item id="3" kind="x"/>text</group></list>;
			trace(xml.group.item.@id.toXMLString().split("\n").join(" "));
			trace(xml.group.item.(@id != "2").@id.toXMLString().split("\n").join(" "));
			trace(xml.group.(@name != "a").item.length(), xml.group.missing.length(), xml.group.item.@missing.length());
			trace(xml.group.item.@kind.length(), xml.group.@name.length(), xml..item.(attribute("kind") == "x").length());

			var items: XMLList = xml.group.item;
			items[items.length()] = <item id="4"/>;
			trace(xml.group[2].item.length(), items.length(), items[3].@id);
			items[0].@id = 9;
			items[1] = <item id="8" kind="y"/>;
			trace(xml.toXMLString().split("\n").join(""));

			var accepted: XMLList = xml.group.item.(@id > 3);
			accepted[accepted.length()] = <item id="5"/>;
			accepted[accepted.length()] = "words";
			accepted[accepted.length()] = xml.group[0].@name;
			trace(accepted.length(), accepted.toXMLString().split("\n").join(""));
			trace(xml.group.item.length());

			var names: XMLList = xml.group.@name;
			names[0] = "z";
			trace(xml.group.@name.toXMLString().split("\n").join(" "));
			var none: XMLList = xml.group.nothing;
			none[0] = <nothing id="6"/>;
			trace(none.length(), xml.group.nothing.length());

			var empty: XMLList = new XMLList();
			empty[0] = <a><b/></a>;
			empty[7] = <c/>;
			empty[1].@d = 1;
			trace(empty.length(), empty.toXMLString().split("\n").join(""), empty[0].parent());
			empty += <e/>;
			trace(empty.length(), empty.b.length());
		}
	}
}

import flash.utils.describeType;

dynamic class Message {
	public function toString(): String {
		var parts: Array = [];
		var description: XML = describeType(this);
		for each (var name: String in description.accessor.(@access != "writeonly").@name) {
			if (name.search(/^has[A-Z]/) == -1) {
				parts.push(name + "=" + this[name]);
			}
		}
		for each (name in description.variable.@name) {
			parts.push(name + "=" + this[name]);
		}
		parts.sort();
		return "(" + parts.join(", ") + ")";
	}
}

class Unit extends Message {
	public static const LIMIT: int = 10;
	public static var count: int = 0;

	public var places: Array = [];
	private var _id: int;

	public function Unit(id: int) {
		_id = id;
		for (var i: int = 0; i < id * 6; i++) {
			var place: Place = new Place();
			place.x = i;
			places.push(place);
		}
	}

	public function get id(): int { return _id; }
	public function set id(value: int): void { _id = value; }
	public function get hasId(): Boolean { return true; }
	public function set secret(value: String): void {}
	public function move(x: Number, y: Number = 0): Boolean { return false; }
	public static function make(): Unit { return new Unit(0); }
}

class Place extends Message {
	private var _x: int = 0;
	public const y: int = 7;
	public function get x(): int { return _x; }
	public function set x(value: int): void { _x = value; }
}
