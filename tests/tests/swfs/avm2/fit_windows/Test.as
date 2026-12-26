package {
    import flash.display.Shape;
    import flash.display.Sprite;
    import flash.display.StageScaleMode;
    import flash.events.Event;

    // A game that is made for more room than there is on the screen. Below its windows, it has a map that was scrolled to its upper right
    // corner, and it puts that in its place in every frame. The scene is something like a map in front of that.
    public class Test extends Sprite {
        private var map:Sprite = picture("map", 1200, 900);
        private var scene:Sprite = picture("scene", 260, 180);

        public function Test() {
            stage.scaleMode = StageScaleMode.NO_SCALE;
            var layers:Array = [];
            for each (var name:String in ["effects", "maps", "controls", "windows"]) {
                var layer:Sprite = new Sprite();
                layer.name = name;
                layers.push(addChild(layer));
            }
            layers[1].addChild(map);
            layers[2].addChild(picture("bar", 400, 20));
            layers[2].addChild(scene);

            // The upper part of it can't be seen
            var window:Sprite = picture("window", 200, 160);
            window.x = 100;
            window.y = 5;
            layers[3].addChild(window);

            place(null);
            addEventListener(Event.ENTER_FRAME, place);
        }

        private function place(event:Event):void {
            map.scaleX = map.scaleY = scene.scaleX = scene.scaleY = 1;
            map.x = -840;
            map.y = 30;
            scene.x = 20;
            scene.y = 100;
        }

        private static function picture(name:String, width:int, height:int):Sprite {
            var picture:Sprite = new Sprite();
            picture.name = name;
            picture.addChild(rectangle(width, height, 0x406040));
            for (var i:int = 0; i < 4; i++) {
                var part:Shape = rectangle(10, 10, 0xffffff);
                part.x = width - 10 - i * 20;
                picture.addChild(part);
            }
            return picture;
        }

        private static function rectangle(width:int, height:int, color:uint):Shape {
            var shape:Shape = new Shape();
            shape.graphics.beginFill(color);
            shape.graphics.drawRect(0, 0, width, height);
            shape.graphics.endFill();
            return shape;
        }
    }
}
