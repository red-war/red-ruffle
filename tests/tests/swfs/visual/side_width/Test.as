package {
    import flash.display.Bitmap;
    import flash.display.BitmapData;
    import flash.display.BlendMode;
    import flash.display.Shape;
    import flash.display.Sprite;
    import flash.display.StageScaleMode;
    import flash.events.Event;
    import flash.geom.Rectangle;

    // A map with a user interface in front of it, which only fits onto the stage. There's room at both sides of the stage that this
    // doesn't know about.
    public class Test extends Sprite {
        private var ground:Sprite = new Sprite();
        private var panels:Sprite = new Sprite();
        private var frames:int = 0;

        public function Test() {
            stage.scaleMode = StageScaleMode.NO_SCALE;
            var layer:Sprite = new Sprite();
            layer.addChild(ground);
            addChild(layer);
            addChild(panels);

            // Only a part of it gets a picture, which ends beside the stage
            var map:BitmapData = new BitmapData(900, 420, true, 0xffaab3b1);
            map.draw(picture(500, 420));
            ground.addChild(new Bitmap(map));
            for (var i:int = 0; i < 9; i++) {
                addUnit(i);
            }

            var left:Number = (550 - stage.stageWidth) / 2;
            // These are parts of the user interface, one of which has been moved off the stage
            panels.addChild(rectangle(left, 20, 90, 60, 0x203040, 1));
            panels.addChild(rectangle(left - 40, 100, 35, 60, 0xff00ff, 1));
            panels.addChild(rectangle(left + stage.stageWidth - 50, 20, 80, 60, 0x203040, 1));
            // This reaches from one side to the other
            panels.addChild(rectangle(left, 370, stage.stageWidth, 30, 0x402010, 1));
            addEventListener(Event.ENTER_FRAME, onFrame);
            onFrame();
        }

        private function picture(width:int, height:int):BitmapData {
            var tiles:BitmapData = new BitmapData(width, height, false, 0x608040);
            for (var y:int = 0; y < height; y += 20) {
                for (var x:int = 0; x < width; x += 20) {
                    tiles.fillRect(new Rectangle(x + 1, y + 1, 18, 18), (x * 160 / width << 16) + (y * 160 / height << 8) + 0x5040);
                }
            }
            return tiles;
        }

        private function addUnit(i:int):void {
            var unit:Sprite = new Sprite();
            unit.addChild(rectangle(0, 0, 40, 14, 0xffffff, 0.8));
            unit.addChild(rectangle(26, 0, 14, 22, 0xff4000, 1));
            unit.x = i % 3 * 215 + 20;
            unit.y = 90 + int(i / 3) * 90;
            if (i % 2 == 1) unit.rotation = 30;
            if (i % 4 == 2) unit.blendMode = BlendMode.MULTIPLY;
            if (i % 4 == 3) {
                var mask:Shape = rectangle(6, 3, 26, 14, 0, 1);
                unit.addChild(mask);
                unit.getChildAt(1).mask = mask;
            }
            ground.addChild(unit);
        }

        private function rectangle(x:Number, y:Number, width:Number, height:Number, color:uint, alpha:Number):Shape {
            var shape:Shape = new Shape();
            shape.graphics.beginFill(color, alpha);
            shape.graphics.drawRect(x, y, width, height);
            shape.graphics.endFill();
            return shape;
        }

        private function onFrame(event:Event = null):void {
            frames++;
            if (frames == 1) {
                // The picture ends at the right side, but not at the left one
                ground.x = 0;
            } else if (frames == 2) {
                // It ends at both sides now
                ground.x = 45;
                ground.y = -10;
            } else if (frames == 3) {
                // A dialog with a dark layer behind it
                var left:Number = (550 - stage.stageWidth) / 2;
                panels.addChild(rectangle(left, 0, stage.stageWidth, stage.stageHeight, 0, 0.5));
                panels.addChild(rectangle(200, 120, 150, 100, 0x3080a0, 1));
            } else if (frames == 4) {
                // Without a background, there's nothing to go on with
                ground.visible = false;
            }
        }
    }
}
