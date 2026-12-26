package {
	import flash.display.MovieClip;
	import flash.events.Event;
	import flash.events.FocusEvent;
	import flash.text.TextField;
	import flash.text.TextFieldType;

	// Changes the text of a text field while text is composed in it.
	public class Test extends MovieClip {
		private var field: TextField = new TextField();
		private var text: String;

		public function Test() {
			field.type = TextFieldType.INPUT;
			field.width = 100;
			field.height = 20;
			field.text = "A hint";
			field.addEventListener(FocusEvent.FOCUS_IN, onFocusIn);
			field.addEventListener(Event.CHANGE, onChange);
			addChild(field);
			addEventListener(Event.ENTER_FRAME, onEnterFrame);
		}

		// The caret has been placed at the end of the hint by now.
		private function onFocusIn(event: Event): void {
			field.text = "";
		}

		private function onChange(event: Event): void {
			trace("Changed: \"" + field.text + "\"");
		}

		private function onEnterFrame(event: Event): void {
			if (field.text != text) {
				text = field.text;
				trace("\"" + text + "\"");
			}
			if (text.indexOf("remove") != -1) {
				field.text = "";
			}
		}
	}
}
