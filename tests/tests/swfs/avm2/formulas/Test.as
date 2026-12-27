package {
	import flash.display.MovieClip;

	// Small functions, and loops that do nothing with most elements of a list, can be worked out without running all of their
	// instructions once they have been used a lot. This compares them with the same things written out in a different way.
	public class Test extends MovieClip {
		private var seed: int = 7;
		private var mistakes: int = 0;
		private var checks: int = 0;

		public function Test() {
			operators();
			report("operators");
			functions();
			report("functions");
			errors();
			report("errors");
			secrets();
			report("secrets");
			overridden();
			report("overridden methods");
			ways();
			report("ways");
			prototypes();
			report("prototypes");
			battle();
			report("battle");
			registers();
			report("registers");
			arrays();
			report("arrays");
			statics();
			report("static variables");
			effects();
			report("effects");
		}

		private function report(what: String): void {
			trace(what + ": " + checks + " checks, " + mistakes + " mistakes");
			checks = 0;
			mistakes = 0;
		}

		private function random(limit: int): int {
			seed = (seed * 16807) % 2147483647;
			return seed % limit;
		}

		private function same(what: String, actual: *, expected: *): void {
			checks++;
			var isSame: Boolean = typeof actual == typeof expected && (actual === expected || (actual !== actual && expected !== expected));
			if (isSame && actual === 0) {
				isSame = 1 / actual == 1 / expected;
			}
			if (!isSame) {
				mistakes++;
				if (mistakes < 10) {
					trace(what + ": " + actual + " instead of " + expected);
				}
			}
		}

		private function operators(): void {
			var values: Array = [0, 1, -1, 2, 7, 33, 2147483647, -2147483648, 4294967295, 0.5, -0.5, -0.0, NaN, Infinity, -Infinity, 1e20, 1.5e9, true, false, null, undefined, "5", "abc", "", "1", values, Test];
			for (var round: int = 0; round < 3; round++) {
				for (var i: int = 0; i < values.length; i++) {
					var a: * = values[i];
					if (i < 25) {
						same("-" + a, Operators.negative(a), -a);
						same("~" + a, Operators.inverse(a), ~a);
						same("int " + a, Operators.toInt(a), int(a));
						same("uint " + a, Operators.toUint(a), uint(a));
						same("Number " + a, Operators.toNumber(a), Number(a));
						same("int parameter " + a, Operators.takesInt(a), int(a));
						same("uint parameter " + a, Operators.takesUint(a), uint(a));
						same("Number parameter " + a, Operators.takesNumber(a), Number(a));
						same("floor " + a, Operators.floor(a), Math.floor(a));
						same("ceil " + a, Operators.ceil(a), Math.ceil(a));
						same("abs " + a, Operators.abs(a), Math.abs(a));
						same("sqrt " + a, Operators.sqrt(a), Math.sqrt(a));
						same("round " + a, Operators.round(a), Math.round(a));
						same("one more than " + a, Operators.increment(a), Number(a) + 1);
						same("one less than " + a, Operators.decrement(a), Number(a) - 1);
						same("int more than " + a, Operators.incrementInt(a), int(int(a) + 1));
						same("int less than " + a, Operators.decrementInt(a), int(int(a) - 1));
					}
					same("not " + a, Operators.not(a), !a);
					same("Boolean " + a, Operators.toBoolean(a), Boolean(a));
					same("Boolean parameter " + a, Operators.takesBoolean(a), Boolean(a));
					same("if " + a, Operators.isTrue(a), a ? "yes" : "no");
					same("is int " + a, Operators.isInt(a), a is int);
					same("is Number " + a, Operators.isNumber(a), a is Number);
					same("is String " + a, Operators.isString(a), a is String);
					same("is Object " + a, Operators.isObject(a), a is Object);
					same("is Class " + a, Operators.isClass(a), a is Class);
					same("as Class " + a, Operators.asClass(a), a as Class);
					same("as Number " + a, Operators.asNumber(a), a as Number);
					for (var j: int = 0; j < values.length; j++) {
						var b: * = values[j];
						var what: String = " of " + a + " and " + b;
						same("==" + what, Operators.equal(a, b), a == b);
						same("===" + what, Operators.strictlyEqual(a, b), a === b);
						same("!=" + what, Operators.different(a, b), a != b);
						same("&&" + what, Operators.both(a, b), a && b);
						same("||" + what, Operators.either(a, b), a || b);
						if (i < 25 && j < 25) {
							same("+" + what, Operators.add(a, b), a + b);
							same("-" + what, Operators.subtract(a, b), a - b);
							same("*" + what, Operators.multiply(a, b), a * b);
							same("/" + what, Operators.divide(a, b), a / b);
							same("%" + what, Operators.modulo(a, b), a % b);
							same("&" + what, Operators.and(a, b), a & b);
							same("|" + what, Operators.or(a, b), a | b);
							same("^" + what, Operators.xor(a, b), a ^ b);
							same("<<" + what, Operators.shiftLeft(a, b), a << b);
							same(">>" + what, Operators.shiftRight(a, b), a >> b);
							same(">>>" + what, Operators.shiftRightUnsigned(a, b), a >>> b);
							same("<" + what, Operators.less(a, b), a < b);
							same("<=" + what, Operators.lessOrEqual(a, b), a <= b);
							same(">" + what, Operators.greater(a, b), a > b);
							same(">=" + what, Operators.greaterOrEqual(a, b), a >= b);
							same("int +" + what, Operators.addInt(a, b), int(int(a) + int(b)));
							same("int *" + what, Operators.multiplyInt(a, b), int(int(a) * int(b)));
						}
					}
				}
			}
		}

		private function functions(): void {
			for (var i: int = -150; i < 150; i++) {
				same("sign", Functions.sign(i), i < 0 ? "negative" : i == 0 ? "zero" : "positive");
				same("default", Functions.withDefault(i), i * 10 + 5);
				same("no default", Functions.withDefault(i, 2), i * 2 + 5);
				same("no defaults", Functions.withDefault(i, 2, "x"), i * 2 + 5);
				same("distance", Functions.distance(i, 3, -i, 7), Math.sqrt(4 * i * i + 16));
				same("nested", Functions.nested(i, i + 1), 2 * i + 1 > 10 ? i * i : int(-i));
				same("void", Functions.nothing(i), undefined);
				same("factorial", Functions.factorial(i % 6 + 6), [1, 1, 2, 6, 24, 120, 720, 5040, 40320, 362880, 3628800, 39916800][i % 6 + 6]);
				same("sum", Functions.sumTo(20), 210);
				same("length", Functions.lengthOf("text" + i), ("text" + i).length);
				same("item", Functions.itemOf([i, i + 1, i + 2], 1), i + 1);
				same("item of object", Functions.itemOf({ "1": i }, 1), i);
				same("no item of object", Functions.itemOf({ "1": i }, 2), undefined);
				same("size of array", Functions.sizeOf([i, i]), 2);
				same("own property", Functions.has({ a: i }, "a"), true);
				same("no own property", Functions.has({ b: i }, "a"), false);
				same("property", Functions.nameOf({ name: i }), i);
				same("no property", Functions.nameOf({ other: i }), undefined);
				same("property of array", Functions.nameOf([]), undefined);
			}
			var named: Array = [];
			named.name = "array";
			same("property of array", Functions.nameOf(named), "array");
			same("sealed", Functions.nameOf(new Named("sealed")), "sealed");
			same("getter", Functions.nameOf(new NamedByGetter()), "getter");
			same("class", Functions.nameOf(Named), "class");
		}

		private function errors(): void {
			var unit: Unit = new Unit(1);
			for (var i: int = 0; i < 300; i++) {
				same("health", Functions.healthOf(unit), 101);
				same("no unit", Functions.healthOrNothing(null), -1);
				same("no other unit", Functions.numberOfLast(unit), -1);
			}
			same("unit", Functions.healthOrNothing(unit), 101);
			unit.last = new Unit(5);
			for (i = 0; i < 300; i++) {
				same("other unit", Functions.numberOfLast(unit), 5);
			}
			unit.last = null;
			same("no other unit", Functions.numberOfLast(unit), -1);
			same("null", errorOf(function (): * { return Functions.healthOf(null); }), 1009);
			unit.health = null;
			same("nothing", errorOf(function (): * { return Functions.healthOf(unit); }), 1009);
			for (i = 0; i < 300; i++) {
				Functions.nameOf({ name: 1 });
				Functions.takesUnit(unit);
			}
			same("undefined", errorOf(function (): * { return Functions.nameOf(undefined); }), 1010);
			same("null name", errorOf(function (): * { return Functions.nameOf(null); }), 1009);
			same("wrong type", errorOf(function (): * { return Functions.takesUnit({}); }), 1034);
			same("sealed", errorOf(function (): * { return Functions.nameOf(new Point3()); }), 1069);
			same("too few", errorOf(function (): * { return (Functions.takesUnit as Function)(); }), 1063);
			same("range", errorOf(function (): * { return Functions.itemOf(new Vector.<int>(3), 5); }), 1125);
		}

		private function errorOf(f: Function): int {
			try {
				f();
			} catch (error: Error) {
				return error.errorID;
			}
			return 0;
		}

		private function secrets(): void {
			var secrets: Vector.<Secret> = new Vector.<Secret>();
			var values: Array = [];
			for (var i: int = 0; i < 40; i++) {
				secrets.push(new Secret(i * 3));
				values.push(i * 3);
			}
			for (var round: int = 0; round < 60; round++) {
				var changed: int = random(40);
				values[changed] = [random(1000), -random(1000), random(1000) / 8, 2147483647, 1e15, 0][random(6)];
				secrets[changed].set(values[changed]);
				for (i = 0; i < 40; i++) {
					same("secret", secrets[i].get(), values[i]);
				}
			}
			// What's inside can also change without the method for that
			secrets[3].set(5);
			same("secret", secrets[3].get(), 5);
			secrets[3].inside.x = secrets[3].inside.key ^ 9;
			same("changed inside", secrets[3].get(), 9);
			delete secrets[3].inside.x;
			same("deleted inside", secrets[3].get(), 0);
			secrets[3].inside = null;
			same("nothing inside", errorOf(function (): * { return secrets[3].get(); }), 1009);
		}

		private function overridden(): void {
			var cubes: Vector.<Shape3> = new Vector.<Shape3>();
			var cubesOver100: String = "";
			for (var i: int = 0; i < 60; i++) {
				cubes.push(new Cube(i));
				cubesOver100 += i * i * i > 100 ? i + " " : "";
			}
			for (i = 0; i < 20; i++) {
				same("cubes", tall(cubes, 100), cubesOver100);
			}

			var shapes: Vector.<Shape3> = new Vector.<Shape3>();
			for (i = 0; i < 60; i++) {
				shapes.push(i % 7 == 0 ? new Cube(i) : new Shape3(i));
			}
			for (var round: int = 0; round < 40; round++) {
				var expected: String = "";
				for (i = 0; i < 60; i++) {
					expected += (i % 7 == 0 ? i * i * i : 2 * i) > 100 - round ? i + " " : "";
				}
				var actual: String = "";
				for each (var shape: Shape3 in shapes) {
					if (shape.volume() > 100 - round) {
						actual += shape.size + " ";
					}
				}
				same("volume", actual, expected);
				same("tall", tall(shapes, 100 - round), expected);
			}
		}

		private function tall(shapes: Vector.<Shape3>, least: int): String {
			var result: String = "";
			for each (var shape: Shape3 in shapes) {
				if (shape.volume() <= least) {
					continue;
				}
				result += shape.size + " ";
			}
			return result;
		}

		/** The same things are read on several of the ways through these loops. */
		private function ways(): void {
			var shapes: Vector.<Shape3> = new Vector.<Shape3>();
			for (var i: int = 0; i < 90; i++) {
				shapes.push(i % 5 == 0 ? new Cube(i) : i % 11 == 0 ? new Ball(i) : new Shape3(i));
			}
			var items: Vector.<Point3> = new Vector.<Point3>();
			for (i = 0; i < 200; i++) {
				items.push(new Point3(i % 37, random(20) - 10, random(60) - 30));
			}

			for (var round: int = 0; round < 40; round++) {
				same("chosen", chosen(shapes, round % 4, round), chosenByIndex(shapes.length, round % 4, round));
				var expected: String = "";
				for (i = 0; i < items.length; i++) {
					expected += isLeft(items[i], round % 7 - 3) ? i + " " : "";
				}
				same("left", left(items, round % 7 - 3), expected);
				if (round % 10 == 9) {
					items[round].y++;
				}
			}
		}

		private function chosen(shapes: Vector.<Shape3>, kind: int, least: int): String {
			var result: String = "";
			for each (var shape: Shape3 in shapes) {
				var number: int;
				if (kind == 0) {
					number = shape.volume();
				} else if (kind == 1) {
					number = shape.edge();
				} else if (kind == 2) {
					number = shape.size % 3 == 0 ? shape.edge() : shape.volume();
				} else {
					number = shape.size;
				}
				var isSmall: Boolean = !(number > least);
				if (!!isSmall || !(number % 2 == 0 || !(shape.size > 4))) {
					continue;
				}
				result += shape.size + " ";
			}
			return result;
		}

		private function chosenByIndex(count: int, kind: int, least: int): String {
			var result: String = "";
			for (var i: int = 0; i < count; i++) {
				var volume: int = i % 5 == 0 ? i * i * i : 2 * i;
				var edge: int = i % 5 != 0 && i % 11 == 0 ? int(i / 2 * 3) : i + 1;
				var number: int = kind == 0 ? volume : kind == 1 ? edge : kind == 2 ? (i % 3 == 0 ? edge : volume) : i;
				if (number > least && (number % 2 == 0 || i <= 4)) {
					result += i + " ";
				}
			}
			return result;
		}

		/** There's more in this loop than what a formula can have. */
		private function left(items: Vector.<Point3>, limit: int): String {
			var result: String = "";
			for each (var p: Point3 in items) {
				if (p.x == 0) {
					if (p.y * 2 < p.z + limit) {
						continue;
					}
				} else if (p.x == 1) {
					if (p.z - 3 > limit * p.y) {
						continue;
					}
				} else if (p.x == 2) {
					if ((p.y + limit) % 4 == 1) {
						continue;
					}
				} else if (p.x == 3) {
					if (p.z + p.y != limit + 5) {
						continue;
					}
				} else if (p.x == 4) {
					if (p.y * 6 < p.z + limit) {
						continue;
					}
				} else if (p.x == 5) {
					if (p.z - 7 > limit * p.y) {
						continue;
					}
				} else if (p.x == 6) {
					if ((p.y + limit) % 8 == 1) {
						continue;
					}
				} else if (p.x == 7) {
					if (p.z + p.y != limit + 9) {
						continue;
					}
				} else if (p.x == 8) {
					if (p.y * 10 < p.z + limit) {
						continue;
					}
				} else if (p.x == 9) {
					if (p.z - 11 > limit * p.y) {
						continue;
					}
				} else if (p.x == 10) {
					if ((p.y + limit) % 12 == 1) {
						continue;
					}
				} else if (p.x == 11) {
					if (p.z + p.y != limit + 13) {
						continue;
					}
				} else if (p.x == 12) {
					if (p.y * 14 < p.z + limit) {
						continue;
					}
				} else if (p.x == 13) {
					if (p.z - 15 > limit * p.y) {
						continue;
					}
				} else if (p.x == 14) {
					if ((p.y + limit) % 16 == 1) {
						continue;
					}
				} else if (p.x == 15) {
					if (p.z + p.y != limit + 17) {
						continue;
					}
				} else if (p.x == 16) {
					if (p.y * 18 < p.z + limit) {
						continue;
					}
				} else if (p.x == 17) {
					if (p.z - 19 > limit * p.y) {
						continue;
					}
				} else if (p.x == 18) {
					if ((p.y + limit) % 20 == 1) {
						continue;
					}
				} else if (p.x == 19) {
					if (p.z + p.y != limit + 21) {
						continue;
					}
				} else if (p.x == 20) {
					if (p.y * 22 < p.z + limit) {
						continue;
					}
				} else if (p.x == 21) {
					if (p.z - 23 > limit * p.y) {
						continue;
					}
				} else if (p.x == 22) {
					if ((p.y + limit) % 24 == 1) {
						continue;
					}
				} else if (p.x == 23) {
					if (p.z + p.y != limit + 25) {
						continue;
					}
				} else if (p.x == 24) {
					if (p.y * 26 < p.z + limit) {
						continue;
					}
				} else if (p.x == 25) {
					if (p.z - 27 > limit * p.y) {
						continue;
					}
				} else if (p.x == 26) {
					if ((p.y + limit) % 28 == 1) {
						continue;
					}
				} else if (p.x == 27) {
					if (p.z + p.y != limit + 29) {
						continue;
					}
				} else if (p.x == 28) {
					if (p.y * 30 < p.z + limit) {
						continue;
					}
				} else if (p.x == 29) {
					if (p.z - 31 > limit * p.y) {
						continue;
					}
				} else if (p.x == 30) {
					if ((p.y + limit) % 32 == 1) {
						continue;
					}
				} else if (p.x == 31) {
					if (p.z + p.y != limit + 33) {
						continue;
					}
				} else if (p.x == 32) {
					if (p.y * 34 < p.z + limit) {
						continue;
					}
				} else if (p.x == 33) {
					if (p.z - 35 > limit * p.y) {
						continue;
					}
				} else if (p.x == 34) {
					if ((p.y + limit) % 36 == 1) {
						continue;
					}
				} else if (p.x == 35) {
					if (p.z + p.y != limit + 37) {
						continue;
					}
				}
				result += items.indexOf(p) + " ";
			}
			return result;
		}

		private function isLeft(p: Point3, limit: int): Boolean {
			switch (p.x < 36 ? p.x % 4 : -1) {
				case 0:
					return !(p.y * (p.x + 2) < p.z + limit);
				case 1:
					return !(p.z - (p.x + 2) > limit * p.y);
				case 2:
					return !((p.y + limit) % (p.x + 2) == 1);
				case 3:
					return !(p.z + p.y != limit + p.x + 2);
			}
			return true;
		}

		private function prototypes(): void {
			var objects: Array = [];
			for (var i: int = 0; i < 50; i++) {
				objects.push(i % 3 == 0 ? { id: i, extra: i } : { id: i });
			}
			for (var round: int = 0; round < 30; round++) {
				same("extra", withExtra(objects, 9), "9 ");
			}
			Object.prototype.extra = 9;
			Object.prototype.setPropertyIsEnumerable("extra", false);
			var all: String = "";
			for (i = 0; i < 50; i++) {
				all += i % 3 != 0 || i == 9 ? i + " " : "";
			}
			same("inherited", withExtra(objects, 9), all);
			same("inherited", Functions.extraOf({}), 9);
			Object.prototype.extra = 8;
			same("changed", withExtra(objects, 9), "9 ");
			delete Object.prototype.extra;
			same("deleted", withExtra(objects, undefined), allWithoutExtra());
			objects[1].extra = 9;
			same("added", withExtra(objects, 9), "1 9 ");
			delete objects[9].extra;
			same("removed", withExtra(objects, 9), "1 ");
		}

		private function allWithoutExtra(): String {
			var all: String = "";
			for (var i: int = 0; i < 50; i++) {
				all += i % 3 != 0 ? i + " " : "";
			}
			return all;
		}

		private function withExtra(objects: Array, extra: *): String {
			var result: String = "";
			for each (var object: Object in objects) {
				if (object.extra == extra) {
					result += object.id + " ";
				}
			}
			return result;
		}

		private function battle(): void {
			var units: Vector.<Unit> = Unit.all;
			var nextId: int = 1;
			for (var i: int = 0; i < 60; i++) {
				units.push(new Unit(nextId++));
			}
			for (var round: int = 0; round < 400; round++) {
				var unit: Unit = units[random(units.length)];
				switch (round % 16) {
					case 0: unit.health.set(random(3) == 0 ? 0 : random(100)); break;
					case 1: unit.isVisible = random(4) != 0; break;
					case 2: unit.fade = random(3); break;
					case 3: unit.x = random(200); break;
					case 4: unit.y = random(200); break;
					case 5: unit.isAttacker = !unit.isAttacker; break;
					case 6: unit.data = new Data(random(3)); break;
					case 7: unit.data.air = random(3); break;
					case 8: Unit.flags[unit.id] = random(2) == 0; break;
					case 9: units.push(new Unit(nextId++)); break;
					case 10: units.splice(random(units.length), 1); break;
					case 11: unit.health = new Secret(random(100)); break;
					case 12: units.reverse(); break;
					case 13: unit.type = random(6); break;
					case 14: delete Unit.flags[unit.id]; break;
					case 15: Unit.mode = ["build", "attack", "watch"][random(3)]; break;
				}
				unit = units[random(units.length)];
				var range: int = random(150);
				var finder: Object = Finder.current;
				same("closure", finder.find(unit, range).join(), Finder.expected(units, unit.x, unit.y, range, !unit.isAttacker, unit.id, unit.type, unit.last));
				same("static", Finder.find(-1, unit.x, unit.y, range, true).join(), Finder.expected(units, unit.x, unit.y, range, true, 0, -1, null));
				if (round % 50 == 0) {
					unit.last = units[random(units.length)];
				}
			}
		}

		private function registers(): void {
			var items: Vector.<Point3> = new Vector.<Point3>();
			for (var i: int = 0; i < 40; i++) {
				items.push(new Point3(i, i % 5, i % 3));
			}
			for (var round: int = 0; round < 100; round++) {
				items[random(40)].y = random(7);
				var limit: int = random(9);

				var item: Point3 = null;
				var last: int = -1;
				var sum: Number = 0;
				var isFound: Boolean = false;
				for each (item in items) {
					isFound = false;
					if (item.y < limit) {
						last = item.y * 2 + item.z;
						isFound = item.z == 1;
					}
					if (isFound && item.x > 38) {
						sum += item.x;
					}
				}

				var otherItem: Point3 = null;
				var otherLast: int = -1;
				var otherSum: Number = 0;
				var otherIsFound: Boolean = false;
				for (i = 0; i < items.length; i++) {
					otherItem = items[i];
					otherIsFound = false;
					if (otherItem.y < limit) {
						otherLast = otherItem.y * 2 + otherItem.z;
						otherIsFound = otherItem.z == 1;
					}
					if (otherIsFound && otherItem.x > 38) {
						otherSum += otherItem.x;
					}
				}
				same("item", item, otherItem);
				same("last", last, otherLast);
				same("sum", sum, otherSum);
				same("found", isFound, otherIsFound);
				same("count", countUp(items, limit), countedUp(items, limit));
				same("previous", afterEqual(items), afterEqualByIndex(items));
			}
		}

		// Each element depends on what there was before.
		private function countUp(items: Vector.<Point3>, limit: int): String {
			var count: int = 0;
			var result: String = "";
			for each (var item: Point3 in items) {
				if (item.y < limit) {
					count++;
				}
				if (count == 5) {
					result += item.x + " ";
				}
			}
			return result + count;
		}

		private function countedUp(items: Vector.<Point3>, limit: int): String {
			var count: int = 0;
			var result: String = "";
			for (var i: int = 0; i < items.length; i++) {
				count += items[i].y < limit ? 1 : 0;
				result += count == 5 ? items[i].x + " " : "";
			}
			return result + count;
		}

		private function afterEqual(items: Vector.<Point3>): String {
			var previous: int = -1;
			var result: String = "";
			for each (var item: Point3 in items) {
				var y: int = item.y;
				if (y == previous) {
					result += item.x + " ";
				}
				previous = y;
			}
			return result;
		}

		private function afterEqualByIndex(items: Vector.<Point3>): String {
			var result: String = "";
			for (var i: int = 1; i < items.length; i++) {
				result += items[i].y == items[i - 1].y ? items[i].x + " " : "";
			}
			return result;
		}

		private function arrays(): void {
			var list: Array = [];
			for (var i: int = 0; i < 40; i++) {
				list.push(new Point3(i, i % 5, i % 3));
			}
			for (var round: int = 0; round < 60; round++) {
				list[random(40)].y = random(5);
				var expected: String = "";
				for (i = 0; i < list.length; i++) {
					expected += list[i].y == 4 && list[i].z != 1 ? i + " " : "";
				}
				same("array", corners(list), expected);
			}
			list[20] = null;
			same("null", errorOf(function (): * { return corners(list); }), 1009);
			list[20] = "text";
			same("text", errorOf(function (): * { return corners(list); }), 1034);
			delete list[20];
			for (i = 0; i < 20; i++) {
				list[i].y = 0;
				list[i + 20 == 20 ? 39 : i + 20].y = 0;
			}
			list[30].y = 4;
			list[30].z = 0;
			same("hole", corners(list), "30 ");
			list.extra = new Point3(77, 4, 0);
			same("extra", corners(list), "30 77 ");
			same("nothing", corners([]) + corners(null), "");
		}

		private function corners(list: Array): String {
			var result: String = "";
			for each (var item: Point3 in list) {
				if (item.y == 4 && item.z != 1) {
					result += item.x + " ";
				}
			}
			return result;
		}

		private function statics(): void {
			var items: Vector.<Point3> = new Vector.<Point3>();
			for (var i: int = 0; i < 40; i++) {
				items.push(new Point3(i, i % 5, i % 3));
			}
			for (var round: int = 0; round < 60; round++) {
				Settings.limit = random(7);
				Settings.factor.value = random(4);
				var expected: String = "";
				for (i = 0; i < items.length; i++) {
					expected += items[i].y * Settings.factor.value > Settings.limit ? i + " " : "";
				}
				same("limit", aboveLimit(items), expected);
				same("function", Settings.isAbove(round), round * Settings.factor.value > Settings.limit);
			}
			Settings.factor = null;
			same("nothing", errorOf(function (): * { return aboveLimit(items); }), 1009);
		}

		private function aboveLimit(items: Vector.<Point3>): String {
			var result: String = "";
			for each (var item: Point3 in items) {
				if (item.y * Settings.factor.value > Settings.limit) {
					result += item.x + " ";
				}
			}
			return result;
		}

		// None of these must be left out.
		private function effects(): void {
			var counters: Vector.<Counter> = new Vector.<Counter>();
			for (var i: int = 0; i < 30; i++) {
				counters.push(new Counter());
			}
			var found: int = 0;
			for (var round: int = 0; round < 30; round++) {
				for each (var counter: Counter in counters) {
					if (counter.next() == 7) {
						found++;
					}
				}
			}
			same("found", found, 30);
			same("total", Counter.total, 900);
			for (i = 0; i < 300; i++) {
				counters[0].next();
				Counter.touch(null);
			}
			same("count", counters[0].count, 330);
			same("touched", Counter.touched, 300);
			var different: Object = {};
			var count: int = 0;
			for (i = 0; i < 300; i++) {
				var number: Number = Functions.anyNumber();
				count += different[number] ? 0 : 1;
				different[number] = true;
			}
			same("random numbers", count > 290, true);
			var first: Object = Functions.newObject();
			for (i = 0; i < 300; i++) {
				same("new objects", first == Functions.newObject(), false);
			}
		}
	}
}

