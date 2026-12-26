package {
    import flash.display.DisplayObject;
    import flash.display.MovieClip;
    import flash.display.Sprite;

    // The timeline places a shape in frame 1, and replaces it with others in frames 2 and 3. In frame 4, it removes the
    // shape and places another one. See `make_swf.py`.
    public class Test extends MovieClip {
        private var _label:Sprite = new Sprite();
        private var _shapes:Array = [];

        public function Test() {
            stop();
            addChild(_label);
            report();
            for each (var frame:int in [2, 3, 1, 3, 2, 1, 4, 3, 4, 1, 2, 1]) {
                gotoAndStop(frame);
                report();
            }
        }

        private function report():void {
            var children:Array = [];
            for (var i:int = 0; i < numChildren; i++) {
                var child:DisplayObject = getChildAt(i);
                if (child == _label) {
                    children.push("label");
                    continue;
                }
                if (_shapes.indexOf(child) == -1) {
                    _shapes.push(child);
                }
                children.push("shape #" + _shapes.indexOf(child) + " with " + child.width + "x" + child.height + " at " + child.x);
            }
            trace("frame " + currentFrame + ": " + children.join(", "));
        }
    }
}
