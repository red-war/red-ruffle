package {
	import flash.display.Sprite;

	// A movie of its own that others can load.
	public class Child extends Sprite {
		public var label: String;

		// A specialized Vector must live only as long as this movie, not the player.
		private static var first: Vector.<Child> = new Vector.<Child>();

		public function Child() {
			if (!first.length) first.push(this);
		}

		public function onRing(event: *): void {
			// That's an error if anything is missing that belongs to this movie
			new Child();
			event.names.push(label);
		}
	}
}