import flash.geom.Point;

class Operators {
	public static function negative(a: *): * { return -a; }
	public static function inverse(a: *): * { return ~a; }
	public static function not(a: *): * { return !a; }
	public static function toInt(a: *): int { return a; }
	public static function toUint(a: *): uint { return a; }
	public static function toNumber(a: *): Number { return a; }
	public static function toBoolean(a: *): Boolean { return a; }
	public static function takesInt(a: int): * { return a; }
	public static function takesUint(a: uint): * { return a; }
	public static function takesNumber(a: Number): * { return a; }
	public static function takesBoolean(a: Boolean): * { return a; }
	public static function isTrue(a: *): String { return a ? "yes" : "no"; }
	public static function isInt(a: *): Boolean { return a is int; }
	public static function isNumber(a: *): Boolean { return a is Number; }
	public static function isString(a: *): Boolean { return a is String; }
	public static function isObject(a: *): Boolean { return a is Object; }
	public static function isClass(a: *): Boolean { return a is Class; }
	public static function asClass(a: *): * { return a as Class; }
	public static function asNumber(a: *): * { return a as Number; }
	public static function floor(a: Number): Number { return Math.floor(a); }
	public static function ceil(a: Number): Number { return Math.ceil(a); }
	public static function abs(a: Number): Number { return Math.abs(a); }
	public static function sqrt(a: Number): Number { return Math.sqrt(a); }
	public static function round(a: Number): Number { return Math.round(a); }
	public static function increment(a: *): * { a++; return a; }
	public static function decrement(a: *): * { a--; return a; }
	public static function incrementInt(a: int): int { a++; return a; }
	public static function decrementInt(a: int): int { a--; return a; }
	public static function equal(a: *, b: *): * { return a == b; }
	public static function strictlyEqual(a: *, b: *): * { return a === b; }
	public static function different(a: *, b: *): * { return a != b; }
	public static function both(a: *, b: *): * { return a && b; }
	public static function either(a: *, b: *): * { return a || b; }
	public static function add(a: *, b: *): * { return a + b; }
	public static function subtract(a: *, b: *): * { return a - b; }
	public static function multiply(a: *, b: *): * { return a * b; }
	public static function divide(a: *, b: *): * { return a / b; }
	public static function modulo(a: *, b: *): * { return a % b; }
	public static function and(a: *, b: *): * { return a & b; }
	public static function or(a: *, b: *): * { return a | b; }
	public static function xor(a: *, b: *): * { return a ^ b; }
	public static function shiftLeft(a: *, b: *): * { return a << b; }
	public static function shiftRight(a: *, b: *): * { return a >> b; }
	public static function shiftRightUnsigned(a: *, b: *): * { return a >>> b; }
	public static function less(a: *, b: *): * { return a < b; }
	public static function lessOrEqual(a: *, b: *): * { return a <= b; }
	public static function greater(a: *, b: *): * { return a > b; }
	public static function greaterOrEqual(a: *, b: *): * { return a >= b; }
	public static function addInt(a: int, b: int): int { return a + b; }
	public static function multiplyInt(a: int, b: int): int { return a * b; }
}

