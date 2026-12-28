package {
	import flash.display.Loader;
	import flash.display.Sprite;
	import flash.events.Event;
	import flash.events.EventDispatcher;
	import flash.events.IOErrorEvent;
	import flash.net.URLRequest;
	import flash.text.TextField;
	import flash.utils.Dictionary;

	// Makes things that wait for something, most of which nothing refers to afterwards. It always shows the names of those that are still
	// there, and what has happened to the pictures.
	public class Test extends Sprite {
		private var alive: TextField = new TextField();
		private var loaded: TextField = new TextField();
		private var bell: EventDispatcher = new EventDispatcher();
		private var otherBell: EventDispatcher = new EventDispatcher();
		private var kept: Waiting;
		private var weakTable: Dictionary = new Dictionary(true);
		private var table: Dictionary = new Dictionary();
		private var fighters: Array;
		private var headquarters: Headquarters = new Headquarters();
		private var targets: Dictionary = new Dictionary(true);
		private var lookout: Lookout = new Lookout(headquarters);
		private var frames: int = 0;

		public function Test() {
			alive.name = "alive";
			addChild(alive);
			loaded.name = "loaded";
			addChild(loaded);

			new Waiting("unused", bell);
			kept = new Waiting("kept", bell);

			var waiting: Waiting = new Waiting("weak, then strong", bell);
			bell.addEventListener("ring", waiting.onRing);
			waiting = new Waiting("strong", null);
			bell.addEventListener("ring", waiting.onRing);
			waiting = new Waiting("strong, then weak", null);
			bell.addEventListener("ring", waiting.onRing);
			bell.addEventListener("ring", waiting.onRing, false, 0, true);
			waiting = new Waiting("removed", bell);
			bell.removeEventListener("ring", waiting.onRing);

			// Flash Player would let this one go, but not that soon
			bell.addEventListener("ring", function (event: Ring): void {
				event.names.push("function");
			}, false, 0, true);
			new Waiting("other", otherBell);

			load("picture", "picture.png");
			load("missing picture", "nothing.png");
			addChild(load("picture on the stage", "picture.png"));
			loadMovie("movie");
			addChild(loadMovie("movie on the stage"));

			weakTable[new Waiting("weak key", bell)] = "gone";
			register(new Waiting("both key and value", bell));
			register(kept);
			table[new Waiting("key", bell)] = "still there";

			fighters = [new Fighter("fighter", bell), new Fighter("other fighter", bell)];
			fighters[1].partner = new Fighter("partner", bell);
			fighters[0].partner = new Fighter("earlier partner", bell);
			// A result can depend on a shared object which outlives both the receiver and the result.
			for (var i: int = 0; i < 200; i++) lookout.choose();
			targets[lookout.target] = -1;
			lookout.target = null;
			for (i = 0; i < 2304; i++) {
				var temporary: Lookout = new Lookout(headquarters);
				for (var j: int = 0; j < 12; j++) temporary.choose();
				targets[temporary.target] = i;
			}
			temporary = null;
			addEventListener(Event.ENTER_FRAME, fight);

			addEventListener(Event.ENTER_FRAME, show);
		}

		private function register(waiting: Waiting): void {
			weakTable[waiting] = waiting;
		}

		private function load(name: String, address: String): Loader {
			var waiting: Waiting = new Waiting(name, bell);
			waiting.loaded = loaded;
			var loader: Loader = new Loader();
			loader.contentLoaderInfo.addEventListener(Event.COMPLETE, waiting.onLoaded);
			loader.contentLoaderInfo.addEventListener(IOErrorEvent.IO_ERROR, waiting.onLoaded);
			loader.load(new URLRequest(address));
			return loader;
		}

		private function loadMovie(name: String): Loader {
			var loader: Loader = new Loader();
			loader.contentLoaderInfo.addEventListener(Event.COMPLETE, function (event: Event): void {
				var movie: Object = event.target.content;
				movie.label = name;
				bell.addEventListener("ring", movie.onRing, false, 0, true);
				loaded.appendText(name + ": complete; ");
			});
			loader.load(new URLRequest("child.swf"));
			return loader;
		}

		// Asks for the same things again and again, but about one of them only for some time.
		private function fight(event: Event): void {
			for each (var fighter: Fighter in fighters) {
				for (var i: int = 0; i < 20; i++) {
					fighter.strength(3);
					headquarters.strengthOf(fighter.partner);
				}
			}
			if (++frames == 50) {
				fighters.shift();
			}
		}

		private function show(event: Event): void {
			var ring: Ring = new Ring();
			bell.dispatchEvent(ring);
			if (otherBell.hasEventListener("ring")) {
				ring.names.push("other");
			}
			for each (var value: * in weakTable) {
				ring.names.push("value: " + value);
			}
			if (frames >= 500) {
				var left: int = 0;
				var last: int = 0;
				for each (var number: int in targets) {
					left++;
					last = number;
				}
				if (left) ring.names.push("retained targets: " + left + ", last: " + last);
			}
			alive.text = ring.names.join("; ");
		}
	}
}

import flash.events.Event;
import flash.events.EventDispatcher;
import flash.text.TextField;

class Ring extends Event {
	public var names: Array = [];

	public function Ring() {
		super("ring");
	}
}

class Waiting {
	private var name: String;
	public var loaded: TextField;

	public function Waiting(name: String, bell: EventDispatcher) {
		this.name = name;
		if (bell) {
			bell.addEventListener("ring", onRing, false, 0, true);
		}
	}

	public function toString(): String {
		return name;
	}

	public function onRing(event: Ring): void {
		event.names.push(name);
	}

	public function onLoaded(event: Event): void {
		loaded.appendText(name + ": " + event.type + "; ");
	}
}

// It takes a while to work out how strong one of these is, so it's worth it to remember that.
class Fighter extends Waiting {
	private var weapons: Array = [];
	public var partner: Fighter;

	public function Fighter(name: String, bell: EventDispatcher) {
		super(name, bell);
		for (var i: int = 0; i < 100; i++) {
			weapons.push(i);
		}
	}

	public function strength(factor: int): int {
		var sum: int = 0;
		for each (var weapon: int in weapons) {
			sum += weapon * factor;
		}
		return sum;
	}
}

class Lookout {
	public var base: Headquarters;
	public var distance: int = 25;
	public var target: Object = {};

	public function Lookout(base: Headquarters) {
		this.base = base;
	}

	public function choose(): Object {
		return base.range + 2 * distance < 100 ? target : null;
	}
}

class Headquarters {
	public var range: int = 30;
	private var bonuses: Array = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20];

	public function strengthOf(fighter: Fighter): int {
		var sum: int = 0;
		for each (var bonus: int in bonuses) {
			sum += fighter.strength(bonus);
		}
		return sum;
	}
}
