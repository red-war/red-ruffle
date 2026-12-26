package {
    import flash.display.Bitmap;
    import flash.display.BitmapData;
    import flash.display.Sprite;
    import flash.events.Event;
    import flash.filters.BlurFilter;
    import flash.filters.ColorMatrixFilter;
    import flash.filters.DropShadowFilter;
    import flash.filters.GlowFilter;
    import flash.geom.Rectangle;

    // Lots of objects with filters. Many of them look the same, and others only nearly.
    public class Test extends Sprite {
        private var pictures:Array = [];
        private var objects:Array = [];
        private var frames:int = 0;

        public function Test() {
            for (var i:int = 0; i < 2; i++) {
                var picture:BitmapData = new BitmapData(24, 24, true, 0);
                picture.fillRect(new Rectangle(4, 4, 16, 10), i == 0 ? 0xffff8000 : 0xff0080ff);
                picture.fillRect(new Rectangle(8, 10, 6, 12), 0xc0ffffff);
                pictures.push(picture);
            }
            for (i = 0; i < 80; i++) {
                add(i);
            }
            addEventListener(Event.ENTER_FRAME, onFrame);
        }

        private function add(i:int):void {
            var object:Sprite = new Sprite();
            object.addChild(new Bitmap(pictures[i % 7 == 3 ? 1 : 0]));
            object.x = 14 + i % 10 * 50;
            object.y = 14 + int(i / 10) * 48;
            object.filters = effects(i);
            if (i % 11 == 5) object.scaleX = 1.25;
            if (i % 13 == 6) object.rotation = 20;
            if (i % 17 == 8) object.opaqueBackground = 0x204060;
            if (i % 19 == 9) {
                // Has a cache of its own within the other one
                var inner:Bitmap = new Bitmap(pictures[1]);
                inner.filters = effects(0);
                inner.y = 8;
                object.addChild(inner);
            }
            addChild(object);
            objects.push(object);
        }

        private function effects(i:int):Array {
            var glow:GlowFilter = new GlowFilter(i % 5 == 2 ? 0x00ff00 : 0xff0000, 0.8, 8, 8, i % 9 == 4 ? 4 : 2);
            var list:Array = [glow, new BlurFilter(2, i % 8 == 7 ? 4 : 2)];
            if (i % 3 == 1) list.push(new DropShadowFilter(5, 45, 0, 0.7));
            if (i % 6 == 4) list.push(new ColorMatrixFilter([0, 1, 0, 0, 0, 0, 0, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 1, 0]));
            return list;
        }

        private function onFrame(event:Event):void {
            frames++;
            if (frames == 2) {
                // All that use it change along with it
                pictures[0].fillRect(new Rectangle(0, 16, 24, 4), 0xffffff00);
            } else if (frames == 3) {
                for (var i:int = 0; i < objects.length; i += 4) {
                    objects[i].filters = effects(i + 1);
                    objects[i].getChildAt(0).x = i % 8;
                }
            }
        }
    }
}