class Functions {
	public static function sign(number: int): String {
		var result: String = "zero";
		if (number < 0) {
			result = "negative";
		} else if (number > 0) {
			result = "positive";
		}
		return result;
	}

	public static function withDefault(number: int, factor: int = 10, unused: String = null): int {
		return number * factor + 5;
	}

	public static function distance(x1: Number, y1: Number, x2: Number, y2: Number): Number {
		var x: Number = x1 - x2;
		var y: Number = y1 - y2;
		return Math.sqrt(x * x + y * y);
	}

	public static function nested(a: int, b: int): int {
		return isMoreThan(plus(a, b), 10) ? a * a : -a;
	}

	private static function plus(a: int, b: int): int { return a + b; }
	private static function isMoreThan(a: int, b: int): Boolean { return a > b; }
	public static function nothing(a: int): void { a + 1; }

	public static function factorial(n: int): int {
		return n < 2 ? 1 : n * factorial(n - 1);
	}

	public static function sumTo(n: int): int {
		var sum: int = 0;
		for (var i: int = 1; i <= n; i++) {
			sum += i;
		}
		return sum;
	}

	public static function lengthOf(text: String): int { return text.length; }
	public static function itemOf(list: *, index: int): * { return list[index]; }
	public static function sizeOf(list: Array): int { return list.length; }
	public static function has(object: Object, name: String): Boolean { return object.hasOwnProperty(name); }
	public static function nameOf(object: *): * { return object.name; }
	public static function extraOf(object: Object): * { return object.extra; }
	public static function healthOf(unit: Unit): Number { return unit.health.get(); }
	public static function healthOrNothing(unit: Unit): Number { return unit == null ? -1 : unit.health.get() + unit.data.air - unit.data.air; }
	public static function numberOfLast(unit: Unit): int { return unit.last == null ? -1 : unit.last.getNumber(); }
	public static function takesUnit(unit: Unit): Unit { return unit; }
	public static function anyNumber(): Number { return Math.random(); }
	public static function newObject(): Object { return {}; }
}

