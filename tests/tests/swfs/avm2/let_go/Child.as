package {
	import flash.display.Sprite;

	// A movie of its own that others can load.
	public class Child extends Sprite {
		public var label: String;

		public function onRing(event: *): void {
			// That's an error if anything is missing that belongs to this movie
			new Child();
			event.names.push(label);
		}
	}
}