class Named {
	public static var name: String = "class";
	public var name: String;
	public function Named(name: String) { this.name = name; }
}

class NamedByGetter {
	public function get name(): String { return "getter"; }
}

class Point3 {
	public var x: int;
	public var y: int;
	public var z: int;

	public function Point3(x: int = 0, y: int = 0, z: int = 0) {
		this.x = x;
		this.y = y;
		this.z = z;
	}
}

class Shape3 {
	public var size: int;
	public function Shape3(size: int) { this.size = size; }
	public function volume(): int { return size * 2; }
	public function edge(): int { return size + 1; }
}

class Cube extends Shape3 {
	private var area: int;

	public function Cube(size: int) {
		super(size);
		area = size * size;
	}

	override public function volume(): int { return size * area; }
}

class Ball extends Shape3 {
	private var radius: Number;

	public function Ball(size: int) {
		super(size);
		radius = size / 2;
	}

	override public function edge(): int { return radius * 3; }
}

class Box {
	public var value: int;
}

class Settings {
	public static var limit: int = 3;
	public static var factor: Box = new Box();

	public static function isAbove(number: int): Boolean {
		return number * factor.value > limit;
	}
}

class Counter {
	public static var total: int = 0;
	public static var touched: int = 0;
	public var count: int = 0;

	public function next(): int {
		total++;
		return ++count;
	}

	public static function touch(value: *): * {
		touched++;
		return value;
	}
}

// Keeps a number in a way that makes it hard to find.
class Secret {
	public var inside: Object;
	private var isLarge: Boolean = false;

	public function Secret(value: Number) {
		set(value);
	}

	public function set(value: Number): void {
		if (value != int(value) || value > 1000000 || value < -1000000) {
			this.inside = { "large": value };
			this.isLarge = true;
			return;
		}
		this.isLarge = false;
		var key: int = Math.random() * 99999;
		this.inside = { "key": key, "n": int(value) + key * 2 ^ key, "x": int(value) ^ key };
	}

	public function get(): Number {
		if (this.isLarge) {
			return this.inside.large;
		}
		var a: Number = this.inside.x ^ this.inside.key;
		var b: Number = (this.inside.n ^ this.inside.key) - this.inside.key * 2;
		if (a == b) {
			return a >= 0 ? Math.floor(a) : Math.ceil(a);
		}
		// Somebody has changed it
		if (this.inside.x != undefined) {
			return a;
		}
		return 0;
	}
}

class Data {
	public var air: int;
	public var canHitAir: Boolean;
	public var canHitLand: Boolean = true;

	public function Data(air: int) {
		this.air = air;
		this.canHitAir = air != 1;
	}
}

class Unit {
	public static var all: Vector.<Unit> = new Vector.<Unit>();
	public static var flags: Object = {};
	private static var _mode: String = "attack";

	public var id: int;
	public var type: int;
	public var data: Data;
	public var health: Secret;
	public var isVisible: Boolean = true;
	public var isAttacker: Boolean;
	public var fade: int = 0;
	public var last: Unit;
	private var _x: Number;
	private var _y: Number;

	public function Unit(id: int) {
		this.id = id;
		this.type = id % 6;
		this.data = new Data(id % 3);
		this.health = new Secret(100 + id);
		this.isAttacker = id % 4 != 0;
		this._x = id * 7 % 200;
		this._y = id * 13 % 200;
		flags[id] = this.isAttacker;
	}

	public function getNumber(): int { return this.id; }
	public static function get mode(): String { return _mode; }
	public static function set mode(value: String): void { _mode = value; }
	public function get x(): Number { return _x; }
	public function set x(value: Number): void { _x = value; }
	public function get y(): Number { return _y; }
	public function set y(value: Number): void { _y = value; }
}

class Finder {
	public static const HEALER: int = 4;
	public static var SKIPPED: int = 5;

	public static function get current(): Object {
		var finder: Object = {};
		finder.find = function (unit: Unit, range: int): Array {
			var distance: Number = NaN;
			var isTarget: Boolean = false;
			var other: Unit = null;
			var result: Array = [];
			var isAttacker: Boolean = !unit.isAttacker;
			for each (other in Unit.all) {
				isTarget = false;
				if (other.isVisible && other.fade == 0 && other.health.get() > 0 && other.id != unit.id) {
					if (unit.type == Finder.HEALER) {
						if (other.isAttacker != isAttacker && other.health.get() < 50) {
							isTarget = true;
						}
					} else if (other.isAttacker == isAttacker) {
						if (unit.data.canHitAir && other.data.air > 0 || unit.data.canHitLand && other.data.air == 0) {
							isTarget = true;
						}
					} else if (Unit.mode == "build") {
						if (Unit.flags[other.id] != null && Unit.flags[other.id] != undefined && (Unit.flags[other.id] == isAttacker || Unit.flags[other.id] != other.isAttacker)) {
							result.push("flag of " + other.id);
						}
					}
					if (other.type == Finder.SKIPPED) {
						isTarget = false;
					}
					if (isTarget) {
						distance = Finder.distance(unit.x, unit.y, other.x, other.y);
						if (distance <= range * (other.data.air ? 1.5 : 1) || other == unit.last) {
							result.push(other.id);
						}
					}
				}
			}
			return result;
		};
		return finder;
	}

	public static function distance(x1: Number, y1: Number, x2: Number, y2: Number): Number {
		var a: Number = x1 * 0.5 + y1 - (x2 * 0.5 + y2);
		var b: Number = y1 - x1 * 0.5 - (y2 - x2 * 0.5);
		return Math.sqrt(a * a + b * b);
	}

	public static function find(type: int, x: Number, y: Number, range: int, isAttacker: Boolean): Array {
		var other: Unit = null;
		var result: Array = [];
		for each (other in Unit.all) {
			if (!other.isVisible || other.fade != 0 || other.health.get() <= 0) {
				continue;
			}
			if (type == HEALER) {
				if (other.isAttacker != isAttacker && other.health.get() < 50) {
					result.push(other.id);
				}
				continue;
			}
			if (other.isAttacker != isAttacker) {
				if (Unit.mode == "build" && Unit.flags[other.id] != null && (Unit.flags[other.id] == isAttacker || Unit.flags[other.id] != other.isAttacker)) {
					result.push("flag of " + other.id);
				}
			} else if (other.type != SKIPPED && distance(x, y, other.x, other.y) <= range * (other.data.air ? 1.5 : 1)) {
				result.push(other.id);
			}
		}
		return result;
	}

	// The same without anything that could be done in another way.
	public static function expected(units: Vector.<Unit>, x: Number, y: Number, range: int, isAttacker: Boolean, id: int, type: int, last: Unit): String {
		var result: String = "";
		var own: Unit = null;
		for (var i: int = 0; i < units.length; i++) {
			if (units[i].id == id) {
				own = units[i];
			}
		}
		for (i = 0; i < units.length; i++) {
			var other: Unit = units[i];
			var inside: Object = other.health.inside;
			var health: Number = inside.large ? inside.large : inside.x ^ inside.key;
			if (!other.isVisible || other.fade != 0 || health <= 0 || other.id == id) {
				continue;
			}
			var isTarget: Boolean = false;
			if (type == 4) {
				isTarget = other.isAttacker != isAttacker && health < 50;
			} else if (other.isAttacker == isAttacker) {
				isTarget = own == null || (own.data.canHitAir && other.data.air > 0) || other.data.air == 0;
			} else if (Unit.mode == "build") {
				var flag: * = Unit.flags[other.id];
				if (flag != null && (flag == isAttacker || flag != other.isAttacker)) {
					result += (result ? "," : "") + "flag of " + other.id;
				}
			}
			var a: Number = x * 0.5 + y - (other.x * 0.5 + other.y);
			var b: Number = y - x * 0.5 - (other.y - other.x * 0.5);
			var isClose: Boolean = Math.sqrt(a * a + b * b) <= range * (other.data.air ? 1.5 : 1);
			if (isTarget && other.type != 5 && (isClose || (last != null && other == last))) {
				result += (result ? "," : "") + other.id;
			}
		}
		return result;
	}
}
